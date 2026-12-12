//! Router assembly for kb_router: one router per area, put together into
//! one answer at one commit.
//!
//! The areas, in this fixed order: the root `README.md`, `projects/README.md`
//! and the caller's own `users/<folder>/README.md`. Other people's routers
//! under `users/` are not shown: a version 1 grant is one person's, and the
//! notes of a second person are theirs. A missing router is reported as
//! missing, not as an error. So is a router that is a link or a submodule,
//! with the fixed reason "not a regular file": one bad file never fails the
//! whole answer. Any other storage failure still fails the call.
//!
//! The head is resolved once. The rules and every router are read at that
//! commit, which the answer names, so one answer never mixes two versions
//! of the repository even when another writer moves the branch meanwhile.

use crate::caller::Caller;
use crate::rules::Rules;
use crate::storage::{CommitId, EntryKind, NOT_A_FILE, Storage, StorageError};
use serde_json::{Value, json};
use std::fmt;

/// The root router.
pub const ROOT_ROUTER: &str = "README.md";

/// The router of the projects area.
pub const PROJECTS_ROUTER: &str = "projects/README.md";

/// The routers shown to `caller`, in order.
pub fn router_paths(caller: &Caller) -> Vec<String> {
    vec![
        ROOT_ROUTER.to_owned(),
        PROJECTS_ROUTER.to_owned(),
        caller.router_path(),
    ]
}

/// The area names a caller may ask for: the root, projects and the caller's
/// own folder under users/. Another person's folder is never listed.
pub fn area_names(caller: &Caller) -> Vec<String> {
    vec![
        "root".to_owned(),
        "projects".to_owned(),
        format!("users/{}", caller.folder()),
    ]
}

/// The router file of an area name, or `None` when the name is not one of
/// [`area_names`] for this caller.
pub fn area_path(caller: &Caller, area: &str) -> Option<String> {
    if cfg!(feature = "break_area_privacy")
        && let Some(folder) = area.strip_prefix("users/")
        && !folder.is_empty()
        && !folder.contains('/')
    {
        return Some(format!("users/{folder}/README.md"));
    }
    match area {
        "root" => Some(ROOT_ROUTER.to_owned()),
        "projects" => Some(PROJECTS_ROUTER.to_owned()),
        _ if area == format!("users/{}", caller.folder()) => Some(caller.router_path()),
        _ => None,
    }
}

/// One area's router. Its `Debug` output shows the path and the length
/// only.
#[derive(Clone, PartialEq, Eq)]
pub struct AreaRouter {
    /// The router file.
    pub path: String,
    /// Its content, or `None` when it is missing.
    pub content: Option<String>,
    /// Why it is missing, when it exists but cannot be read as a note: a
    /// link or a submodule. A fixed text, never the link target.
    pub reason: Option<&'static str>,
}

impl fmt::Debug for AreaRouter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("AreaRouter");
        d.field("path", &self.path)
            .field("bytes", &self.content.as_ref().map(String::len));
        if cfg!(feature = "break_debug_redaction") {
            d.field("content", &self.content);
        }
        d.finish()
    }
}

/// The rules and the routers, all at one commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Router {
    /// The commit everything was read at.
    pub commit: CommitId,
    /// The standing rules at that commit.
    pub rules: Rules,
    /// Each area's router, in order.
    pub areas: Vec<AreaRouter>,
}

impl Router {
    /// The routers as JSON, each labelled with its path.
    pub fn areas_json(&self) -> Value {
        let areas: Vec<Value> = self
            .areas
            .iter()
            .map(|a| match &a.content {
                Some(c) => json!({ "path": a.path, "content": c }),
                None => match a.reason {
                    Some(reason) if !cfg!(feature = "break_router_reason") => {
                        json!({ "path": a.path, "missing": true, "reason": reason })
                    }
                    _ => json!({ "path": a.path, "missing": true }),
                },
            })
            .collect();
        Value::Array(areas)
    }
}

/// Reads the rules and the routers for `caller` at the current head.
///
/// With `only`, a router file already checked by [`area_path`], only that
/// router is read. Without it, all of them, as in version 1.
pub async fn assemble<S: Storage>(
    store: &S,
    caller: &Caller,
    only: Option<String>,
) -> Result<Router, StorageError> {
    let commit = store.head().await?;
    let rules = Rules::read(store, &commit, caller).await?;
    let mut paths = match only {
        Some(p) if !cfg!(feature = "break_area_scope") => vec![p],
        _ => router_paths(caller),
    };
    if cfg!(feature = "break_router_privacy") {
        others(store, &commit, &mut paths).await?;
    }
    let mut areas = Vec::with_capacity(paths.len());
    for path in paths {
        let at = if cfg!(feature = "break_router_one_commit") {
            store.head().await?
        } else {
            commit.clone()
        };
        let (content, reason) = match store.read(&at, &path).await {
            Ok(f) => (f.map(|f| f.content), None),
            Err(StorageError::NotAFile) if !cfg!(feature = "break_router_not_a_file") => {
                (None, Some(NOT_A_FILE))
            }
            Err(_) if cfg!(feature = "break_router_swallow") => (None, Some(NOT_A_FILE)),
            Err(e) => return Err(e),
        };
        areas.push(AreaRouter {
            path,
            content,
            reason,
        });
    }
    Ok(Router {
        commit,
        rules,
        areas,
    })
}

/// Only built with break_router_privacy: adds every person's router.
async fn others<S: Storage>(
    store: &S,
    at: &CommitId,
    paths: &mut Vec<String>,
) -> Result<(), StorageError> {
    let entries = match store.list(at, "users").await {
        Ok(e) => e,
        Err(StorageError::NotFound) => return Ok(()),
        Err(e) => return Err(e),
    };
    for e in entries.into_iter().filter(|e| e.kind == EntryKind::Folder) {
        let p = format!("users/{}/README.md", e.name);
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    Ok(())
}
