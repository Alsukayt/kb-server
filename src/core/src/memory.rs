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
//! and no path may be both a file and a folder (`PathIsFolder` or
//! `ParentIsFile`).

use crate::storage::{
    BlobSha, Change, CommitId, Entry, EntryKind, FileAtCommit, Storage, StorageError,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

struct MemCommit {
    parent: Option<CommitId>,
    tree: BTreeMap<String, String>,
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

/// True when a path of `tree` lies under another path of `tree`, so that
/// one path would be both a file and a folder.
fn file_and_folder(tree: &BTreeMap<String, String>) -> bool {
    tree.keys().any(|path| {
        path.match_indices('/')
            .any(|(i, _)| tree.contains_key(&path[..i]))
    })
}

/// The typed refusal for a tree where one path is both a file and a folder,
/// told from the first Put that causes it: a Put over a folder is
/// `PathIsFolder`, a Put under a file is `ParentIsFile`.
fn clash(tree: &BTreeMap<String, String>, changes: &[Change]) -> StorageError {
    if cfg!(feature = "break_memory_conflict_typed") {
        return StorageError::Adapter {
            what: "a path would be both a file and a folder",
            status: None,
        };
    }
    for change in changes {
        let Change::Put { path, .. } = change else {
            continue;
        };
        let folder = format!("{path}/");
        if tree.keys().any(|p| p.starts_with(&folder)) {
            return StorageError::PathIsFolder;
        }
        let under_file = path
            .match_indices('/')
            .any(|(i, _)| tree.contains_key(&path[..i]));
        if under_file {
            if cfg!(feature = "break_memory_conflict_kind") {
                return StorageError::PathIsFolder;
            }
            return StorageError::ParentIsFile;
        }
    }
    StorageError::PathIsFolder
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
        Ok(commit.tree.get(path).map(|content| FileAtCommit {
            content: content.clone(),
            sha: BlobSha::of(content),
        }))
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        let state = self.state.borrow();
        let commit = state.commits.get(at).ok_or(StorageError::NotFound)?;
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let mut found: BTreeMap<String, EntryKind> = BTreeMap::new();
        for path in commit.tree.keys() {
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
        let mut tree = state
            .commits
            .get(parent)
            .ok_or(StorageError::NotFound)?
            .tree
            .clone();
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
        if file_and_folder(&tree) && !cfg!(feature = "break_memory_file_folder") {
            return Err(clash(&tree, changes));
        }
        state.counter += 1;
        let id = commit_id(state.counter, Some(parent), message);
        state.commits.insert(
            id.clone(),
            MemCommit {
                parent: Some(parent.clone()),
                tree,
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
