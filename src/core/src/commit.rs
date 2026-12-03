//! The one commit function. Every write goes through [`commit`].
//!
//! The commit message has a fixed format:
//!
//! ```text
//! kb <action> <target>
//!
//! Reason: <reason>
//! Client: <client>
//! Session: <session>
//! ```
//!
//! `<action>` is `append`, `edit`, `write` or `move`. `<target>` is the path,
//! or `<from> to <to>` for a move. The three values are trimmed. Each must be
//! non empty and hold no control character (no line break), so a value can
//! never forge another line of the message.

use crate::storage::{Change, CommitId, Storage, StorageError};
use crate::writes::WriteError;
use std::fmt;

/// Who wrote, in which session, and why. Recorded in every commit message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitContext {
    /// The client that sent the write, for example its MCP client name.
    pub client: String,
    /// The session the write belongs to.
    pub session: String,
    /// Why the change is made, in one line.
    pub reason: String,
}

/// A field of [`CommitContext`], named in errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextField {
    /// The client.
    Client,
    /// The session.
    Session,
    /// The reason.
    Reason,
}

impl fmt::Display for ContextField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ContextField::Client => "client",
            ContextField::Session => "session",
            ContextField::Reason => "reason",
        })
    }
}

/// What a commit does, for the first line of its message.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Action<'a> {
    Append(&'a str),
    Edit(&'a str),
    Write(&'a str),
    Move { from: &'a str, to: &'a str },
}

impl fmt::Display for Action<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Append(p) => write!(f, "append {p}"),
            Action::Edit(p) => write!(f, "edit {p}"),
            Action::Write(p) => write!(f, "write {p}"),
            Action::Move { from, to } => write!(f, "move {from} to {to}"),
        }
    }
}

fn checked(field: ContextField, value: &str, required_off: bool) -> Result<&str, WriteError> {
    let v = value.trim();
    if v.is_empty() && !required_off {
        return Err(WriteError::MissingContext(field));
    }
    if v.chars().any(char::is_control) && !cfg!(feature = "break_commit_control_chars") {
        return Err(WriteError::ContextControlChar(field));
    }
    Ok(v)
}

/// Builds the commit message. Refuses an empty or multi line value.
pub(crate) fn message(action: Action<'_>, ctx: &CommitContext) -> Result<String, WriteError> {
    let reason = checked(
        ContextField::Reason,
        &ctx.reason,
        cfg!(feature = "break_commit_reason_required"),
    )?;
    let client = checked(
        ContextField::Client,
        &ctx.client,
        cfg!(feature = "break_commit_client_required"),
    )?;
    let session = checked(
        ContextField::Session,
        &ctx.session,
        cfg!(feature = "break_commit_session_required"),
    )?;
    if cfg!(feature = "break_commit_message_fields") {
        return Ok(format!("kb {action}\n\nReason: {reason}\n"));
    }
    Ok(format!(
        "kb {action}\n\nReason: {reason}\nClient: {client}\nSession: {session}\n"
    ))
}

/// Commits `changes` on top of `parent`, the commit the caller read from.
///
/// When the branch moved since that read, the storage refuses and this
/// returns [`WriteError::BranchMoved`]. It never retries on the new head:
/// the changes were computed from the old content, so a retry would
/// overwrite the other change.
pub(crate) async fn commit<S: Storage>(
    store: &S,
    parent: &CommitId,
    action: Action<'_>,
    changes: Vec<Change>,
    ctx: &CommitContext,
) -> Result<CommitId, WriteError> {
    let message = message(action, ctx)?;
    // Slice 8 adds encryption here: Put contents for paths inside an
    // encrypted folder are encrypted before they reach the storage. Nothing
    // else in the write path changes.
    match store.commit(parent, &changes, &message).await {
        Ok(id) => Ok(id),
        Err(StorageError::BranchMoved) if cfg!(feature = "break_branch_retry") => {
            let head = store.head().await?;
            Ok(store.commit(&head, &changes, &message).await?)
        }
        Err(e) => Err(e.into()),
    }
}
