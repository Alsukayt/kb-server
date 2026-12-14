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

use crate::dates;
use crate::storage::{
    ArchiveLimits, ArchivedFile, BlobSha, Change, CommitId, CommitInfo, Entry, EntryKind,
    FileAtCommit, HistoryQuery, Storage, StorageError,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

struct MemCommit {
    parent: Option<CommitId>,
    tree: BTreeMap<String, String>,
    links: BTreeSet<String>,
    message: String,
    date: String,
}

struct State {
    commits: HashMap<CommitId, MemCommit>,
    head: CommitId,
    counter: u64,
    /// The Unix time the next commit gets; each commit adds one second.
    next_time: i64,
}

/// The time of the first commit of a new store, 15 January 2027 at 08:00
/// UTC. Each commit after it is one second later.
const START_TIME: i64 = 1_800_000_000;

/// The date of the next commit, and the clock one second on.
fn take_time(state: &mut State) -> String {
    let t = state.next_time;
    state.next_time += 1;
    dates::iso_from_unix(t)
}

/// True when `p` is `path` or lies under it. Names match whole segments.
fn names(p: &str, path: &str) -> bool {
    if cfg!(feature = "break_memory_history_prefix") {
        return p.starts_with(path);
    }
    p == path || p.strip_prefix(path).is_some_and(|r| r.starts_with('/'))
}

/// The part of a commit that `path` names: the files, and the links, that
/// are the path or lie under it.
fn slice<'a>(
    tree: &'a BTreeMap<String, String>,
    links: &'a BTreeSet<String>,
    path: &str,
) -> (Vec<(&'a String, &'a String)>, Vec<&'a String>) {
    (
        tree.iter().filter(|(p, _)| names(p, path)).collect(),
        links.iter().filter(|p| names(p, path)).collect(),
    )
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
        let first = dates::iso_from_unix(START_TIME);
        commits.insert(
            id.clone(),
            MemCommit {
                parent: None,
                tree: BTreeMap::new(),
                links: BTreeSet::new(),
                message: message.to_owned(),
                date: first,
            },
        );
        Self {
            state: RefCell::new(State {
                commits,
                head: id,
                counter: 0,
                next_time: START_TIME + 1,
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
        let date = take_time(&mut state);
        state.commits.insert(
            id.clone(),
            MemCommit {
                parent: Some(parent),
                tree,
                links,
                message,
                date,
            },
        );
        state.head = id.clone();
        id
    }

    /// Sets the time the next commit gets, `YYYY-MM-DDTHH:MM:SSZ`. Each
    /// commit after it is one second later. For the tests.
    pub fn set_time(&self, iso: &str) {
        let t = dates::unix_from_iso(iso).expect("a time as YYYY-MM-DDTHH:MM:SSZ");
        self.state.borrow_mut().next_time = t;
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
        let date = take_time(&mut state);
        state.commits.insert(
            id.clone(),
            MemCommit {
                parent: Some(parent.clone()),
                tree,
                links,
                message: message.to_owned(),
                date,
            },
        );
        state.head = id.clone();
        Ok(id)
    }

    /// The commits on the first parent chain from `at` that changed the
    /// path, newest first, within the dates. Dates compare as text, which
    /// is time order for `YYYY-MM-DDTHH:MM:SSZ`.
    async fn history(
        &self,
        at: &CommitId,
        query: &HistoryQuery<'_>,
    ) -> Result<Vec<CommitInfo>, StorageError> {
        let state = self.state.borrow();
        let mut next = Some(at.clone());
        let mut first = true;
        let mut found = Vec::new();
        while let Some(id) = next {
            let Some(commit) = state.commits.get(&id) else {
                if first {
                    return Err(StorageError::NotFound);
                }
                break;
            };
            first = false;
            let parent = commit.parent.as_ref().and_then(|p| state.commits.get(p));
            let changed = query.path.is_empty() || {
                let (no_tree, no_links) = (BTreeMap::new(), BTreeSet::new());
                let (tree, links) = parent.map_or((&no_tree, &no_links), |p| (&p.tree, &p.links));
                slice(&commit.tree, &commit.links, query.path) != slice(tree, links, query.path)
            };
            let after_since = query.since.is_none_or(|s| {
                if cfg!(feature = "break_memory_history_since") {
                    commit.date.as_str() > s
                } else {
                    commit.date.as_str() >= s
                }
            });
            let before_until = query.until.is_none_or(|u| {
                if cfg!(feature = "break_memory_history_until") {
                    commit.date.as_str() < u
                } else {
                    commit.date.as_str() <= u
                }
            });
            if changed && after_since && before_until {
                found.push(CommitInfo {
                    id: id.clone(),
                    date: commit.date.clone(),
                    message: commit.message.clone(),
                });
            }
            next = commit.parent.clone();
        }
        let limit = query.per_page * query.max_pages;
        let over = if cfg!(feature = "break_memory_history_budget") {
            found.len() > limit
        } else {
            found.len() >= limit
        };
        if over {
            return Err(StorageError::OverBudget);
        }
        Ok(found)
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

    fn query<'a>(
        path: &'a str,
        since: Option<&'a str>,
        until: Option<&'a str>,
    ) -> crate::storage::HistoryQuery<'a> {
        crate::storage::HistoryQuery {
            path,
            since,
            until,
            per_page: 100,
            max_pages: 2,
        }
    }

    fn dates_of(list: &[crate::storage::CommitInfo]) -> Vec<&str> {
        list.iter().map(|c| c.date.as_str()).collect()
    }

    #[test]
    fn memory_commit_dates_are_set_and_count_up_by_a_second() {
        block_on(async {
            let s = MemoryStore::new();
            s.set_time("2026-12-01T10:00:00Z");
            let h0 = s.head().await.unwrap();
            let h1 = s.commit(&h0, &[put("a.md", "1\n")], "one").await.unwrap();
            s.commit(&h1, &[put("a.md", "2\n")], "two").await.unwrap();
            let h = s.head().await.unwrap();
            let list = s.history(&h, &query("a.md", None, None)).await.unwrap();
            assert_eq!(
                dates_of(&list),
                ["2026-12-01T10:00:01Z", "2026-12-01T10:00:00Z"]
            );
            assert_eq!(list[1].message, "one");
        });
    }

    #[test]
    fn memory_history_filters_by_path_and_date() {
        block_on(async {
            let s = &MemoryStore::new();
            let commit = |t: &'static str, path: &'static str, text: &'static str| {
                s.set_time(t);
                async move {
                    let h = s.head().await.unwrap();
                    s.commit(&h, &[put(path, text)], text).await.unwrap()
                }
            };
            commit("2026-12-01T10:00:00Z", "notes/a.md", "a1\n").await;
            commit("2026-12-02T10:00:00Z", "notes/b.md", "b1\n").await;
            commit("2026-12-03T10:00:00Z", "notes/a.md", "a2\n").await;
            let h = s.head().await.unwrap();
            let all = |p, since, until| {
                let h = &h;
                async move { s.history(h, &query(p, since, until)).await.unwrap() }
            };
            let list = all("notes", None, None).await;
            assert_eq!(
                dates_of(&list),
                [
                    "2026-12-03T10:00:00Z",
                    "2026-12-02T10:00:00Z",
                    "2026-12-01T10:00:00Z"
                ]
            );
            let list = all("notes/a.md", None, None).await;
            assert_eq!(
                dates_of(&list),
                ["2026-12-03T10:00:00Z", "2026-12-01T10:00:00Z"]
            );
            let list = all("notes", Some("2026-12-02T10:00:00Z"), None).await;
            assert_eq!(
                dates_of(&list),
                ["2026-12-03T10:00:00Z", "2026-12-02T10:00:00Z"]
            );
            let list = all("notes", None, Some("2026-12-02T10:00:00Z")).await;
            assert_eq!(
                dates_of(&list),
                ["2026-12-02T10:00:00Z", "2026-12-01T10:00:00Z"]
            );
            let one = Some("2026-12-02T10:00:00Z");
            assert_eq!(
                dates_of(&all("notes", one, one).await),
                ["2026-12-02T10:00:00Z"]
            );
            let after = Some("2026-12-02T10:00:01Z");
            assert!(all("notes", after, after).await.is_empty());
        });
    }

    #[test]
    fn memory_history_lists_only_commits_that_changed_the_path() {
        block_on(async {
            let s = MemoryStore::new();
            let h0 = s.head().await.unwrap();
            let h1 = s
                .commit(&h0, &[put("notes/a.md", "same\n")], "first")
                .await
                .unwrap();
            let h2 = s
                .commit(&h1, &[put("notes/b.md", "other\n")], "second")
                .await
                .unwrap();
            let h3 = s
                .commit(&h2, &[put("notes/a.md", "same\n")], "no change to a")
                .await
                .unwrap();
            let h4 = s
                .commit(
                    &h3,
                    &[Change::Delete {
                        path: "notes/b.md".to_owned(),
                    }],
                    "delete b",
                )
                .await
                .unwrap();
            let msgs = |list: Vec<crate::storage::CommitInfo>| -> Vec<String> {
                list.into_iter().map(|c| c.message).collect()
            };
            let a = s.history(&h4, &query("notes/a.md", None, None)).await;
            assert_eq!(msgs(a.unwrap()), ["first"]);
            let b = s.history(&h4, &query("notes/b.md", None, None)).await;
            assert_eq!(msgs(b.unwrap()), ["delete b", "second"]);
            let all = s.history(&h4, &query("", None, None)).await.unwrap();
            assert_eq!(all.len(), 5, "the root commit and four more");
            let part = s.history(&h4, &query("notes/a", None, None)).await;
            assert!(part.unwrap().is_empty());
        });
    }

    #[test]
    fn memory_history_refuses_at_the_page_limit_and_for_an_unknown_commit() {
        block_on(async {
            let s = MemoryStore::new();
            let mut head = s.head().await.unwrap();
            let q = crate::storage::HistoryQuery {
                per_page: 2,
                max_pages: 2,
                ..query("notes", None, None)
            };
            for n in 0..3 {
                let text = format!("{n}\n");
                head = s
                    .commit(&head, &[put("notes/a.md", &text)], "m")
                    .await
                    .unwrap();
            }
            assert_eq!(s.history(&head, &q).await.unwrap().len(), 3);
            head = s
                .commit(&head, &[put("notes/a.md", "again\n")], "m")
                .await
                .unwrap();
            assert_eq!(s.history(&head, &q).await, Err(StorageError::OverBudget));
            let nope = crate::storage::CommitId::new("0".repeat(40));
            let got = s.history(&nope, &query("", None, None)).await;
            assert_eq!(got, Err(StorageError::NotFound));
        });
    }
}
