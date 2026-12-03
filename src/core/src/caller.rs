//! Who is calling: the caller context the platform gives the core on every
//! tool call.
//!
//! The platform resolves the signed in account to a folder under `users/`
//! through the identity map, reads the grant's scope, and names the client
//! and the session. The core trusts these values and checks only the shape
//! of the folder name.
//!
//! Room for organizations, not built in version 1: a caller will also carry
//! the groups it belongs to, and the permissions file will map folders to
//! groups for reading and writing. Those go here as new fields, and the
//! tools check them before every read and write. An agent team will be a
//! second kind of caller with its own folder outside `users/`.

use crate::path::NotePath;
use std::fmt;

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

/// The folder name given for a caller breaks the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderRefused;

impl fmt::Display for FolderRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a caller folder must be one lowercase path segment under users/, not named archive",
        )
    }
}

impl std::error::Error for FolderRefused {}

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
    /// `archive`. `client` and `session` go into every commit message; the
    /// commit refuses an empty one, so the platform gives a fixed value
    /// such as `unknown` when the client sends none.
    pub fn new(
        folder: &str,
        scope: Scope,
        client: &str,
        session: &str,
    ) -> Result<Self, FolderRefused> {
        let one_segment = !folder.is_empty() && !folder.contains('/');
        let fits = one_segment
            && NotePath::parse(&format!("users/{folder}/README.md"))
                .is_ok_and(|p| !p.is_in_archive());
        if !fits && !cfg!(feature = "break_caller_folder") {
            return Err(FolderRefused);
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

    /// The router of the caller's own area: `users/<folder>/README.md`.
    pub fn router_path(&self) -> String {
        format!("users/{}/README.md", self.folder)
    }

    /// The caller's own rules: `users/<folder>/preferences.md`.
    pub fn preferences_path(&self) -> String {
        format!("users/{}/preferences.md", self.folder)
    }
}
