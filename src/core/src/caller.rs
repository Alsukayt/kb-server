//! Who is calling: the caller context the platform gives the core on every
//! tool call.
//!
//! The platform resolves the signed in account to a folder under `users/`
//! through the identity map, reads the grant's scope, and names the client
//! and the session. The core checks the shape of the folder name, and holds
//! the client and the session to the rules of the commit message, so a bad
//! value is refused here and not after every write guard has passed.
//!
//! Room for organizations, not built in version 1: a caller will also carry
//! the groups it belongs to, and the permissions file will map folders to
//! groups for reading and writing. Those go here as new fields, and the
//! tools check them before every read and write. An agent team will be a
//! second kind of caller with its own folder outside `users/`.

use crate::commit::{self, ContextField};
use crate::path::NotePath;
use crate::writes::WriteError;
use std::fmt;

/// The folder of the organization's rule files. Never written through the
/// server.
pub const RULES_FOLDER: &str = "rules";

/// The folder that holds one folder per person.
pub const USERS_FOLDER: &str = "users";

/// The private folder inside each person's folder.
pub const PERSONAL_FOLDER: &str = "personal";

/// True when `segment` names the folder `name` in any ASCII letter case.
/// With break_protect_case it compares exactly, so a case variant slips
/// past the write protection.
fn folder_is(segment: Option<&str>, name: &str, exact: bool) -> bool {
    match segment {
        Some(s) if exact => s == name,
        Some(s) => s.eq_ignore_ascii_case(name),
        None => false,
    }
}

/// What a grant allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// kb_status, kb_router and kb_read only. The write tools are never
    /// listed and calling one is refused as an unknown tool.
    Read,
    /// All seven tools.
    Write,
}

impl Scope {
    /// True when the grant may use the write tools.
    pub fn allows_writes(self) -> bool {
        matches!(self, Scope::Write)
    }
}

/// Why a caller was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallerRefused {
    /// The folder name breaks the rule.
    Folder,
    /// The client or the session breaks the rules of the commit message:
    /// [`WriteError::MissingContext`], [`WriteError::ContextTooLong`] or
    /// [`WriteError::ContextControlChar`], naming the field.
    Context(WriteError),
}

impl fmt::Display for CallerRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallerRefused::Folder => f.write_str(
                "a caller folder must be one lowercase path segment under users/, not named archive",
            ),
            CallerRefused::Context(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CallerRefused {}

/// The caller of one tool call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    folder: String,
    scope: Scope,
    client: String,
    session: String,
}

impl Caller {
    /// A caller whose own folder is `users/<folder>/`.
    ///
    /// `folder` must be one segment that the path rule accepts, and not
    /// `archive`. `client` and `session` go into every commit message, so
    /// they follow its rules: after trimming, non empty, at most
    /// [`MAX_CONTEXT_BYTES`](crate::commit::MAX_CONTEXT_BYTES) bytes, and no
    /// control, line separator, paragraph separator or format character.
    /// The platform gives a fixed value such as `unknown` when the client
    /// sends none, and decides what to do with a client name refused here.
    pub fn new(
        folder: &str,
        scope: Scope,
        client: &str,
        session: &str,
    ) -> Result<Self, CallerRefused> {
        let one_segment = !folder.is_empty() && !folder.contains('/');
        let fits = one_segment
            && NotePath::parse(&format!("users/{folder}/README.md"))
                .is_ok_and(|p| !p.is_in_archive());
        if !fits && !cfg!(feature = "break_caller_folder") {
            return Err(CallerRefused::Folder);
        }
        if !cfg!(feature = "break_caller_context") {
            commit::check_context(ContextField::Client, client).map_err(CallerRefused::Context)?;
            commit::check_context(ContextField::Session, session)
                .map_err(CallerRefused::Context)?;
        }
        Ok(Self {
            folder: folder.to_owned(),
            scope,
            client: client.to_owned(),
            session: session.to_owned(),
        })
    }

    /// The folder name under `users/`.
    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// The grant's scope.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The client, for commit messages.
    pub fn client(&self) -> &str {
        &self.client
    }

    /// The session, for commit messages.
    pub fn session(&self) -> &str {
        &self.session
    }

    /// True when this caller may change `path` through the server.
    ///
    /// Two places are refused for every write tool, for the source and the
    /// destination of a move too: anything under `rules/`, because
    /// organization rules outrank a person's own and are edited in git, not
    /// through the server; and anything under `users/` outside the caller's
    /// own folder, so one person never writes another's rules or notes. The
    /// answer depends on the path only, never on whether the file exists.
    /// The caller's own `users/<folder>/` stays writable, preferences.md
    /// included. `rules` and `users` match in any letter case, the
    /// caller's folder name only exactly, so no case variant gets through.
    /// Permissions per folder for organizations go here later.
    pub fn may_write(&self, path: &str) -> bool {
        let exact = cfg!(feature = "break_protect_case");
        let mut segments = path.split('/');
        let first = segments.next();
        if folder_is(first, RULES_FOLDER, exact) {
            return cfg!(feature = "break_protect_rules");
        }
        if folder_is(first, USERS_FOLDER, exact) {
            return segments.next() == Some(self.folder.as_str())
                || cfg!(feature = "break_protect_other_users");
        }
        true
    }

    /// True when this caller may read `path`.
    ///
    /// Another person's `users/<folder>/personal/` and
    /// `users/<folder>/proposals/`, at any depth below them, are refused:
    /// proposals are private to their owner. `users` and `personal` match in any letter case, the
    /// caller's folder name only exactly, so `Users/Other/Personal/x.md`
    /// and `users/Sample-User/personal/x.md` are refused for the caller
    /// `sample-user`. kb_read answers a refused path exactly like a missing
    /// file. The answer depends on the path only.
    ///
    /// This is safe only because every storage compares paths byte for
    /// byte (see [`Storage::read`](crate::storage::Storage::read)): a path
    /// this check lets through in another case never opens the private
    /// file.
    ///
    /// Known limit: the rule looks at the path asked for, at the commit
    /// asked for. A note that lived outside a `personal/` folder in an
    /// older commit, and was moved into one later, stays readable at that
    /// older commit through `at`. Git history keeps every version; removing
    /// one for real (a history rewrite, or encrypting the file and
    /// destroying its key) is version 2 work.
    pub fn may_read(&self, path: &str) -> bool {
        if cfg!(feature = "break_read_personal") {
            return true;
        }
        let exact = cfg!(feature = "break_read_personal_case");
        let segments: Vec<&str> = path.split('/').collect();
        let third = segments.get(2).copied();
        let private = segments.len() >= 4
            && folder_is(segments.first().copied(), USERS_FOLDER, exact)
            && (folder_is(third, PERSONAL_FOLDER, exact)
                || (folder_is(third, crate::path::PROPOSALS_FOLDER, exact)
                    && !cfg!(feature = "break_read_proposals")));
        let own = match segments.get(1) {
            Some(s) if cfg!(feature = "break_read_personal_owner_case") => {
                s.eq_ignore_ascii_case(&self.folder)
            }
            Some(s) => *s == self.folder,
            None => false,
        };
        !private || own
    }

    /// The router of the caller's own area: `users/<folder>/README.md`.
    pub fn router_path(&self) -> String {
        format!("users/{}/README.md", self.folder)
    }

    /// The caller's own rules: `users/<folder>/preferences.md`.
    pub fn preferences_path(&self) -> String {
        format!("users/{}/preferences.md", self.folder)
    }
}
