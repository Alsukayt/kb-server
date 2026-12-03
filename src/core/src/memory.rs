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

use crate::storage::{
    BlobSha, Change, CommitId, Entry, EntryKind, FileAtCommit, Storage, StorageError,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug)]
struct MemCommit {
    parent: Option<CommitId>,
    tree: BTreeMap<String, String>,
    message: String,
}

#[derive(Debug)]
struct State {
    commits: HashMap<CommitId, MemCommit>,
    head: CommitId,
    counter: u64,
}

/// The in memory store. Not `Send`, like the futures on Workers.
#[derive(Debug)]
pub struct MemoryStore {
    state: RefCell<State>,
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
        if changes.is_empty() {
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
                    tree.remove(path).ok_or(StorageError::NotFound)?;
                }
            }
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

    #[test]
    fn memory_commit_is_all_or_nothing() {
        block_on(async {
            let s = MemoryStore::new();
            let h0 = s.head().await.unwrap();
            let bad = [
                put("a.md", "x\n"),
                Change::Delete {
                    path: "missing.md".to_owned(),
                },
            ];
            assert_eq!(s.commit(&h0, &bad, "m").await, Err(StorageError::NotFound));
            assert_eq!(s.head().await.unwrap(), h0);
            assert_eq!(s.read(&h0, "a.md").await.unwrap(), None);
            assert_eq!(s.commit_count(), 1);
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
            assert!(matches!(
                s.commit(&h0, &[], "m").await,
                Err(StorageError::Adapter { .. })
            ));
        });
    }
}
