//! An in memory storage adapter for tests.
//!
//! It models a git branch: commits with a parent, a full tree of files per
//! commit, and a head. Blob shas are real git blob shas, so they match what
//! GitHub reports for the same content. Commit ids are sha1 hex values
//! derived from a counter, the parent and the message; they are not real git
//! commit shas.
//!
//! A new store holds one root commit with an empty tree, like a new
//! repository with an initial commit.
//!
//! It enforces the storage contract of [`Storage::commit`]: a commit needs
//! at least one change, a Delete of a missing file fails the whole commit,
//! and no path may be both a file and a folder in the parent and the result
//! taken together (`PathIsFolder` or `ParentIsFile`), the same rule as the
//! GitHub adapter. Reads and listings compare paths byte for byte.

use crate::storage::{
    ArchiveLimits, ArchivedFile, BlobSha, Change, CommitId, Entry, EntryKind, FileAtCommit,
    Storage, StorageError,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

struct MemCommit {
    parent: Option<CommitId>,
    tree: BTreeMap<String, String>,
    links: BTreeSet<String>,
    message: String,
}

struct State {
    commits: HashMap<CommitId, MemCommit>,
    head: CommitId,
    counter: u64,
}

/// The in memory store. Not `Send`, like the futures on Workers. Its
/// `Debug` output shows the head and the number of commits, never content.
pub struct MemoryStore {
    state: RefCell<State>,
}

impl fmt::Debug for MemoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.borrow();
        let mut d = f.debug_struct("MemoryStore");
        d.field("head", &state.head)
            .field("commits", &state.commits.len());
        if cfg!(feature = "break_debug_redaction") {
            let trees: Vec<&BTreeMap<String, String>> =
                state.commits.values().map(|c| &c.tree).collect();
            d.field("trees", &trees);
        }
        d.finish()
    }
}

/// True when some file of `tree` lies under `folder/`.
fn holds_folder(tree: &BTreeMap<String, String>, folder: &str) -> bool {
    let prefix = format!("{folder}/");
    tree.range(prefix.clone()..)
        .next()
        .is_some_and(|(p, _)| p.starts_with(&prefix))
}

/// The typed refusal when a path would be both a file and a folder, in the
/// parent and the result taken together, as point 3 of
/// [`Storage::commit`] asks. Each Put is checked in change order: a Put
/// whose path is a folder is `PathIsFolder`; otherwise a Put with a file on
/// its way is `ParentIsFile`. With break_memory_kind_change only the result
/// is checked, so a path may change kind inside one commit.
fn clash(
    parent: &BTreeMap<String, String>,
    result: &BTreeMap<String, String>,
    changes: &[Change],
) -> Option<StorageError> {
    let trees: &[&BTreeMap<String, String>] = if cfg!(feature = "break_memory_kind_change") {
        &[result]
    } else {
        &[parent, result]
    };
    for change in changes {
        let Change::Put { path, .. } = change else {
            continue;
        };
        let typed = |e: StorageError| {
            if cfg!(feature = "break_memory_conflict_typed") {
                StorageError::Adapter {
                    what: "a path would be both a file and a folder",
                    status: None,
                }
            } else {
                e
            }
        };
        if trees.iter().any(|t| holds_folder(t, path)) {
            return Some(typed(StorageError::PathIsFolder));
        }
        let under_file = path
            .match_indices('/')
            .any(|(i, _)| trees.iter().any(|t| t.contains_key(&path[..i])));
        if under_file {
            if cfg!(feature = "break_memory_conflict_kind") {
                return Some(typed(StorageError::PathIsFolder));
            }
            return Some(typed(StorageError::ParentIsFile));
        }
    }
    None
}

fn commit_id(counter: u64, parent: Option<&CommitId>, message: &str) -> CommitId {
    let mut h = sha1_smol::Sha1::new();
    h.update(format!("memory commit {counter}\n").as_bytes());
    h.update(parent.map_or("", CommitId::as_str).as_bytes());
    h.update(b"\n");
    h.update(message.as_bytes());
    CommitId::new(h.digest().to_string())
}

impl MemoryStore {
    /// A store with one root commit and no files.
    pub fn new() -> Self {
        let message = "initial commit";
        let id = commit_id(0, None, message);
        let mut commits = HashMap::new();
        commits.insert(
            id.clone(),
            MemCommit {
                parent: None,
                tree: BTreeMap::new(),
                links: BTreeSet::new(),
                message: message.to_owned(),
            },
        );
        Self {
            state: RefCell::new(State {
                commits,
                head: id,
                counter: 0,
            }),
        }
    }

    /// The message of a commit, for tests.
    pub fn message(&self, id: &CommitId) -> Option<String> {
        self.state
            .borrow()
            .commits
            .get(id)
            .map(|c| c.message.clone())
    }

    /// The parent of a commit, for tests.
    pub fn parent(&self, id: &CommitId) -> Option<CommitId> {
        self.state
            .borrow()
            .commits
            .get(id)
            .and_then(|c| c.parent.clone())
    }

    /// Adds a link (or a submodule) at `path` in a new commit and returns
    /// it, for the tests. A read of it is `NotAFile`; a listing shows it as a
    /// file; a change to it is refused. Its target is never stored.
    pub fn add_link(&self, path: &str) -> CommitId {
        let mut state = self.state.borrow_mut();
        let parent = state.head.clone();
        let before = &state.commits[&parent];
        let (tree, mut links) = (before.tree.clone(), before.links.clone());
        links.insert(path.to_owned());
        state.counter += 1;
        let message = format!("link at {path}");
        let id = commit_id(state.counter, Some(&parent), &message);
        state.commits.insert(
            id.clone(),
            MemCommit {
                parent: Some(parent),
                tree,
                links,
                message,
            },
        );
        state.head = id.clone();
        id
    }

    /// How many commits the store holds, the root commit included.
    pub fn commit_count(&self) -> usize {
        self.state.borrow().commits.len()
    }
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl Storage for MemoryStore {
    async fn head(&self) -> Result<CommitId, StorageError> {
        Ok(self.state.borrow().head.clone())
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        let state = self.state.borrow();
        let commit = state.commits.get(at).ok_or(StorageError::NotFound)?;
        if commit.links.contains(path) && !cfg!(feature = "break_memory_link_read") {
            return Err(StorageError::NotAFile);
        }
        let found = if cfg!(feature = "break_memory_read_exact") {
            commit
                .tree
                .iter()
                .find(|(p, _)| p.trim().eq_ignore_ascii_case(path.trim()))
                .map(|(_, c)| c)
        } else {
            commit.tree.get(path)
        };
        Ok(found.map(|content| FileAtCommit {
            content: content.clone(),
            sha: BlobSha::of(content),
        }))
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        let state = self.state.borrow();
        let Some(commit) = state.commits.get(at) else {
            if cfg!(feature = "break_memory_list_commit") {
                return Ok(Vec::new());
            }
            return Err(StorageError::NotFound);
        };
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let mut found: BTreeMap<String, EntryKind> = BTreeMap::new();
        for path in commit.tree.keys().chain(commit.links.iter()) {
            if let Some(rest) = path.strip_prefix(&prefix) {
                match rest.split_once('/') {
                    Some((dir, _)) => found.insert(dir.to_owned(), EntryKind::Folder),
                    None => found.insert(rest.to_owned(), EntryKind::File),
                };
            }
        }
        if found.is_empty() && !folder.is_empty() {
            return Err(StorageError::NotFound);
        }
        Ok(found
            .into_iter()
            .map(|(name, kind)| Entry { name, kind })
            .collect())
    }

    /// The files of the commit's tree, as one archive. Packed and unpacked
    /// sizes are both the sum of every file's length; links are left out.
    async fn archive(
        &self,
        at: &CommitId,
        keep: &dyn Fn(&str) -> bool,
        limits: &ArchiveLimits,
    ) -> Result<Vec<ArchivedFile>, StorageError> {
        let state = self.state.borrow();
        let commit = state.commits.get(at).ok_or(StorageError::NotFound)?;
        let total: u64 = commit.tree.values().map(|c| c.len() as u64).sum();
        let checked = !cfg!(feature = "break_memory_archive_limits");
        if checked && (total > limits.max_packed_bytes || total > limits.max_unpacked_bytes) {
            return Err(StorageError::OverBudget);
        }
        let mut out = Vec::new();
        let mut kept = 0u64;
        for (path, content) in &commit.tree {
            if !keep(path) {
                continue;
            }
            kept += content.len() as u64;
            if checked && (kept > limits.max_kept_bytes || out.len() >= limits.max_kept_files) {
                return Err(StorageError::OverBudget);
            }
            out.push(ArchivedFile {
                path: path.clone(),
                content: content.as_bytes().to_vec(),
            });
        }
        Ok(out)
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        let mut state = self.state.borrow_mut();
        if *parent != state.head && !cfg!(feature = "break_memory_branch_check") {
            return Err(StorageError::BranchMoved);
        }
        if changes.is_empty() && !cfg!(feature = "break_memory_empty_commit") {
            return Err(StorageError::Adapter {
                what: "a commit needs at least one change",
                status: None,
            });
        }
        let before = &state
            .commits
            .get(parent)
            .ok_or(StorageError::NotFound)?
            .tree;
        let links = state.commits[parent].links.clone();
        for change in changes {
            if links.contains(change.path()) {
                return Err(StorageError::Adapter {
                    what: "a change would replace a link or a submodule",
                    status: None,
                });
            }
        }
        let mut tree = before.clone();
        for change in changes {
            match change {
                Change::Put { path, content } => {
                    tree.insert(path.clone(), content.clone());
                }
                Change::Delete { path } => {
                    if tree.remove(path).is_none() && !cfg!(feature = "break_memory_delete_missing")
                    {
                        return Err(StorageError::NotFound);
                    }
                }
            }
        }
        let refused = if cfg!(feature = "break_memory_file_folder") {
            None
        } else {
            clash(before, &tree, changes)
        };
        if let Some(e) = refused {
            return Err(e);
        }
        state.counter += 1;
        let id = commit_id(state.counter, Some(parent), message);
        state.commits.insert(
            id.clone(),
            MemCommit {
                parent: Some(parent.clone()),
                tree,
                links,
                message: message.to_owned(),
            },
        );
        state.head = id.clone();
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::MemoryStore;
    use crate::guard_suite::block_on;
    use crate::storage::{Change, Storage, StorageError};

    fn put(path: &str, content: &str) -> Change {
        Change::Put {
            path: path.to_owned(),
            content: content.to_owned(),
        }
    }

    // An empty change list and a Delete of a missing file are suite tests
    // now: storage_commit_refuses_empty_changes and
    // storage_commit_is_all_or_nothing in crate::guard_suite.

    #[test]
    fn debug_of_memory_store_hides_content() {
        block_on(async {
            let s = MemoryStore::new();
            let h0 = s.head().await.unwrap();
            s.commit(&h0, &[put("a.md", "distinctive note text 77e2\n")], "m")
                .await
                .unwrap();
            let d = format!("{s:?}");
            assert!(!d.contains("distinctive"), "{d}");
        });
    }

    #[test]
    fn memory_keeps_parent_and_message() {
        block_on(async {
            let s = MemoryStore::new();
            let h0 = s.head().await.unwrap();
            let h1 = s.commit(&h0, &[put("a.md", "x\n")], "first").await.unwrap();
            assert_eq!(s.parent(&h1), Some(h0.clone()));
            assert_eq!(s.message(&h1).as_deref(), Some("first"));
            assert_eq!(s.read(&h0, "a.md").await.unwrap(), None);
        });
    }

    #[test]
    fn memory_refuses_unknown_commit_and_folder() {
        block_on(async {
            let s = MemoryStore::new();
            let h0 = s.head().await.unwrap();
            let nope = crate::storage::CommitId::new("0".repeat(40));
            assert_eq!(s.read(&nope, "a.md").await, Err(StorageError::NotFound));
            assert_eq!(s.list(&h0, "nothing").await, Err(StorageError::NotFound));
            assert_eq!(s.list(&h0, "").await, Ok(vec![]));
        });
    }
}
