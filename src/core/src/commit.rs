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
//! non empty, at most [`MAX_CONTEXT_BYTES`] bytes long, and hold no control
//! character (Unicode category Cc, which includes every line break), no line
//! or paragraph separator (Zl, Zp) and no format character (Cf, such as bidi
//! overrides and zero width characters). So a value can never forge another
//! line of the message, nor hide or reorder text where the log is shown.

use crate::storage::{Change, CommitId, Storage, StorageError};
use crate::writes::WriteError;
use std::fmt;

/// The longest client, session or reason accepted, in bytes, after
/// trimming.
pub const MAX_CONTEXT_BYTES: usize = 200;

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
    ReplaceSection(&'a str),
    Propose(&'a str),
    Move { from: &'a str, to: &'a str },
}

impl fmt::Display for Action<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Append(p) => write!(f, "append {p}"),
            Action::Edit(p) => write!(f, "edit {p}"),
            Action::Write(p) => write!(f, "write {p}"),
            Action::ReplaceSection(p) => write!(f, "replace-section {p}"),
            Action::Propose(p) => write!(f, "propose {p}"),
            Action::Move { from, to } => write!(f, "move {from} to {to}"),
        }
    }
}

/// True for U+2028 and U+2029, the only characters of Unicode categories
/// Zl and Zp.
pub(crate) fn is_separator(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}')
}

/// True for a character of Unicode category Cf (format). The list is the
/// whole category in Unicode 15.0, checked against Python's unicodedata.
pub(crate) fn is_format(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

fn checked(field: ContextField, value: &str, required_off: bool) -> Result<&str, WriteError> {
    let v = value.trim();
    if v.is_empty() && !required_off {
        return Err(WriteError::MissingContext(field));
    }
    if v.len() > MAX_CONTEXT_BYTES && !cfg!(feature = "break_commit_length") {
        return Err(WriteError::ContextTooLong(field));
    }
    if v.chars().any(char::is_control) && !cfg!(feature = "break_commit_control_chars") {
        return Err(WriteError::ContextControlChar(field));
    }
    if v.chars().any(is_separator) && !cfg!(feature = "break_commit_line_separators") {
        return Err(WriteError::ContextControlChar(field));
    }
    if v.chars().any(is_format) && !cfg!(feature = "break_commit_format_chars") {
        return Err(WriteError::ContextControlChar(field));
    }
    Ok(v)
}

/// Checks one commit context value as the commit message does: trimmed, it
/// is non empty, at most [`MAX_CONTEXT_BYTES`] bytes, and holds no control,
/// separator or format character. The caller uses it for the client and the
/// session, and the platform uses it to decide whether a client name can
/// be recorded.
pub fn check_context(field: ContextField, value: &str) -> Result<(), WriteError> {
    checked(field, value, false).map(|_| ())
}

/// Builds the commit message. Refuses an empty, long or multi line value,
/// and one holding a format character.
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
    // Encryption happens in the store this commit goes to: the platform
    // passes an EncryptingStore (crate::encrypted), which encrypts every Put
    // into an encrypted folder, adds the folder's new key to the same
    // commit, and refuses plain text there. Nothing else in the write path
    // changes.
    match store.commit(parent, &changes, &message).await {
        Ok(id) => Ok(id),
        Err(StorageError::BranchMoved) if cfg!(feature = "break_branch_retry") => {
            let head = store.head().await?;
            Ok(store.commit(&head, &changes, &message).await?)
        }
        Err(e) => Err(e.into()),
    }
}
