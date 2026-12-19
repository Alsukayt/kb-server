//! The guard suite: the tests every storage adapter must pass unchanged.
//!
//! Each test is a public async function that takes a store and panics when
//! a guard does not hold. The [`guard_suite!`](crate::guard_suite!) macro
//! turns all of them into `#[test]` functions. A storage adapter runs the
//! whole suite with:
//!
//! ```ignore
//! // In the adapter's tests, with kb-core as a dev dependency with the
//! // feature test-support. The closure gets the test name and returns a
//! // store and the folder that test may use.
//! mod guard_suite {
//!     kb_core::guard_suite!(|test: &str| {
//!         (my_adapter::Store::for_test(), format!("guard-suite/{test}"))
//!     });
//! }
//! ```
//!
//! Every test runs inside its own folder, through [`Under`]: each path the
//! test uses is put under that folder before it reaches the store. So the
//! repository does not need to be empty, and files outside the folder are
//! never read or changed. The folder `""` is the repository root. The folder
//! must not exist yet when the test starts. Tests on one branch must run one
//! at a time (`--test-threads=1`), because a commit by another test moves
//! the branch.
//!
//! The suite needs no runtime: [`block_on`] is a tiny executor that parks
//! the test thread until the future wakes it.
//!
//! Every value written by the suite is invented.

use crate::caller::{Caller, Scope};
use crate::commit::{CommitContext, ContextField};
use crate::dates;
use crate::history::{self, History, HistoryError, Limits, Refusal, Request as HistoryRequest};
use crate::path::PathRule;
use crate::proposals::{ProposeRequest, Proposed, propose};
use crate::storage::{
    BlobSha, Change, CommitId, CommitInfo, Entry, EntryKind, FileAtCommit, HistoryQuery, Storage,
    StorageError,
};
use crate::writes::{
    self, AppendRequest, CrIn, EditRequest, MoveRequest, ReplaceSectionRequest, WriteError,
    WriteOutcome, WriteRequest, append,
};
use std::cell::RefCell;
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

/// Turns every test of the guard suite into a `#[test]` function.
///
/// The argument is a closure, or any value callable as
/// `fn(&'static str) -> (S, String)` with `S: Storage`. It receives the test
/// name and returns a store and the folder the test runs in.
#[macro_export]
macro_rules! guard_suite {
    ($make:expr) => {
        $crate::__guard_suite_tests!($make;
            storage_blob_sha_matches_git,
            storage_read_absent_is_none,
            storage_reads_old_commits,
            storage_lists_a_folder,
            storage_commit_refuses_stale_parent,
            storage_commit_refuses_empty_changes,
            storage_commit_is_all_or_nothing,
            storage_refuses_file_and_folder_on_one_path,
            storage_refuses_change_of_kind_in_one_commit,
            storage_reads_compare_paths_exactly,
            storage_unknown_commit_is_not_found,
            append_adds_text_at_end_of_section,
            append_to_empty_section,
            append_ignores_headings_in_code,
            append_refuses_missing_heading,
            append_refuses_repeated_heading,
            append_refuses_crlf_file,
            append_refuses_crlf_text,
            append_refuses_empty_text,
            append_refuses_missing_file,
            append_checks_path,
            append_refuses_archive,
            append_refuses_moved_branch,
            edit_replaces_one_passage,
            edit_refuses_missing_passage,
            edit_refuses_repeated_passage,
            edit_refuses_empty_passage,
            edit_refuses_stale_sha,
            edit_refuses_crlf_file,
            edit_refuses_crlf_passage,
            edit_refuses_crlf_replacement,
            edit_refuses_missing_file,
            edit_checks_path,
            edit_refuses_archive,
            edit_refuses_moved_branch,
            replace_section_replaces_body,
            replace_section_last_and_empty,
            replace_section_refuses_missing_heading,
            replace_section_refuses_repeated_heading,
            replace_section_refuses_stale_sha,
            replace_section_refuses_crlf_file,
            replace_section_refuses_crlf_text,
            replace_section_refuses_missing_file,
            replace_section_checks_path,
            replace_section_refuses_archive,
            replace_section_refuses_outline_change,
            replace_section_refuses_moved_branch,
            replace_section_refuses_shrink,
            replace_section_allows_short_now_refresh,
            replace_section_refuses_unclosed_fence_at_end,
            replace_section_refuses_hidden_headings,
            append_refuses_now,
            append_refuses_now_in_any_case,
            write_creates_file,
            write_replaces_with_sha,
            write_allows_half_and_allow_shrink,
            write_refuses_existing_without_sha,
            write_refuses_stale_sha,
            write_refuses_sha_for_absent_file,
            write_refuses_shrink,
            write_refuses_crlf,
            write_checks_path,
            write_refuses_archive,
            write_refuses_moved_branch,
            write_refuses_file_under_a_file,
            write_accepts_skill_file,
            write_refuses_skill_name_in_other_case,
            write_refuses_file_over_a_folder,
            write_refuses_file_under_a_plain_file,
            size_write_refuses_new_note_above_limit,
            size_write_allows_note_at_limit,
            size_write_allows_smaller_result_above_limit,
            size_write_refuses_growth_above_limit,
            size_append_refuses_above_limit,
            size_log_append_refuses_above_limit,
            size_log_append_allows_above_note_limit,
            size_log_limits_file_sets_the_log_limit,
            size_edit_refuses_above_limit,
            size_replace_section_refuses_above_limit,
            size_limits_file_sets_the_limits,
            size_routers_hold_to_their_limits,
            size_malformed_limits_refuse_every_write,
            size_move_refuses_router_above_limit,
            size_move_allows_note_at_limit,
            size_move_allows_note_above_limit,
            move_renames_in_one_commit,
            move_out_of_archive,
            move_refuses_existing_destination,
            move_refuses_absent_source,
            move_refuses_empty_source,
            move_checks_source_path,
            move_checks_destination_path,
            move_refuses_moved_branch,
            move_refuses_destination_over_a_folder,
            move_refuses_destination_under_a_plain_file,
            commit_message_holds_client_session_reason,
            commit_message_accepts_200_bytes,
            every_write_refuses_empty_reason,
            every_write_refuses_empty_client,
            every_write_refuses_empty_session,
            every_write_refuses_control_characters,
            every_write_refuses_line_separators,
            every_write_refuses_format_characters,
            every_write_refuses_long_context,
            log_append_creates_the_month_file,
            log_append_to_a_new_file_needs_the_fixed_heading,
            log_append_refuses_a_bad_log_path,
            log_append_refuses_a_heading_in_text,
            log_append_targets_only_the_entries_heading,
            log_edit_is_refused,
            log_replace_section_is_refused,
            log_write_is_refused,
            log_move_out_is_refused,
            log_move_in_is_refused,
            history_lists_commits_newest_first_with_reason_and_client,
            history_filters_by_file_and_folder,
            history_filters_by_date,
            history_refuses_bad_dates,
            history_refuses_a_path_outside_the_base,
            history_shows_at_most_the_cap,
            history_refuses_a_range_with_too_many_commits,
            history_reads_every_page,
            history_never_returns_note_text_or_a_diff,
            history_json_has_only_the_listed_fields,
            history_hides_another_persons_personal_folder,
            history_leaves_out_logs_and_proposals_unless_asked,
            history_hides_another_persons_proposals,
            history_omits_unrecorded_commits_where_other_personal_folders_lie,
            history_shows_no_reason_when_the_subject_names_another_path,
            history_reads_from_the_commit_given,
            history_of_an_unknown_commit_is_not_found,
            propose_creates_the_month_file,
            propose_starts_a_new_file_each_month,
            propose_refuses_headings_and_now_in_the_fact,
            propose_refuses_crlf_and_empty_fact,
            propose_refuses_control_and_format_characters_in_the_fact,
            propose_validates_the_source,
            propose_validates_the_target,
            propose_validates_the_dates,
            propose_refuses_a_bad_folder,
            size_propose_refuses_above_limit,
            size_propose_allows_above_note_limit,
            proposals_change_only_through_propose,
            proposals_edit_changes_only_the_status,
            proposals_refuse_a_crlf_file,
            short_rules_ride_on_writes_and_reads,
            short_rules_leave_the_router_whole,
            short_rules_fail_closed_without_the_section,
            short_rules_of_one_file_never_push_out_another,
        );
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __guard_suite_tests {
    ($make:expr; $($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let make = $make;
                let (store, folder) = make(stringify!($name));
                $crate::guard_suite::block_on($crate::guard_suite::$name(
                    $crate::guard_suite::Under::new(store, &folder),
                ));
            }
        )*
    };
}

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs a future to completion on the current thread. It parks the thread
/// while the future is pending and wakes when the future's waker is called.
pub fn block_on<F: Future>(fut: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => thread::park(),
        }
    }
}

/// Wraps any store. It records every commit message the core sends, and can
/// commit a change of its own just before the next commit goes through, as
/// another writer would.
pub struct Probe<S> {
    inner: S,
    messages: RefCell<Vec<String>>,
    interfere: RefCell<Option<Vec<Change>>>,
    histories: RefCell<usize>,
}

impl<S: Storage> Probe<S> {
    /// Wraps `inner`.
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            messages: RefCell::new(Vec::new()),
            interfere: RefCell::new(None),
            histories: RefCell::new(0),
        }
    }

    /// How many commit listings were asked of the store through the probe.
    pub fn histories(&self) -> usize {
        *self.histories.borrow()
    }

    /// Before the next commit reaches the store, commits `changes` on the
    /// head, as a concurrent writer.
    pub fn interfere_once(&self, changes: Vec<Change>) {
        *self.interfere.borrow_mut() = Some(changes);
    }

    /// The messages of every commit sent through the probe, in order.
    pub fn messages(&self) -> Vec<String> {
        self.messages.borrow().clone()
    }
}

impl<S: Storage> Storage for Probe<S> {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.inner.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        self.inner.read(at, path).await
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.inner.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        let other = self.interfere.borrow_mut().take();
        if let Some(other) = other {
            let head = self.inner.head().await?;
            self.inner
                .commit(&head, &other, "guard suite: a concurrent writer")
                .await?;
        }
        self.messages.borrow_mut().push(message.to_owned());
        self.inner.commit(parent, changes, message).await
    }

    async fn history(
        &self,
        at: &CommitId,
        query: &HistoryQuery<'_>,
    ) -> Result<Vec<CommitInfo>, StorageError> {
        *self.histories.borrow_mut() += 1;
        self.inner.history(at, query).await
    }
}

/// Wraps any store and puts every path under one folder, so a test sees
/// that folder as the root. The folder `""` is the store's own root.
pub struct Under<S> {
    inner: S,
    folder: String,
}

impl<S: Storage> Under<S> {
    /// Wraps `inner`. Slashes around `folder` are ignored.
    pub fn new(inner: S, folder: &str) -> Self {
        Self {
            inner,
            folder: folder.trim_matches('/').to_owned(),
        }
    }

    fn full(&self, path: &str) -> String {
        match (self.folder.is_empty(), path.is_empty()) {
            (true, _) => path.to_owned(),
            (false, true) => self.folder.clone(),
            (false, false) => format!("{}/{path}", self.folder),
        }
    }
}

impl<S: Storage> Storage for Under<S> {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.inner.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        self.inner.read(at, &self.full(path)).await
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.inner.list(at, &self.full(folder)).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        let changes: Vec<Change> = changes
            .iter()
            .map(|c| match c {
                Change::Put { path, content } => Change::Put {
                    path: self.full(path),
                    content: content.clone(),
                },
                Change::Delete { path } => Change::Delete {
                    path: self.full(path),
                },
            })
            .collect();
        self.inner.commit(parent, &changes, message).await
    }

    async fn archive(
        &self,
        at: &CommitId,
        keep: &dyn Fn(&str) -> bool,
        limits: &crate::storage::ArchiveLimits,
    ) -> Result<Vec<crate::storage::ArchivedFile>, StorageError> {
        let prefix = self.full("x");
        let prefix = prefix.strip_suffix('x').unwrap_or("").to_owned();
        let inside = |p: &str| p.strip_prefix(prefix.as_str()).is_some_and(keep);
        let mut files = self.inner.archive(at, &inside, limits).await?;
        for f in &mut files {
            f.path = f.path.split_off(prefix.len());
        }
        Ok(files)
    }

    async fn history(
        &self,
        at: &CommitId,
        query: &HistoryQuery<'_>,
    ) -> Result<Vec<CommitInfo>, StorageError> {
        let full = self.full(query.path);
        let query = HistoryQuery {
            path: &full,
            ..*query
        };
        self.inner.history(at, &query).await
    }
}

// Helpers.

const CLIENT: &str = "guard-suite-client";
const SESSION: &str = "guard-suite-session-0001";
const REASON: &str = "guard suite check";

/// The commit context the suite uses.
pub fn context() -> CommitContext {
    CommitContext {
        client: CLIENT.to_owned(),
        session: SESSION.to_owned(),
        reason: REASON.to_owned(),
    }
}

fn put(path: &str, content: &str) -> Change {
    Change::Put {
        path: path.to_owned(),
        content: content.to_owned(),
    }
}

/// Writes files straight through the storage, without the core.
async fn seed<S: Storage>(s: &S, files: &[(&str, &str)]) -> CommitId {
    let head = s.head().await.expect("head");
    let changes: Vec<Change> = files.iter().map(|(p, c)| put(p, c)).collect();
    s.commit(&head, &changes, "guard suite: seed")
        .await
        .expect("seed commit")
}

async fn head<S: Storage>(s: &S) -> CommitId {
    s.head().await.expect("head")
}

async fn at_head<S: Storage>(s: &S, path: &str) -> Option<String> {
    let h = head(s).await;
    s.read(&h, path).await.expect("read").map(|f| f.content)
}

async fn sha_at_head<S: Storage>(s: &S, path: &str) -> String {
    let h = head(s).await;
    s.read(&h, path)
        .await
        .expect("read")
        .expect("file exists")
        .sha
        .as_str()
        .to_owned()
}

/// Asserts the write was refused with exactly `want`.
fn refused(got: Result<WriteOutcome, WriteError>, want: &WriteError) {
    match got {
        Ok(o) => panic!("expected the refusal {want:?}, the write succeeded: {o:?}"),
        Err(e) => assert_eq!(&e, want),
    }
}

/// Asserts the write was refused with the error whose debug text is `want`.
/// Used where the error variant is new, so the test compiled before it.
fn refused_as(got: Result<WriteOutcome, WriteError>, want: &str) {
    match got {
        Ok(o) => panic!("expected the refusal {want}, the write succeeded: {o:?}"),
        Err(e) => assert_eq!(format!("{e:?}"), want),
    }
}

/// Asserts the write was refused by the storage with `want`, and that the
/// answer says so in plain words.
fn refused_by_storage(got: Result<WriteOutcome, WriteError>, want: StorageError, text: &str) {
    match got {
        Ok(o) => panic!("expected a storage refusal, the write succeeded: {o:?}"),
        Err(e) => {
            assert_eq!(e, WriteError::Storage(want));
            assert_eq!(e.to_string(), text);
        }
    }
}

/// Paths every write refuses, with the exact refusal. With `archive`, a
/// path inside an archive folder too (append, edit and write refuse it).
fn bad_paths(archive: bool) -> Vec<(&'static str, WriteError)> {
    let mut v = vec![
        ("../x.md", WriteError::InvalidPath(PathRule::DotSegment)),
        ("/x.md", WriteError::InvalidPath(PathRule::EmptySegment)),
        ("a\\b.md", WriteError::InvalidPath(PathRule::Character)),
        (
            ".github/x.md",
            WriteError::InvalidPath(PathRule::DotSegment),
        ),
        ("a%2e.md", WriteError::InvalidPath(PathRule::Character)),
        ("Notes/A.md", WriteError::InvalidPath(PathRule::Uppercase)),
    ];
    if archive {
        v.push(("x/archive/y.md", WriteError::Archive));
    }
    v
}

/// Asserts the write for `path` was refused with exactly `want`.
fn refused_for(path: &str, got: Result<WriteOutcome, WriteError>, want: &WriteError) {
    match got {
        Ok(o) => panic!("{path}: expected the refusal {want:?}, the write succeeded: {o:?}"),
        Err(e) => assert_eq!(&e, want, "{path}"),
    }
}

/// Asserts the write succeeded and its outcome matches the store at head.
async fn written<S: Storage>(
    s: &S,
    got: Result<WriteOutcome, WriteError>,
    path: &str,
    content: &str,
) {
    let o = match got {
        Ok(o) => o,
        Err(e) => panic!("expected success, refused: {e:?}"),
    };
    assert_eq!(o.commit, head(s).await);
    assert_eq!(o.path, path);
    assert_eq!(at_head(s, path).await.as_deref(), Some(content));
    assert_eq!(o.sha, BlobSha::of(content));
    assert_eq!(o.sha.as_str(), sha_at_head(s, path).await);
}

const DECISIONS: &str = "---
title: Alpha decisions
updated: 2026-12-01
---
# Alpha decisions

## Open

- Pick a name for the sample tool.

## Closed

- 2026-11-30: chose plain markdown files.
";

const LOG: &str = "# Log\n\n## Items\n\n- first item\n";

fn append_req<'a>(path: &'a str, heading: &'a str, text: &'a str) -> AppendRequest<'a> {
    AppendRequest {
        path,
        heading,
        text,
    }
}

fn edit_req<'a>(
    path: &'a str,
    expect_sha: &'a str,
    passage: &'a str,
    replacement: &'a str,
) -> EditRequest<'a> {
    EditRequest {
        path,
        expect_sha,
        passage,
        replacement,
    }
}

fn write_req<'a>(path: &'a str, content: &'a str, expect_sha: Option<&'a str>) -> WriteRequest<'a> {
    WriteRequest {
        path,
        content,
        expect_sha,
        allow_shrink: false,
    }
}

fn move_req<'a>(from: &'a str, to: &'a str) -> MoveRequest<'a> {
    MoveRequest { from, to }
}

// Tests: storage.

/// The storage reports git blob shas.
pub async fn storage_blob_sha_matches_git<S: Storage>(store: S) {
    seed(&store, &[("notes/hello.md", "hello\n")]).await;
    // Reference value from `git hash-object --stdin` for "hello\n".
    assert_eq!(
        sha_at_head(&store, "notes/hello.md").await,
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
}

/// Reading a file that does not exist gives `None`, not an error.
pub async fn storage_read_absent_is_none<S: Storage>(store: S) {
    seed(&store, &[("notes/a.md", "a\n")]).await;
    let h = head(&store).await;
    assert_eq!(store.read(&h, "notes/b.md").await, Ok(None));
}

/// A read at an older commit gives the content of that commit.
pub async fn storage_reads_old_commits<S: Storage>(store: S) {
    let first = seed(&store, &[("notes/a.md", "first\n")]).await;
    seed(&store, &[("notes/a.md", "second\n")]).await;
    let old = store.read(&first, "notes/a.md").await.unwrap().unwrap();
    assert_eq!(old.content, "first\n");
    assert_eq!(
        at_head(&store, "notes/a.md").await.as_deref(),
        Some("second\n")
    );
}

/// Listing gives the direct entries of a folder, sorted.
pub async fn storage_lists_a_folder<S: Storage>(store: S) {
    seed(
        &store,
        &[
            ("projects/beta/overview.md", "b\n"),
            ("projects/README.md", "r\n"),
            ("projects/alpha/overview.md", "a\n"),
            ("glossary.md", "g\n"),
        ],
    )
    .await;
    let h = head(&store).await;
    let entry = |name: &str, kind| Entry {
        name: name.to_owned(),
        kind,
    };
    assert_eq!(
        store.list(&h, "projects").await.unwrap(),
        vec![
            entry("README.md", EntryKind::File),
            entry("alpha", EntryKind::Folder),
            entry("beta", EntryKind::Folder),
        ]
    );
    assert_eq!(
        store.list(&h, "").await.unwrap(),
        vec![
            entry("glossary.md", EntryKind::File),
            entry("projects", EntryKind::Folder),
        ]
    );
}

/// A commit whose parent is not the head is refused, and nothing moves.
pub async fn storage_commit_refuses_stale_parent<S: Storage>(store: S) {
    let h0 = head(&store).await;
    let h1 = store
        .commit(&h0, &[put("notes/a.md", "a\n")], "guard suite: first")
        .await
        .unwrap();
    let late = store
        .commit(&h0, &[put("notes/b.md", "b\n")], "guard suite: late")
        .await;
    assert_eq!(late, Err(StorageError::BranchMoved));
    assert_eq!(head(&store).await, h1);
    assert_eq!(at_head(&store, "notes/b.md").await, None);
}

/// A commit with no changes is refused with an adapter error.
pub async fn storage_commit_refuses_empty_changes<S: Storage>(store: S) {
    seed(&store, &[("notes/a.md", "a\n")]).await;
    let h = head(&store).await;
    let got = store.commit(&h, &[], "guard suite: empty").await;
    assert!(matches!(got, Err(StorageError::Adapter { .. })), "{got:?}");
    assert_eq!(head(&store).await, h);
}

/// A commit is all or nothing: a Delete of a file that does not exist fails
/// the whole commit, and the Put beside it is not written.
pub async fn storage_commit_is_all_or_nothing<S: Storage>(store: S) {
    seed(&store, &[("notes/a.md", "a\n")]).await;
    let h = head(&store).await;
    let changes = [
        put("notes/b.md", "b\n"),
        Change::Delete {
            path: "notes/missing.md".to_owned(),
        },
    ];
    let got = store.commit(&h, &changes, "guard suite: partial").await;
    assert!(
        matches!(
            got,
            Err(StorageError::NotFound | StorageError::Adapter { .. })
        ),
        "{got:?}"
    );
    assert_eq!(head(&store).await, h);
    assert_eq!(at_head(&store, "notes/b.md").await, None);
}

/// A commit that would leave one path both a file and a folder is refused,
/// and nothing is committed: a file under a file is `ParentIsFile`, a file
/// over a folder is `PathIsFolder`, and both inside one commit is either.
pub async fn storage_refuses_file_and_folder_on_one_path<S: Storage>(store: S) {
    seed(&store, &[("notes/a.md", "a\n"), ("notes/x.md/y.md", "y\n")]).await;
    let h = head(&store).await;
    let either = [StorageError::ParentIsFile, StorageError::PathIsFolder];
    let cases = [
        (vec![put("notes/a.md/b.md", "b\n")], &either[..1]),
        (vec![put("notes/a.md/c/d.md", "d\n")], &either[..1]),
        (vec![put("notes/x.md", "x\n")], &either[1..]),
        (
            vec![put("new/f.md", "f\n"), put("new/f.md/g.md", "g\n")],
            &either[..],
        ),
    ];
    for (changes, allowed) in cases {
        let got = store.commit(&h, &changes, "guard suite: clash").await;
        assert!(
            got.as_ref().is_err_and(|e| allowed.contains(e)),
            "{changes:?}: want one of {allowed:?}, got {got:?}"
        );
        assert_eq!(head(&store).await, h);
    }
}

/// A path that changes kind inside one commit is refused, although the
/// final tree alone holds no clash: the check runs over the parent and the
/// result together. A Put under a file that the same commit deletes is
/// `ParentIsFile`. A Put over a folder that the same commit empties is
/// `PathIsFolder`. The order of the changes does not matter.
pub async fn storage_refuses_change_of_kind_in_one_commit<S: Storage>(store: S) {
    seed(
        &store,
        &[("notes/alpha", "plain file\n"), ("old/y.md", "y\n")],
    )
    .await;
    let h = head(&store).await;
    let delete = |path: &str| Change::Delete {
        path: path.to_owned(),
    };
    let cases = [
        (
            vec![delete("notes/alpha"), put("notes/alpha/b.md", "b\n")],
            StorageError::ParentIsFile,
        ),
        (
            vec![put("notes/alpha/b.md", "b\n"), delete("notes/alpha")],
            StorageError::ParentIsFile,
        ),
        (
            vec![delete("old/y.md"), put("old", "x\n")],
            StorageError::PathIsFolder,
        ),
        (
            vec![put("old", "x\n"), delete("old/y.md")],
            StorageError::PathIsFolder,
        ),
    ];
    for (changes, want) in cases {
        let got = store.commit(&h, &changes, "guard suite: kind change").await;
        assert_eq!(got, Err(want), "{changes:?}");
        assert_eq!(head(&store).await, h, "{changes:?}");
    }
    assert_eq!(
        at_head(&store, "notes/alpha").await.as_deref(),
        Some("plain file\n")
    );
    assert_eq!(at_head(&store, "old/y.md").await.as_deref(), Some("y\n"));
}

/// Reads and listings compare paths byte for byte: no folding of letter
/// case, no trimming of spaces. The core's read privacy rule relies on it:
/// a path it lets through in another case or with a space must not reach
/// a private file.
pub async fn storage_reads_compare_paths_exactly<S: Storage>(store: S) {
    seed(&store, &[("users/a/personal/x.md", "x\n")]).await;
    let h = head(&store).await;
    let found = store.read(&h, "users/a/personal/x.md").await;
    assert!(matches!(found, Ok(Some(_))), "{found:?}");
    for p in [
        "Users/a/personal/x.md",
        "users/A/personal/x.md",
        "users/a/Personal/x.md",
        "users/a/personal/X.md",
        "users/a/personal /x.md",
        "users/a/personal/x.md ",
        " users/a/personal/x.md",
    ] {
        assert_eq!(store.read(&h, p).await, Ok(None), "{p:?}");
    }
    for folder in ["Users/a/personal", "users/a/personal ", "users/A"] {
        assert_eq!(
            store.list(&h, folder).await,
            Err(StorageError::NotFound),
            "{folder:?}"
        );
    }
}

/// An unknown commit is `NotFound` for a read and for a listing of the
/// root alike. kb_read answers a private path by listing the root, and
/// relies on that answer matching the answer of a read.
pub async fn storage_unknown_commit_is_not_found<S: Storage>(store: S) {
    seed(&store, &[("a.md", "a\n")]).await;
    let h = head(&store).await;
    let listed = store.list(&h, "").await;
    assert!(listed.is_ok(), "{listed:?}");
    let unknown = CommitId::new("0".repeat(40));
    assert_eq!(
        store.read(&unknown, "a.md").await,
        Err(StorageError::NotFound)
    );
    assert_eq!(store.list(&unknown, "").await, Err(StorageError::NotFound));
}

// Tests: append.

/// Append puts the text after the last line of the section.
pub async fn append_adds_text_at_end_of_section<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("projects/alpha/decisions.md", DECISIONS)]).await;
    let got = append(
        &s,
        &context(),
        append_req(
            "projects/alpha/decisions.md",
            "## Open",
            "- Choose a colour scheme.\n",
        ),
    )
    .await;
    let want = DECISIONS.replace(
        "- Pick a name for the sample tool.\n",
        "- Pick a name for the sample tool.\n- Choose a colour scheme.\n",
    );
    written(&s, got, "projects/alpha/decisions.md", &want).await;

    let got = append(
        &s,
        &context(),
        append_req(
            "projects/alpha/decisions.md",
            "## Closed",
            "- 2026-12-02: kept LF.",
        ),
    )
    .await;
    let want = format!("{want}- 2026-12-02: kept LF.\n");
    written(&s, got, "projects/alpha/decisions.md", &want).await;
}

/// Append to a section with no lines leaves one blank line on each side.
pub async fn append_to_empty_section<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(
        &s,
        &[("notes/plan.md", "# Plan\n\n## Empty\n\n## Next\n\ntext\n")],
    )
    .await;
    let got = append(
        &s,
        &context(),
        append_req("notes/plan.md", "## Empty", "first line"),
    )
    .await;
    written(
        &s,
        got,
        "notes/plan.md",
        "# Plan\n\n## Empty\n\nfirst line\n\n## Next\n\ntext\n",
    )
    .await;
}

/// A heading inside a code block is not a heading.
pub async fn append_ignores_headings_in_code<S: Storage>(store: S) {
    let s = Probe::new(store);
    let file = "# Log\n\n## Items\n\n- one\n\n## Example\n\n```\n## Items\n```\n";
    seed(&s, &[("notes/log.md", file)]).await;
    let got = append(
        &s,
        &context(),
        append_req("notes/log.md", "## Items", "- two"),
    )
    .await;
    let want = "# Log\n\n## Items\n\n- one\n- two\n\n## Example\n\n```\n## Items\n```\n";
    written(&s, got, "notes/log.md", want).await;
}

/// A heading that is not there is refused, listing the headings that are.
pub async fn append_refuses_missing_heading<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("projects/alpha/decisions.md", DECISIONS)]).await;
    let before = head(&s).await;
    let existing = vec![
        "# Alpha decisions".to_owned(),
        "## Open".to_owned(),
        "## Closed".to_owned(),
    ];
    for heading in ["## Later", "Open", "### Open", "## open"] {
        let got = append(
            &s,
            &context(),
            append_req("projects/alpha/decisions.md", heading, "- text"),
        )
        .await;
        refused(
            got,
            &WriteError::HeadingMissing {
                existing: existing.clone(),
            },
        );
    }
    assert_eq!(head(&s).await, before);
}

/// A heading that appears twice is refused with the count.
pub async fn append_refuses_repeated_heading<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(
        &s,
        &[("notes/log.md", "# Log\n\n## Day\n\na\n\n## Day\n\nb\n")],
    )
    .await;
    let before = head(&s).await;
    let got = append(&s, &context(), append_req("notes/log.md", "## Day", "c")).await;
    refused(got, &WriteError::HeadingRepeated { count: 2 });
    assert_eq!(head(&s).await, before);
}

/// A file with Windows line endings is refused.
pub async fn append_refuses_crlf_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(
        &s,
        &[("notes/log.md", "# Log\r\n\r\n## Items\r\n\r\n- one\r\n")],
    )
    .await;
    let before = head(&s).await;
    let got = append(
        &s,
        &context(),
        append_req("notes/log.md", "## Items", "- two"),
    )
    .await;
    refused(got, &WriteError::CarriageReturn(CrIn::File));
    assert_eq!(head(&s).await, before);
}

/// Text with a carriage return is refused.
pub async fn append_refuses_crlf_text<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/log.md", LOG)]).await;
    let before = head(&s).await;
    let got = append(
        &s,
        &context(),
        append_req("notes/log.md", "## Items", "- two\r\n- three"),
    )
    .await;
    refused(got, &WriteError::CarriageReturn(CrIn::Text));
    assert_eq!(head(&s).await, before);
}

/// Empty text is refused.
pub async fn append_refuses_empty_text<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/log.md", LOG)]).await;
    let before = head(&s).await;
    for text in ["", "  \n\n "] {
        let got = append(&s, &context(), append_req("notes/log.md", "## Items", text)).await;
        refused(got, &WriteError::EmptyText);
    }
    assert_eq!(head(&s).await, before);
}

/// Append to a file that does not exist is refused.
pub async fn append_refuses_missing_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/log.md", LOG)]).await;
    let got = append(
        &s,
        &context(),
        append_req("notes/other.md", "## Items", "x"),
    )
    .await;
    refused(got, &WriteError::NotFound);
}

/// Append checks the path rule, even for a file that exists, and refuses
/// an archive folder.
pub async fn append_checks_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("Notes/A.md", LOG)]).await;
    let before = head(&s).await;
    for (p, want) in bad_paths(true) {
        let got = append(&s, &context(), append_req(p, "## Items", "- x")).await;
        refused_for(p, got, &want);
    }
    assert_eq!(head(&s).await, before);
}

/// Append refuses any file inside an archive folder.
pub async fn append_refuses_archive<S: Storage>(store: S) {
    let s = Probe::new(store);
    let paths = ["archive/old-log.md", "projects/alpha/archive/old-log.md"];
    seed(&s, &[(paths[0], LOG), (paths[1], LOG)]).await;
    let before = head(&s).await;
    for p in paths {
        let got = append(&s, &context(), append_req(p, "## Items", "- x")).await;
        refused(got, &WriteError::Archive);
    }
    assert_eq!(head(&s).await, before);
}

/// Append is refused when another commit lands between its read and its
/// commit, and the other change is kept.
pub async fn append_refuses_moved_branch<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/log.md", LOG)]).await;
    let other = "# Log\n\n## Items\n\n- written by another session\n";
    s.interfere_once(vec![put("notes/log.md", other)]);
    let got = append(
        &s,
        &context(),
        append_req("notes/log.md", "## Items", "- mine"),
    )
    .await;
    refused(got, &WriteError::BranchMoved);
    assert_eq!(at_head(&s, "notes/log.md").await.as_deref(), Some(other));
}

// Tests: edit.

/// Edit replaces exactly one passage.
pub async fn edit_replaces_one_passage<S: Storage>(store: S) {
    let s = Probe::new(store);
    let file = "# Alpha\n\nStatus: draft.\nOwner: sample team.\n";
    seed(&s, &[("projects/alpha/overview.md", file)]).await;
    let sha = sha_at_head(&s, "projects/alpha/overview.md").await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req(
            "projects/alpha/overview.md",
            &sha,
            "Status: draft.",
            "Status: active.",
        ),
    )
    .await;
    written(
        &s,
        got,
        "projects/alpha/overview.md",
        "# Alpha\n\nStatus: active.\nOwner: sample team.\n",
    )
    .await;
}

/// A passage that is not there is refused.
pub async fn edit_refuses_missing_passage<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "Status: draft.\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/a.md", &sha, "Status: final.", "Status: x."),
    )
    .await;
    refused(got, &WriteError::PassageMissing);
    assert_eq!(head(&s).await, before);
}

/// A passage found more than once is refused with the count, overlapping
/// matches included.
pub async fn edit_refuses_repeated_passage<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(
        &s,
        &[
            ("notes/a.md", "one x, two x, three x\n"),
            ("notes/b.md", "aaa\n"),
        ],
    )
    .await;
    let before = head(&s).await;
    let sha_a = sha_at_head(&s, "notes/a.md").await;
    let got = writes::edit(&s, &context(), edit_req("notes/a.md", &sha_a, "x", "y")).await;
    refused(got, &WriteError::PassageRepeated { count: 3 });
    let sha_b = sha_at_head(&s, "notes/b.md").await;
    let got = writes::edit(&s, &context(), edit_req("notes/b.md", &sha_b, "aa", "b")).await;
    refused(got, &WriteError::PassageRepeated { count: 2 });
    assert_eq!(head(&s).await, before);
}

/// An empty passage is refused.
pub async fn edit_refuses_empty_passage<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "Status: draft.\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::edit(&s, &context(), edit_req("notes/a.md", &sha, "", "x")).await;
    refused(got, &WriteError::EmptyPassage);
    assert_eq!(head(&s).await, before);
}

/// An expected sha that is not the current one is refused.
pub async fn edit_refuses_stale_sha<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "Status: draft.\n")]).await;
    let old_sha = sha_at_head(&s, "notes/a.md").await;
    seed(
        &s,
        &[("notes/a.md", "Status: draft.\nChanged elsewhere.\n")],
    )
    .await;
    let before = head(&s).await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/a.md", &old_sha, "draft", "final"),
    )
    .await;
    refused(got, &WriteError::StaleSha);
    assert_eq!(head(&s).await, before);
}

/// A file with Windows line endings is refused.
pub async fn edit_refuses_crlf_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "Status: draft.\r\nOwner: x.\r\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/a.md", &sha, "draft", "final"),
    )
    .await;
    refused(got, &WriteError::CarriageReturn(CrIn::File));
    assert_eq!(head(&s).await, before);
}

/// A passage with a carriage return is refused.
pub async fn edit_refuses_crlf_passage<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "Status: draft.\r\nOwner: x.\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/a.md", &sha, "draft.\r\n", "final.\n"),
    )
    .await;
    refused(got, &WriteError::CarriageReturn(CrIn::Passage));
    assert_eq!(head(&s).await, before);
}

/// A replacement with a carriage return is refused.
pub async fn edit_refuses_crlf_replacement<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "Status: draft.\nOwner: x.\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/a.md", &sha, "draft.\n", "final.\r\n"),
    )
    .await;
    refused(got, &WriteError::CarriageReturn(CrIn::Replacement));
    assert_eq!(head(&s).await, before);
}

/// Edit of a file that does not exist is refused.
pub async fn edit_refuses_missing_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "a\n")]).await;
    let sha = BlobSha::of("a\n");
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/b.md", sha.as_str(), "a", "b"),
    )
    .await;
    refused(got, &WriteError::NotFound);
}

/// Edit checks the path rule, even for a file that exists, and refuses an
/// archive folder.
pub async fn edit_checks_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("Notes/A.md", "Status: draft.\n")]).await;
    let sha = sha_at_head(&s, "Notes/A.md").await;
    let before = head(&s).await;
    for (p, want) in bad_paths(true) {
        let got = writes::edit(&s, &context(), edit_req(p, &sha, "draft", "final")).await;
        refused_for(p, got, &want);
    }
    assert_eq!(head(&s).await, before);
}

/// Edit refuses any file inside an archive folder.
pub async fn edit_refuses_archive<S: Storage>(store: S) {
    let s = Probe::new(store);
    let paths = ["archive/source.md", "projects/alpha/archive/source.md"];
    seed(
        &s,
        &[
            (paths[0], "Status: draft.\n"),
            (paths[1], "Status: draft.\n"),
        ],
    )
    .await;
    let before = head(&s).await;
    for p in paths {
        let sha = sha_at_head(&s, p).await;
        let got = writes::edit(&s, &context(), edit_req(p, &sha, "draft", "final")).await;
        refused(got, &WriteError::Archive);
    }
    assert_eq!(head(&s).await, before);
}

/// Edit is refused when another commit lands between its read and its
/// commit, and the other change is kept.
pub async fn edit_refuses_moved_branch<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "Status: draft.\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let other = "Status: draft.\nAdded by another session.\n";
    s.interfere_once(vec![put("notes/a.md", other)]);
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/a.md", &sha, "draft", "final"),
    )
    .await;
    refused(got, &WriteError::BranchMoved);
    assert_eq!(at_head(&s, "notes/a.md").await.as_deref(), Some(other));
}

// Tests: replace a section, and the Now rule (version 0.2).

const PLAN: &str = "# Plan\n\n## Now\n\nOld state.\nMore old state.\n\n### Detail\n\nold detail\n\n## History\n\n- one\n";

fn replace_req<'a>(
    path: &'a str,
    heading: &'a str,
    text: &'a str,
    expect_sha: &'a str,
) -> ReplaceSectionRequest<'a> {
    ReplaceSectionRequest {
        path,
        heading,
        text,
        expect_sha,
        allow_shrink: false,
    }
}

/// Replace section keeps the heading line, replaces the whole body, lower
/// level headings included, and leaves the rest of the file as it was. One
/// commit, with its own first line.
pub async fn replace_section_replaces_body<S: Storage>(store: S) {
    seed(&store, &[("notes/plan.md", PLAN)]).await;
    let s = Probe::new(store);
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req(
            "notes/plan.md",
            "## Now",
            "\n\nNew state.\n\n### Detail\n\nnew detail\n\n",
            &sha,
        ),
    )
    .await;
    let want =
        "# Plan\n\n## Now\n\nNew state.\n\n### Detail\n\nnew detail\n\n## History\n\n- one\n";
    written(&s, got, "notes/plan.md", want).await;
    let messages = s.messages();
    assert_eq!(messages.len(), 1);
    assert!(
        messages[0].starts_with("kb replace-section notes/plan.md\n\n"),
        "{}",
        messages[0]
    );
}

/// The last section runs to the end of the file. An empty text leaves the
/// heading alone.
pub async fn replace_section_last_and_empty<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/plan.md", "## History", "- two", &sha),
    )
    .await;
    let want = "# Plan\n\n## Now\n\nOld state.\nMore old state.\n\n### Detail\n\nold detail\n\n## History\n\n- two\n";
    written(&s, got, "notes/plan.md", want).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let got = writes::replace_section(
        &s,
        &context(),
        ReplaceSectionRequest {
            allow_shrink: true,
            ..replace_req("notes/plan.md", "## Now", " \n", &sha)
        },
    )
    .await;
    let want = "# Plan\n\n## Now\n\n## History\n\n- two\n";
    written(&s, got, "notes/plan.md", want).await;
}

/// A missing heading is refused and the headings are listed.
pub async fn replace_section_refuses_missing_heading<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let before = head(&s).await;
    for heading in ["## Later", "Now", "# Now"] {
        let got = writes::replace_section(
            &s,
            &context(),
            replace_req("notes/plan.md", heading, "x", &sha),
        )
        .await;
        refused(
            got,
            &WriteError::HeadingMissing {
                existing: vec![
                    "# Plan".to_owned(),
                    "## Now".to_owned(),
                    "### Detail".to_owned(),
                    "## History".to_owned(),
                ],
            },
        );
    }
    assert_eq!(head(&s).await, before);
}

/// A heading that appears twice is refused with its count.
pub async fn replace_section_refuses_repeated_heading<S: Storage>(store: S) {
    let s = Probe::new(store);
    let file = "# A\n\n## Now\n\none\n\n## Now\n\ntwo\n";
    seed(&s, &[("notes/a.md", file)]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/a.md", "## Now", "three", &sha),
    )
    .await;
    refused(got, &WriteError::HeadingRepeated { count: 2 });
    assert_eq!(head(&s).await, before);
    assert_eq!(at_head(&s, "notes/a.md").await.as_deref(), Some(file));
}

/// A stale expected sha is refused.
pub async fn replace_section_refuses_stale_sha<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let old_sha = sha_at_head(&s, "notes/plan.md").await;
    let changed = format!("{PLAN}- changed elsewhere\n");
    seed(&s, &[("notes/plan.md", &changed)]).await;
    let before = head(&s).await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/plan.md", "## Now", "New.", &old_sha),
    )
    .await;
    refused(got, &WriteError::StaleSha);
    assert_eq!(head(&s).await, before);
}

/// A file with Windows line endings is refused.
pub async fn replace_section_refuses_crlf_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\r\n\r\n## Now\r\n\r\nOld.\r\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/a.md", "## Now", "New.", &sha),
    )
    .await;
    refused(got, &WriteError::CarriageReturn(CrIn::File));
    assert_eq!(head(&s).await, before);
}

/// A text with a carriage return is refused.
pub async fn replace_section_refuses_crlf_text<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let before = head(&s).await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/plan.md", "## Now", "New.\r\nMore.", &sha),
    )
    .await;
    refused(got, &WriteError::CarriageReturn(CrIn::Text));
    assert_eq!(head(&s).await, before);
}

/// Replace section of a file that does not exist is refused.
pub async fn replace_section_refuses_missing_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let sha = BlobSha::of(PLAN);
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/other.md", "## Now", "New.", sha.as_str()),
    )
    .await;
    refused(got, &WriteError::NotFound);
}

/// Replace section checks the path rule, even for a file that exists.
pub async fn replace_section_checks_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("Notes/A.md", PLAN)]).await;
    let sha = sha_at_head(&s, "Notes/A.md").await;
    let before = head(&s).await;
    for (p, want) in bad_paths(true) {
        let got =
            writes::replace_section(&s, &context(), replace_req(p, "## Now", "New.", &sha)).await;
        refused_for(p, got, &want);
    }
    assert_eq!(head(&s).await, before);
}

/// Replace section refuses any file inside an archive folder.
pub async fn replace_section_refuses_archive<S: Storage>(store: S) {
    let s = Probe::new(store);
    let paths = ["archive/plan.md", "projects/alpha/archive/plan.md"];
    seed(&s, &[(paths[0], PLAN), (paths[1], PLAN)]).await;
    let before = head(&s).await;
    for p in paths {
        let sha = sha_at_head(&s, p).await;
        let got =
            writes::replace_section(&s, &context(), replace_req(p, "## Now", "New.", &sha)).await;
        refused(got, &WriteError::Archive);
    }
    assert_eq!(head(&s).await, before);
}

/// A text that would change the outline is refused: a heading of the same
/// or a higher level, or an unclosed fence that hides the headings after
/// it. A lower level heading and a closed fence are accepted.
pub async fn replace_section_refuses_outline_change<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let before = head(&s).await;
    for text in [
        "New.\n\n## Other",
        "## Now\n\nNew.",
        "New.\n\n# Top",
        "  ## Indented",
        "New.\n\n```\ncode",
        "New.\n\n~~~~\n",
    ] {
        let got = writes::replace_section(
            &s,
            &context(),
            replace_req("notes/plan.md", "## Now", text, &sha),
        )
        .await;
        match got {
            Ok(o) => panic!("{text:?}: expected OutlineChange, the write succeeded: {o:?}"),
            Err(e) => assert_eq!(e, WriteError::OutlineChange, "{text:?}"),
        }
    }
    assert_eq!(head(&s).await, before);
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req(
            "notes/plan.md",
            "## Now",
            "New.\n\n#### Deep\n\n```\n## not a heading\n```",
            &sha,
        ),
    )
    .await;
    let want = "# Plan\n\n## Now\n\nNew.\n\n#### Deep\n\n```\n## not a heading\n```\n\n## History\n\n- one\n";
    written(&s, got, "notes/plan.md", want).await;
}

/// Replace section is refused when another commit lands between its read
/// and its commit, and the other change is kept.
pub async fn replace_section_refuses_moved_branch<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let other = format!("{PLAN}- added by another session\n");
    s.interfere_once(vec![put("notes/plan.md", &other)]);
    let got = writes::replace_section(
        &s,
        &context(),
        ReplaceSectionRequest {
            allow_shrink: true,
            ..replace_req("notes/plan.md", "## Now", "New.", &sha)
        },
    )
    .await;
    refused(got, &WriteError::BranchMoved);
    assert_eq!(
        at_head(&s, "notes/plan.md").await.as_deref(),
        Some(other.as_str())
    );
}

const SHRINK_FILE: &str = "# Plan\n\nIntro line.\n\n## Now\n\nToday.\n\n## History\n\n- first entry of the long history list\n- second entry of the long history list\n- third entry of the long history list\n- fourth entry of the long history list\n";

/// Replace section applies kb_write's shrink rule to the whole file: a
/// result under half the old length is refused unless allow_shrink is set.
/// Replacing the title section with nothing would leave only its heading.
pub async fn replace_section_refuses_shrink<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", SHRINK_FILE)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let before = head(&s).await;
    let old_bytes = SHRINK_FILE.len();
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/plan.md", "# Plan", "", &sha),
    )
    .await;
    refused(
        got,
        &WriteError::Shrink {
            old_bytes,
            new_bytes: "# Plan\n".len(),
        },
    );
    let want = "# Plan\n\nIntro line.\n\n## Now\n\nToday.\n\n## History\n\nx\n";
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/plan.md", "## History", "x", &sha),
    )
    .await;
    refused(
        got,
        &WriteError::Shrink {
            old_bytes,
            new_bytes: want.len(),
        },
    );
    assert_eq!(head(&s).await, before);
    let got = writes::replace_section(
        &s,
        &context(),
        ReplaceSectionRequest {
            allow_shrink: true,
            ..replace_req("notes/plan.md", "## History", "x", &sha)
        },
    )
    .await;
    written(&s, got, "notes/plan.md", want).await;
}

/// A shorter Now that keeps the file over half its length needs no flag.
pub async fn replace_section_allows_short_now_refresh<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", SHRINK_FILE)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/plan.md", "## Now", "Done.", &sha),
    )
    .await;
    let want = SHRINK_FILE.replace("Today.", "Done.");
    written(&s, got, "notes/plan.md", &want).await;
}

/// A text that leaves a code fence open is refused even in the last
/// section, where no heading follows that it could hide.
pub async fn replace_section_refuses_unclosed_fence_at_end<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/plan.md", PLAN)]).await;
    let sha = sha_at_head(&s, "notes/plan.md").await;
    let before = head(&s).await;
    for text in ["- two\n\n```\ncode", "- two\n\n~~~~\n", "````\n```"] {
        let got = writes::replace_section(
            &s,
            &context(),
            replace_req("notes/plan.md", "## History", text, &sha),
        )
        .await;
        match got {
            Ok(o) => panic!("{text:?}: expected OutlineChange, the write succeeded: {o:?}"),
            Err(e) => assert_eq!(e, WriteError::OutlineChange, "{text:?}"),
        }
    }
    assert_eq!(head(&s).await, before);
}

/// A text that changes how the lines before it are read is refused: in a
/// file that opens with an unclosed frontmatter line, a body line of three
/// hyphens would close it and hide every heading above.
pub async fn replace_section_refuses_hidden_headings<S: Storage>(store: S) {
    let s = Probe::new(store);
    let file = "---\n# Plan\n\n## Now\n\nOld.\n";
    seed(&s, &[("notes/a.md", file)]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/a.md", "## Now", "---", &sha),
    )
    .await;
    refused(got, &WriteError::OutlineChange);
    assert_eq!(head(&s).await, before);
}

/// Append refuses Now in any case and with a closing run of hashes.
pub async fn append_refuses_now_in_any_case<S: Storage>(store: S) {
    let s = Probe::new(store);
    let file = "# A\n\n## now\n\nOld.\n\n## NOW\n\nx\n\n## Now ##\n\ny\n";
    seed(&s, &[("notes/a.md", file)]).await;
    let before = head(&s).await;
    for heading in ["## now", "## NOW", "## Now ##", "### nOw #"] {
        let got = append(&s, &context(), append_req("notes/a.md", heading, "- more")).await;
        refused(got, &WriteError::NowIsReplaced);
    }
    assert_eq!(head(&s).await, before);
}

/// Append refuses the section named Now, at any level and with any spaces,
/// before it reads anything. A heading that only starts with Now is a
/// section like any other.
pub async fn append_refuses_now<S: Storage>(store: S) {
    let s = Probe::new(store);
    let file = "# A\n\n## Now\n\nOld.\n\n### Now\n\nx\n\n## Nowhere\n\n- one\n";
    seed(&s, &[("notes/a.md", file)]).await;
    let before = head(&s).await;
    for heading in ["## Now", "### Now", "##   Now  ", "# Now", "Now"] {
        let got = append(&s, &context(), append_req("notes/a.md", heading, "- more")).await;
        refused(got, &WriteError::NowIsReplaced);
    }
    assert_eq!(head(&s).await, before);
    let got = append(
        &s,
        &context(),
        append_req("notes/a.md", "## Nowhere", "- two"),
    )
    .await;
    let want = "# A\n\n## Now\n\nOld.\n\n### Now\n\nx\n\n## Nowhere\n\n- one\n- two\n";
    written(&s, got, "notes/a.md", want).await;
}

// Tests: write.

/// Write creates a new file without an expected sha.
pub async fn write_creates_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    let content = "---\ntitle: Beta\nupdated: 2026-12-03\n---\n# Beta\n";
    let got = writes::write(
        &s,
        &context(),
        write_req("projects/beta/overview.md", content, None),
    )
    .await;
    written(&s, got, "projects/beta/overview.md", content).await;
}

/// Write replaces an existing file given its current sha.
pub async fn write_replaces_with_sha<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n\nold text\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let got = writes::write(
        &s,
        &context(),
        write_req("notes/a.md", "# A\n\nnew text\n", Some(&sha)),
    )
    .await;
    written(&s, got, "notes/a.md", "# A\n\nnew text\n").await;
}

/// Exactly half the old length is allowed, and allow_shrink allows less.
pub async fn write_allows_half_and_allow_shrink<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "0123456789")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let got = writes::write(&s, &context(), write_req("notes/a.md", "01234", Some(&sha))).await;
    written(&s, got, "notes/a.md", "01234").await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let req = WriteRequest {
        allow_shrink: true,
        ..write_req("notes/a.md", "0", Some(&sha))
    };
    let got = writes::write(&s, &context(), req).await;
    written(&s, got, "notes/a.md", "0").await;
}

/// Replacing an existing file without its sha is refused.
pub async fn write_refuses_existing_without_sha<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("notes/a.md", "# A2\n", None)).await;
    refused(got, &WriteError::ShaRequired);
    assert_eq!(head(&s).await, before);
}

/// Replacing with a sha that is not the current one is refused.
pub async fn write_refuses_stale_sha<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let old = sha_at_head(&s, "notes/a.md").await;
    seed(&s, &[("notes/a.md", "# A\n\nchanged elsewhere\n")]).await;
    let before = head(&s).await;
    let got = writes::write(
        &s,
        &context(),
        write_req(
            "notes/a.md",
            "# A\n\nmine, longer than before\n",
            Some(&old),
        ),
    )
    .await;
    refused(got, &WriteError::StaleSha);
    assert_eq!(head(&s).await, before);
}

/// An expected sha for a file that does not exist is refused as stale.
pub async fn write_refuses_sha_for_absent_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    let sha = BlobSha::of("# B\n");
    let got = writes::write(
        &s,
        &context(),
        write_req("notes/b.md", "# B\n", Some(sha.as_str())),
    )
    .await;
    refused(got, &WriteError::StaleSha);
    assert_eq!(head(&s).await, before);
}

/// A result under half the old length is refused without allow_shrink.
pub async fn write_refuses_shrink<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "0123456789")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("notes/a.md", "0123", Some(&sha))).await;
    refused(
        got,
        &WriteError::Shrink {
            old_bytes: 10,
            new_bytes: 4,
        },
    );
    assert_eq!(head(&s).await, before);
}

/// Content with a carriage return is refused.
pub async fn write_refuses_crlf<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("notes/a.md", "# A\r\n", None)).await;
    refused(got, &WriteError::CarriageReturn(CrIn::Content));
    assert_eq!(head(&s).await, before);
}

/// Write checks the path rule and refuses an archive folder.
pub async fn write_checks_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    for (p, want) in bad_paths(true) {
        let got = writes::write(&s, &context(), write_req(p, "# New\n", None)).await;
        refused_for(p, got, &want);
    }
    assert_eq!(head(&s).await, before);
}

/// Write refuses any file inside an archive folder, new or existing.
pub async fn write_refuses_archive<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("archive/source.md", "# Source\n")]).await;
    let before = head(&s).await;
    let sha = sha_at_head(&s, "archive/source.md").await;
    let got = writes::write(
        &s,
        &context(),
        write_req("archive/source.md", "# Source, rewritten\n", Some(&sha)),
    )
    .await;
    refused(got, &WriteError::Archive);
    let got = writes::write(
        &s,
        &context(),
        write_req("projects/alpha/archive/new.md", "# New\n", None),
    )
    .await;
    refused(got, &WriteError::Archive);
    assert_eq!(head(&s).await, before);
}

/// Write is refused when another commit lands between its read and its
/// commit, and the other change is kept.
pub async fn write_refuses_moved_branch<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n\nfirst\n")]).await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let other = "# A\n\nfirst\n\nadded by another session\n";
    s.interfere_once(vec![put("notes/a.md", other)]);
    let got = writes::write(
        &s,
        &context(),
        write_req("notes/a.md", "# A\n\nmine\n", Some(&sha)),
    )
    .await;
    refused(got, &WriteError::BranchMoved);
    assert_eq!(at_head(&s, "notes/a.md").await.as_deref(), Some(other));
}

/// Write accepts a skill file, skills/<name>/SKILL.md, the one name a
/// skill folder needs in capitals, and refuses it anywhere else.
pub async fn write_accepts_skill_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let got = writes::write(
        &s,
        &context(),
        write_req("skills/sample-skill/SKILL.md", "# Skill\n", None),
    )
    .await;
    assert!(got.is_ok(), "{got:?}");
    assert_eq!(
        at_head(&s, "skills/sample-skill/SKILL.md").await.as_deref(),
        Some("# Skill\n")
    );
    let before = head(&s).await;
    let got = writes::write(
        &s,
        &context(),
        write_req("notes/SKILL.md", "# Skill\n", None),
    )
    .await;
    refused_as(got, "InvalidPath(SkillName)");
    assert_eq!(head(&s).await, before);
}

/// Write refuses skill.md in any case but exactly skills/<name>/SKILL.md,
/// because skill.md and SKILL.md are one file on Windows and macOS.
pub async fn write_refuses_skill_name_in_other_case<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    for p in [
        "skills/a/skill.md",
        "skill.md",
        "notes/skill.md",
        "skills/a/Skill.md",
        "skills/a/SKILL.MD",
    ] {
        let got = writes::write(&s, &context(), write_req(p, "# Skill\n", None)).await;
        refused_as(got, "InvalidPath(SkillName)");
        assert_eq!(head(&s).await, before, "{p}");
    }
}

/// Write refuses a file under a path that is a file. The path rule refuses
/// a folder named like a note.
pub async fn write_refuses_file_under_a_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("notes/a.md/b.md", "# B\n", None)).await;
    refused_as(got, "InvalidPath(FolderMarkdown)");
    assert_eq!(head(&s).await, before);
    assert_eq!(at_head(&s, "notes/a.md").await.as_deref(), Some("# A\n"));
}

/// Write refuses a file over a folder of the same name. The read finds no
/// file there, so the write is taken as a create and the storage refuses it.
pub async fn write_refuses_file_over_a_folder<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/x.md/y.md", "# Y\n")]).await;
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("notes/x.md", "# X\n", None)).await;
    refused_by_storage(
        got,
        StorageError::PathIsFolder,
        "the destination is a folder",
    );
    assert_eq!(head(&s).await, before);
    assert_eq!(
        at_head(&s, "notes/x.md/y.md").await.as_deref(),
        Some("# Y\n")
    );
}

/// Write refuses a file under a file that the path rule cannot catch: a
/// file with no extension, from before the template. The read finds no file
/// at the path, and the storage refuses the commit with a plain answer.
pub async fn write_refuses_file_under_a_plain_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/alpha", "plain file\n")]).await;
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("notes/alpha/b.md", "# B\n", None)).await;
    refused_by_storage(
        got,
        StorageError::ParentIsFile,
        "a parent of the destination is a file",
    );
    assert_eq!(head(&s).await, before);
    assert_eq!(
        at_head(&s, "notes/alpha").await.as_deref(),
        Some("plain file\n")
    );
}

/// Move refuses a destination under a file, with the plain answer.
pub async fn move_refuses_destination_under_a_plain_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(
        &s,
        &[("notes/a.md", "# A\n"), ("notes/alpha", "plain file\n")],
    )
    .await;
    let before = head(&s).await;
    let got = writes::move_note(&s, &context(), move_req("notes/a.md", "notes/alpha/a.md")).await;
    refused_by_storage(
        got,
        StorageError::ParentIsFile,
        "a parent of the destination is a file",
    );
    assert_eq!(head(&s).await, before);
    assert_eq!(at_head(&s, "notes/a.md").await.as_deref(), Some("# A\n"));
}

// Tests: move.

/// Move renames in one commit, into an archive folder too.
pub async fn move_renames_in_one_commit<S: Storage>(store: S) {
    seed(
        &store,
        &[("projects/alpha/notes.md", "# Notes\n\nretired\n")],
    )
    .await;
    let s = Probe::new(store);
    let got = writes::move_note(
        &s,
        &context(),
        move_req("projects/alpha/notes.md", "archive/alpha-notes.md"),
    )
    .await;
    written(&s, got, "archive/alpha-notes.md", "# Notes\n\nretired\n").await;
    assert_eq!(at_head(&s, "projects/alpha/notes.md").await, None);
    assert_eq!(s.messages().len(), 1);
}

/// Move may take a file out of an archive folder.
pub async fn move_out_of_archive<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("archive/old.md", "# Old\n")]).await;
    let got = writes::move_note(&s, &context(), move_req("archive/old.md", "notes/old.md")).await;
    written(&s, got, "notes/old.md", "# Old\n").await;
    assert_eq!(at_head(&s, "archive/old.md").await, None);
}

/// Move to a path that exists is refused.
pub async fn move_refuses_existing_destination<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n"), ("notes/b.md", "# B\n")]).await;
    let before = head(&s).await;
    let got = writes::move_note(&s, &context(), move_req("notes/a.md", "notes/b.md")).await;
    refused(got, &WriteError::DestinationExists);
    let got = writes::move_note(&s, &context(), move_req("notes/a.md", "notes/a.md")).await;
    refused(got, &WriteError::DestinationExists);
    assert_eq!(head(&s).await, before);
    assert_eq!(at_head(&s, "notes/b.md").await.as_deref(), Some("# B\n"));
}

/// Move of a source that does not exist is refused.
pub async fn move_refuses_absent_source<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    let got = writes::move_note(&s, &context(), move_req("notes/gone.md", "notes/c.md")).await;
    refused(got, &WriteError::SourceEmpty);
    assert_eq!(head(&s).await, before);
}

/// Move of a source that reads back empty or blank is refused.
pub async fn move_refuses_empty_source<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/empty.md", ""), ("notes/blank.md", " \n\n")]).await;
    let before = head(&s).await;
    for p in ["notes/empty.md", "notes/blank.md"] {
        let got = writes::move_note(&s, &context(), move_req(p, "notes/c.md")).await;
        refused(got, &WriteError::SourceEmpty);
    }
    assert_eq!(head(&s).await, before);
}

/// Move checks the path rule on the source, even for a file that exists.
pub async fn move_checks_source_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("Notes/A.md", "# A\n")]).await;
    let before = head(&s).await;
    for (p, want) in bad_paths(false) {
        let got = writes::move_note(&s, &context(), move_req(p, "notes/a.md")).await;
        refused_for(p, got, &want);
    }
    assert_eq!(head(&s).await, before);
}

/// Move checks the path rule on the destination.
pub async fn move_checks_destination_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    for (p, want) in bad_paths(false) {
        let got = writes::move_note(&s, &context(), move_req("notes/a.md", p)).await;
        refused_for(p, got, &want);
    }
    assert_eq!(head(&s).await, before);
}

/// Move is refused when another commit lands between its read and its
/// commit, and the other change is kept.
pub async fn move_refuses_moved_branch<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let other = "# A\n\nadded by another session\n";
    s.interfere_once(vec![put("notes/a.md", other)]);
    let got = writes::move_note(&s, &context(), move_req("notes/a.md", "archive/a.md")).await;
    refused(got, &WriteError::BranchMoved);
    assert_eq!(at_head(&s, "notes/a.md").await.as_deref(), Some(other));
    assert_eq!(at_head(&s, "archive/a.md").await, None);
}

/// Move to a path that is a folder is refused. The read finds no file
/// there, so the storage refuses the commit.
pub async fn move_refuses_destination_over_a_folder<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n"), ("notes/x.md/y.md", "# Y\n")]).await;
    let before = head(&s).await;
    let got = writes::move_note(&s, &context(), move_req("notes/a.md", "notes/x.md")).await;
    refused_by_storage(
        got,
        StorageError::PathIsFolder,
        "the destination is a folder",
    );
    assert_eq!(head(&s).await, before);
    assert_eq!(at_head(&s, "notes/a.md").await.as_deref(), Some("# A\n"));
}

// Tests: commit.

const OPS_FILES: [(&str, &str); 4] = [
    ("ops/log.md", "# Log\n\n## Items\n\n- one\n"),
    ("ops/plan.md", "# Plan\n\n## Now\n\nDraft.\n"),
    ("ops/status.md", "Status: draft.\n"),
    ("ops/old.md", "# Old\n"),
];

/// Runs each of the five writes once, with `ctx`, on the files of
/// `OPS_FILES`. Each would succeed with the suite's context.
async fn every_write<S: Storage>(
    s: &S,
    ctx: &CommitContext,
) -> Vec<(&'static str, Result<WriteOutcome, WriteError>)> {
    let mut out = Vec::new();
    let r = append(s, ctx, append_req("ops/log.md", "## Items", "- two")).await;
    out.push(("append", r));
    let sha = sha_at_head(s, "ops/status.md").await;
    let r = writes::edit(s, ctx, edit_req("ops/status.md", &sha, "draft", "final")).await;
    out.push(("edit", r));
    let sha = sha_at_head(s, "ops/plan.md").await;
    let r =
        writes::replace_section(s, ctx, replace_req("ops/plan.md", "## Now", "Final.", &sha)).await;
    out.push(("replace section", r));
    let r = writes::write(s, ctx, write_req("ops/new.md", "# New\n", None)).await;
    out.push(("write", r));
    let r = writes::move_note(s, ctx, move_req("ops/old.md", "archive/old.md")).await;
    out.push(("move", r));
    out
}

async fn every_write_refuses<S: Storage>(store: S, contexts: &[(CommitContext, WriteError)]) {
    let as_text: Vec<(CommitContext, String)> = contexts
        .iter()
        .map(|(ctx, want)| (ctx.clone(), format!("{want:?}")))
        .collect();
    every_write_refuses_as(store, &as_text).await;
}

/// Like `every_write_refuses`, with each refusal given as its debug text.
async fn every_write_refuses_as<S: Storage>(store: S, contexts: &[(CommitContext, String)]) {
    seed(&store, &OPS_FILES).await;
    let s = Probe::new(store);
    let before = head(&s).await;
    for (ctx, want) in contexts {
        for (op, got) in every_write(&s, ctx).await {
            match got {
                Ok(o) => panic!("{op}: expected {want}, the write succeeded: {o:?}"),
                Err(e) => assert_eq!(&format!("{e:?}"), want, "{op}"),
            }
        }
    }
    assert_eq!(head(&s).await, before);
    assert!(s.messages().is_empty());
}

/// Every commit message holds the client, the session and the reason, in
/// the documented format.
pub async fn commit_message_holds_client_session_reason<S: Storage>(store: S) {
    seed(&store, &OPS_FILES).await;
    let s = Probe::new(store);
    let ctx = CommitContext {
        client: " sample-client 1.0 ".to_owned(),
        session: "session-7f3a".to_owned(),
        reason: "Record the decision from the review.".to_owned(),
    };
    for (op, got) in every_write(&s, &ctx).await {
        assert!(got.is_ok(), "{op}: {got:?}");
    }
    let tail = "\n\nReason: Record the decision from the review.\nClient: sample-client 1.0\nSession: session-7f3a\n";
    let want: Vec<String> = [
        "kb append ops/log.md",
        "kb edit ops/status.md",
        "kb replace-section ops/plan.md",
        "kb write ops/new.md",
        "kb move ops/old.md to archive/old.md",
    ]
    .iter()
    .map(|first| format!("{first}{tail}"))
    .collect();
    assert_eq!(s.messages(), want);
}

/// A value of exactly 200 bytes after trimming is accepted. Multi byte
/// characters count by their bytes.
pub async fn commit_message_accepts_200_bytes<S: Storage>(store: S) {
    seed(&store, &OPS_FILES).await;
    let s = Probe::new(store);
    let client = "c".repeat(200);
    let session = "\u{e9}".repeat(100);
    let reason = "r".repeat(200);
    let ctx = with(&client, &session, &format!("  {reason}  "));
    for (op, got) in every_write(&s, &ctx).await {
        assert!(got.is_ok(), "{op}: {got:?}");
    }
    let tail = format!("\n\nReason: {reason}\nClient: {client}\nSession: {session}\n");
    let messages = s.messages();
    assert_eq!(messages.len(), 5);
    for m in messages {
        assert!(m.ends_with(&tail), "{m}");
    }
}

fn with(client: &str, session: &str, reason: &str) -> CommitContext {
    CommitContext {
        client: client.to_owned(),
        session: session.to_owned(),
        reason: reason.to_owned(),
    }
}

/// Every write refuses an empty reason.
pub async fn every_write_refuses_empty_reason<S: Storage>(store: S) {
    let want = WriteError::MissingContext(ContextField::Reason);
    every_write_refuses(
        store,
        &[
            (with(CLIENT, SESSION, ""), want.clone()),
            (with(CLIENT, SESSION, " \t "), want),
        ],
    )
    .await;
}

/// Every write refuses an empty client.
pub async fn every_write_refuses_empty_client<S: Storage>(store: S) {
    let want = WriteError::MissingContext(ContextField::Client);
    every_write_refuses(
        store,
        &[
            (with("", SESSION, REASON), want.clone()),
            (with("   ", SESSION, REASON), want),
        ],
    )
    .await;
}

/// Every write refuses an empty session.
pub async fn every_write_refuses_empty_session<S: Storage>(store: S) {
    let want = WriteError::MissingContext(ContextField::Session);
    every_write_refuses(
        store,
        &[
            (with(CLIENT, "", REASON), want.clone()),
            (with(CLIENT, "  ", REASON), want),
        ],
    )
    .await;
}

/// Every write refuses a line break or other control character in the
/// context, so no value can forge a line of the commit message.
pub async fn every_write_refuses_control_characters<S: Storage>(store: S) {
    every_write_refuses(
        store,
        &[
            (
                with(CLIENT, SESSION, "fix\nClient: forged"),
                WriteError::ContextControlChar(ContextField::Reason),
            ),
            (
                with("client\rname", SESSION, REASON),
                WriteError::ContextControlChar(ContextField::Client),
            ),
            (
                with(CLIENT, "session\tid", REASON),
                WriteError::ContextControlChar(ContextField::Session),
            ),
        ],
    )
    .await;
}

/// Every write refuses a line or paragraph separator (U+2028, U+2029),
/// which many viewers show as a line break.
pub async fn every_write_refuses_line_separators<S: Storage>(store: S) {
    every_write_refuses(
        store,
        &[
            (
                with(CLIENT, SESSION, "fix\u{2028}Client: forged"),
                WriteError::ContextControlChar(ContextField::Reason),
            ),
            (
                with("client\u{2029}name", SESSION, REASON),
                WriteError::ContextControlChar(ContextField::Client),
            ),
            (
                with(CLIENT, "session\u{2028}id", REASON),
                WriteError::ContextControlChar(ContextField::Session),
            ),
        ],
    )
    .await;
}

/// Every write refuses a format character (Unicode category Cf): bidi
/// overrides and isolates, zero width characters, the byte order mark and
/// tag characters, which can hide or reorder text in a log.
pub async fn every_write_refuses_format_characters<S: Storage>(store: S) {
    every_write_refuses(
        store,
        &[
            (
                with(CLIENT, SESSION, "fix \u{202e}desrever"),
                WriteError::ContextControlChar(ContextField::Reason),
            ),
            (
                with(CLIENT, SESSION, "a\u{2066}b\u{2069}c"),
                WriteError::ContextControlChar(ContextField::Reason),
            ),
            (
                with(CLIENT, SESSION, "tag\u{e0041}x"),
                WriteError::ContextControlChar(ContextField::Reason),
            ),
            (
                with("client\u{200b}name", SESSION, REASON),
                WriteError::ContextControlChar(ContextField::Client),
            ),
            (
                with(CLIENT, "session\u{feff}id", REASON),
                WriteError::ContextControlChar(ContextField::Session),
            ),
            (
                with(CLIENT, "soft\u{ad}hyphen", REASON),
                WriteError::ContextControlChar(ContextField::Session),
            ),
        ],
    )
    .await;
}

/// Every write refuses a value over 200 bytes after trimming. Multi byte
/// characters count by their bytes.
pub async fn every_write_refuses_long_context<S: Storage>(store: S) {
    let long = "x".repeat(201);
    let wide = "\u{e9}".repeat(101);
    every_write_refuses_as(
        store,
        &[
            (
                with(&long, SESSION, REASON),
                "ContextTooLong(Client)".to_owned(),
            ),
            (
                with(CLIENT, &wide, REASON),
                "ContextTooLong(Session)".to_owned(),
            ),
            (
                with(CLIENT, SESSION, &format!(" {long} ")),
                "ContextTooLong(Reason)".to_owned(),
            ),
        ],
    )
    .await;
}

/// The link guard of the storage contract. A suite test cannot create a
/// link through the [`Storage`] trait, so each adapter builds a store that
/// holds one and runs this check with [`link_guard_suite!`].
pub mod links {
    use crate::storage::{CommitId, Storage, StorageError};

    /// A read of a link or a submodule is `NotAFile`: not `None`, not the
    /// target's content and not an adapter error. A file in the same
    /// folder reads as usual, and `NotAFile` carries the fixed reason.
    pub async fn storage_read_of_a_link_is_not_a_file<S: Storage>(
        store: S,
        at: CommitId,
        links: &[&str],
        file: &str,
    ) {
        assert!(!links.is_empty());
        for path in links {
            assert_eq!(
                store.read(&at, path).await,
                Err(StorageError::NotAFile),
                "{path}"
            );
        }
        let ok = store.read(&at, file).await;
        assert!(matches!(ok, Ok(Some(_))), "{ok:?}");
        let text = StorageError::NotAFile.to_string();
        assert_eq!(text, "not a regular file");
    }
}

/// Runs the link guard on an adapter. The closure returns the store, a
/// commit that holds the links, the link and submodule paths, and one
/// regular file.
#[macro_export]
macro_rules! link_guard_suite {
    ($make:expr) => {
        #[test]
        fn storage_read_of_a_link_is_not_a_file() {
            let make = $make;
            let (store, at, links, file): (_, $crate::CommitId, Vec<&str>, &str) = make();
            $crate::guard_suite::block_on(
                $crate::guard_suite::links::storage_read_of_a_link_is_not_a_file(
                    store, at, &links, file,
                ),
            );
        }
    };
}

// Tests: run logs (version 0.2 slice E).

const RUN_LOG: &str = "logs/runs/2026-12.md";

/// Append into a missing log month file creates it with the fixed title
/// and heading, in one commit; a second append adds to the same section.
pub async fn log_append_creates_the_month_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    assert_eq!(at_head(&s, RUN_LOG).await, None);
    let got = append(
        &s,
        &context(),
        append_req(RUN_LOG, writes::LOG_HEADING, "- run one"),
    )
    .await;
    let first = "# runs log\n\n## Entries\n\n- run one\n";
    written(&s, got, RUN_LOG, first).await;
    assert_eq!(s.messages().len(), 1);
    assert!(s.messages()[0].contains(RUN_LOG), "{:?}", s.messages());
    let got = append(
        &s,
        &context(),
        append_req(RUN_LOG, writes::LOG_HEADING, "- run two"),
    )
    .await;
    written(&s, got, RUN_LOG, &format!("{first}- run two\n")).await;
}

/// A new log file holds only the fixed heading: another heading is refused
/// and the headings it has are listed. Nothing is written.
pub async fn log_append_to_a_new_file_needs_the_fixed_heading<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    let got = append(&s, &context(), append_req(RUN_LOG, "## Runs", "- x")).await;
    refused(
        got,
        &WriteError::HeadingMissing {
            existing: vec![writes::LOG_HEADING.to_owned()],
        },
    );
    assert_eq!(head(&s).await, before);
}

/// Append refuses a path in logs/ that is not logs/<name>/YYYY-MM.md, and
/// never creates it.
pub async fn log_append_refuses_a_bad_log_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("logs/runs/notes.md", LOG)]).await;
    let before = head(&s).await;
    for p in [
        "logs/runs/notes.md",
        "logs/2026-12.md",
        "logs/runs/2026-13.md",
        "logs/runs/2026-00.md",
        "logs/run-log/2026-12.md",
        "logs/runs2/2026-12.md",
        "logs/a/b/2026-12.md",
        "logs/runs/2026-12-01.md",
        "logs/README.md",
    ] {
        let got = append(&s, &context(), append_req(p, writes::LOG_HEADING, "- x")).await;
        refused_for(p, got, &WriteError::LogPath);
    }
    assert_eq!(head(&s).await, before);
}

/// Append refuses log text that holds an ATX heading line, so a second
/// "## Entries" can never lock the log. Text with a hash that is not a
/// heading is accepted.
pub async fn log_append_refuses_a_heading_in_text<S: Storage>(store: S) {
    let s = Probe::new(store);
    let first = "# runs log\n\n## Entries\n\n- one\n";
    seed(&s, &[(RUN_LOG, first)]).await;
    let before = head(&s).await;
    for text in [
        "- x\n## Entries",
        "## Other",
        "- x\n   ### Deep",
        "#\tTab",
        "#",
        "- x\n###### Six",
    ] {
        let got = append(
            &s,
            &context(),
            append_req(RUN_LOG, writes::LOG_HEADING, text),
        )
        .await;
        let kind = got.as_ref().err().map(|e| format!("{e:?}"));
        assert_eq!(kind.as_deref(), Some("LogHeadingInText"), "{text:?}");
    }
    assert_eq!(head(&s).await, before);
    let got = append(
        &s,
        &context(),
        append_req(
            RUN_LOG,
            writes::LOG_HEADING,
            "- issue #42\n#tag\n####### seven",
        ),
    )
    .await;
    written(
        &s,
        got,
        RUN_LOG,
        &format!("{first}- issue #42\n#tag\n####### seven\n"),
    )
    .await;
}

/// Append into a log names only "## Entries"; any other heading of the
/// file is refused, and only "## Entries" is listed. Nothing is written.
pub async fn log_append_targets_only_the_entries_heading<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(
        &s,
        &[(RUN_LOG, "# runs log\n\n## Entries\n\n- one\n\n## Extra\n")],
    )
    .await;
    let before = head(&s).await;
    for h in ["# runs log", "## Extra"] {
        let got = append(&s, &context(), append_req(RUN_LOG, h, "- x")).await;
        refused_for(
            h,
            got,
            &WriteError::HeadingMissing {
                existing: vec![writes::LOG_HEADING.to_owned()],
            },
        );
    }
    assert_eq!(head(&s).await, before);
}

/// Edit refuses a log file, even with the right sha.
pub async fn log_edit_is_refused<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[(RUN_LOG, "# runs log\n\n## Entries\n\n- one\n")]).await;
    let sha = sha_at_head(&s, RUN_LOG).await;
    let before = head(&s).await;
    let got = writes::edit(&s, &context(), edit_req(RUN_LOG, &sha, "- one", "- two")).await;
    refused(got, &WriteError::LogAppendOnly);
    assert_eq!(head(&s).await, before);
}

/// Replace section refuses a log file, even with the right sha.
pub async fn log_replace_section_is_refused<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[(RUN_LOG, "# runs log\n\n## Entries\n\n- one\n")]).await;
    let sha = sha_at_head(&s, RUN_LOG).await;
    let before = head(&s).await;
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req(RUN_LOG, "## Entries", "- two", &sha),
    )
    .await;
    refused(got, &WriteError::LogAppendOnly);
    assert_eq!(head(&s).await, before);
}

/// Write refuses a log file, new or existing, and any other path in logs/.
pub async fn log_write_is_refused<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[(RUN_LOG, "# runs log\n\n## Entries\n\n- one\n")]).await;
    let sha = sha_at_head(&s, RUN_LOG).await;
    let before = head(&s).await;
    let got = writes::write(
        &s,
        &context(),
        write_req(RUN_LOG, "# runs log\n\n## Entries\n\n- two\n", Some(&sha)),
    )
    .await;
    refused(got, &WriteError::LogAppendOnly);
    for p in ["logs/runs/2027-01.md", "logs/notes.md"] {
        let got = writes::write(&s, &context(), write_req(p, "# New\n", None)).await;
        refused_for(p, got, &WriteError::LogAppendOnly);
    }
    assert_eq!(head(&s).await, before);
}

/// Move refuses a log file as its source, into archive/ too.
pub async fn log_move_out_is_refused<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[(RUN_LOG, "# runs log\n\n## Entries\n\n- one\n")]).await;
    let before = head(&s).await;
    for to in ["archive/runs-2026-12.md", "notes/runs.md"] {
        let got = writes::move_note(&s, &context(), move_req(RUN_LOG, to)).await;
        refused_for(to, got, &WriteError::LogAppendOnly);
    }
    assert_eq!(head(&s).await, before);
}

/// Move refuses a destination in logs/.
pub async fn log_move_in_is_refused<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n\n## Entries\n\n- one\n")]).await;
    let before = head(&s).await;
    let got = writes::move_note(&s, &context(), move_req("notes/a.md", RUN_LOG)).await;
    refused(got, &WriteError::LogAppendOnly);
    assert_eq!(head(&s).await, before);
}

// Version 0.2 slice B: size limits. Sizes are bytes of plaintext.

/// A note of exactly `bytes` bytes: a title line, then `x` lines.
fn note_of(bytes: usize) -> String {
    let mut s = String::from("# Big\n\n## Body\n\n");
    while s.len() + 61 <= bytes {
        s.push_str(&"x".repeat(60));
        s.push('\n');
    }
    let rest = bytes - s.len();
    if rest > 0 {
        s.push_str(&"y".repeat(rest - 1));
        s.push('\n');
    }
    assert_eq!(s.len(), bytes);
    s
}

const NOTE_MAX: usize = crate::limits::DEFAULT.note_max_bytes;

/// kb_write refuses a new note above the hard limit and says to split it.
pub async fn size_write_refuses_new_note_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    let big = note_of(NOTE_MAX + 1);
    let got = writes::write(&s, &context(), write_req("notes/big.md", &big, None)).await;
    if let Err(e) = &got {
        assert!(e.to_string().contains("split the note"), "{e}");
    }
    refused(
        got,
        &WriteError::TooLarge {
            new_bytes: NOTE_MAX + 1,
            limit: NOTE_MAX,
        },
    );
    assert_eq!(head(&s).await, before);
}

/// The limit itself is allowed.
pub async fn size_write_allows_note_at_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let at = note_of(NOTE_MAX);
    writes::write(&s, &context(), write_req("notes/at.md", &at, None))
        .await
        .expect("a note at the limit is written");
    assert_eq!(
        at_head(&s, "notes/at.md").await.as_deref(),
        Some(at.as_str())
    );
}

/// A file already above the limit may be made smaller, even when the result
/// is still above the limit.
pub async fn size_write_allows_smaller_result_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/big.md", &note_of(NOTE_MAX + 4000))]).await;
    let sha = sha_at_head(&s, "notes/big.md").await;
    let smaller = note_of(NOTE_MAX + 2000);
    writes::write(
        &s,
        &context(),
        write_req("notes/big.md", &smaller, Some(&sha)),
    )
    .await
    .expect("a smaller result is written");
    let sha = sha_at_head(&s, "notes/big.md").await;
    let edit = edit_req("notes/big.md", &sha, "# Big", "#");
    writes::edit(&s, &context(), edit)
        .await
        .expect("an edit that removes text is written");
}

/// A file above the limit may not grow, nor be rewritten at the same size.
pub async fn size_write_refuses_growth_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let old = note_of(NOTE_MAX + 100);
    seed(&s, &[("notes/big.md", &old)]).await;
    let sha = sha_at_head(&s, "notes/big.md").await;
    let before = head(&s).await;
    for n in [NOTE_MAX + 101, NOTE_MAX + 100] {
        let new = note_of(n).replace("# Big", "# Bag");
        let got = writes::write(&s, &context(), write_req("notes/big.md", &new, Some(&sha))).await;
        refused(
            got,
            &WriteError::TooLarge {
                new_bytes: n,
                limit: NOTE_MAX,
            },
        );
    }
    assert_eq!(head(&s).await, before);
}

/// kb_append refuses a result above the limit.
pub async fn size_append_refuses_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let old = note_of(NOTE_MAX - 10);
    seed(&s, &[("notes/big.md", &old)]).await;
    let before = head(&s).await;
    let got = writes::append(
        &s,
        &context(),
        append_req("notes/big.md", "## Body", "twenty bytes of text"),
    )
    .await;
    match got {
        Err(WriteError::TooLarge { new_bytes, limit }) => {
            assert_eq!(limit, NOTE_MAX);
            assert!(new_bytes > NOTE_MAX);
        }
        other => panic!("expected TooLarge, got {other:?}"),
    }
    assert_eq!(head(&s).await, before);
    writes::append(&s, &context(), append_req("notes/big.md", "## Body", "ok"))
        .await
        .expect("a short append under the limit is written");
}

/// The log hard limit by default: 128 KiB.
const LOG_MAX: usize = 128 * 1024;

/// A log of `bytes` or a little less, in its fixed layout.
fn log_of(bytes: usize) -> String {
    let mut old = String::from("# runs log\n\n## Entries\n\n");
    while old.len() + 21 <= bytes {
        old.push_str("- invented run line\n");
    }
    old
}

/// An append to a log holds to the log hard limit, not the note limit.
pub async fn size_log_append_refuses_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[(RUN_LOG, &log_of(LOG_MAX))]).await;
    let before = head(&s).await;
    let got = writes::append(
        &s,
        &context(),
        append_req(RUN_LOG, writes::LOG_HEADING, "- twenty bytes of text here"),
    )
    .await;
    match got {
        Err(WriteError::TooLarge { new_bytes, limit }) => {
            assert_eq!(limit, LOG_MAX);
            assert!(new_bytes > LOG_MAX);
        }
        other => panic!("expected TooLarge, got {other:?}"),
    }
    assert_eq!(head(&s).await, before);
}

/// A log above the note hard limit and below the log hard limit takes an
/// append.
pub async fn size_log_append_allows_above_note_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[(RUN_LOG, &log_of(NOTE_MAX + 100))]).await;
    let got = writes::append(
        &s,
        &context(),
        append_req(RUN_LOG, writes::LOG_HEADING, "- one more run"),
    )
    .await;
    assert!(got.is_ok(), "expected the append, got {got:?}");
}

/// The log limits come from the settings file. A note in the same base
/// keeps the note limits.
pub async fn size_log_limits_file_sets_the_log_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let limits = "version = 1\nnote_warn_bytes = 16384\nnote_max_bytes = 32768\n\
                  root_router_max_bytes = 8192\narea_router_max_bytes = 16384\n\
                  log_warn_bytes = 500\nlog_max_bytes = 1000\n";
    seed(
        &s,
        &[
            (crate::limits::LIMITS_PATH, limits),
            (RUN_LOG, &log_of(990)),
            ("notes/big.md", &note_of(2000)),
        ],
    )
    .await;
    let before = head(&s).await;
    let got = writes::append(
        &s,
        &context(),
        append_req(RUN_LOG, writes::LOG_HEADING, "- twenty bytes of text here"),
    )
    .await;
    match got {
        Err(WriteError::TooLarge { limit, .. }) => assert_eq!(limit, 1000),
        other => panic!("expected TooLarge, got {other:?}"),
    }
    assert_eq!(head(&s).await, before);
    let got = writes::append(&s, &context(), append_req("notes/big.md", "## Body", "ok")).await;
    assert!(got.is_ok(), "a note keeps the note limit, got {got:?}");
}

/// kb_edit refuses a result above the limit.
pub async fn size_edit_refuses_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/big.md", &note_of(NOTE_MAX - 3))]).await;
    let sha = sha_at_head(&s, "notes/big.md").await;
    let before = head(&s).await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/big.md", &sha, "# Big", "# Biggest"),
    )
    .await;
    refused(
        got,
        &WriteError::TooLarge {
            new_bytes: NOTE_MAX + 1,
            limit: NOTE_MAX,
        },
    );
    assert_eq!(head(&s).await, before);
}

/// kb_replace_section refuses a result above the limit.
pub async fn size_replace_section_refuses_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let old = "# Big\n\n## Now\n\nToday.\n\n## Body\n\nText.\n";
    seed(&s, &[("notes/big.md", old)]).await;
    let sha = sha_at_head(&s, "notes/big.md").await;
    let before = head(&s).await;
    let text = "z".repeat(NOTE_MAX);
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/big.md", "## Now", &text, &sha),
    )
    .await;
    match got {
        Err(WriteError::TooLarge { limit, .. }) => assert_eq!(limit, NOTE_MAX),
        other => panic!("expected TooLarge, got {other:?}"),
    }
    assert_eq!(head(&s).await, before);
}

/// The settings file in .kb/ sets the limits.
pub async fn size_limits_file_sets_the_limits<S: Storage>(store: S) {
    let s = Probe::new(store);
    let text = crate::limits::default_text()
        .replace("note_warn_bytes = 16384", "note_warn_bytes = 100")
        .replace("note_max_bytes = 32768", "note_max_bytes = 200");
    seed(&s, &[(crate::limits::LIMITS_PATH, &text)]).await;
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("notes/a.md", &note_of(201), None)).await;
    refused(
        got,
        &WriteError::TooLarge {
            new_bytes: 201,
            limit: 200,
        },
    );
    assert_eq!(head(&s).await, before);
    writes::write(&s, &context(), write_req("notes/a.md", &note_of(200), None))
        .await
        .expect("a note at the lower limit is written");
}

/// The routers hold to their own limits.
pub async fn size_routers_hold_to_their_limits<S: Storage>(store: S) {
    let s = Probe::new(store);
    let root = crate::limits::DEFAULT.root_router_max_bytes;
    let area = crate::limits::DEFAULT.area_router_max_bytes;
    let before = head(&s).await;
    for (p, limit) in [
        ("README.md", root),
        ("projects/README.md", area),
        ("users/sample-user/README.md", area),
    ] {
        let got = writes::write(&s, &context(), write_req(p, &note_of(limit + 1), None)).await;
        match got {
            Err(WriteError::TooLarge {
                new_bytes,
                limit: l,
            }) => {
                assert_eq!((new_bytes, l), (limit + 1, limit), "{p}");
            }
            other => panic!("{p}: expected TooLarge, got {other:?}"),
        }
    }
    assert_eq!(head(&s).await, before);
}

/// A malformed settings file refuses every write that changes a size, even
/// a small one.
pub async fn size_malformed_limits_refuse_every_write<S: Storage>(store: S) {
    let s = Probe::new(store);
    let file = "# A\n\n## Now\n\nToday.\n\n## Body\n\nText.\n";
    seed(
        &s,
        &[
            (
                crate::limits::LIMITS_PATH,
                "version = 1\nnote_max_bytes = lots\n",
            ),
            ("notes/a.md", file),
        ],
    )
    .await;
    let sha = sha_at_head(&s, "notes/a.md").await;
    let before = head(&s).await;
    let want = "LimitsInvalid(Syntax { line: 2 })";
    let got = writes::write(&s, &context(), write_req("notes/b.md", "# B\n", None)).await;
    refused_as(got, want);
    let got = writes::append(&s, &context(), append_req("notes/a.md", "## Body", "More.")).await;
    refused_as(got, want);
    let got = writes::edit(
        &s,
        &context(),
        edit_req("notes/a.md", &sha, "Text.", "Words."),
    )
    .await;
    refused_as(got, want);
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req("notes/a.md", "## Now", "Later.", &sha),
    )
    .await;
    refused_as(got, want);
    assert_eq!(head(&s).await, before);
}

/// kb_move holds the destination to its limit: a note under the note limit
/// may not become a router above the router limit.
pub async fn size_move_refuses_router_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let area = crate::limits::DEFAULT.area_router_max_bytes;
    let root = crate::limits::DEFAULT.root_router_max_bytes;
    let size = area + 1000;
    assert!(size <= NOTE_MAX);
    seed(&s, &[("notes/big.md", &note_of(size))]).await;
    let before = head(&s).await;
    for (to, limit) in [
        ("README.md", root),
        ("projects/README.md", area),
        ("users/sample-user/README.md", area),
    ] {
        let got = writes::move_note(&s, &context(), move_req("notes/big.md", to)).await;
        refused(
            got,
            &WriteError::TooLarge {
                new_bytes: size,
                limit,
            },
        );
    }
    assert_eq!(head(&s).await, before);
}

/// A note already above the note limit moves to another note path and
/// into archive/: a move never changes the size, so only a router
/// destination is held to a limit.
pub async fn size_move_allows_note_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let big = note_of(NOTE_MAX + 1);
    seed(&s, &[("notes/big.md", &big)]).await;
    writes::move_note(&s, &context(), move_req("notes/big.md", "notes/other.md"))
        .await
        .expect("a note above the limit moves to a note path");
    writes::move_note(
        &s,
        &context(),
        move_req("notes/other.md", "archive/notes/big.md"),
    )
    .await
    .expect("a note above the limit moves into archive/");
    assert_eq!(
        at_head(&s, "archive/notes/big.md").await.as_deref(),
        Some(big.as_str())
    );
}

/// A move never changes the size: a note at the note limit moves.
pub async fn size_move_allows_note_at_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let at = note_of(NOTE_MAX);
    seed(&s, &[("notes/at.md", &at)]).await;
    writes::move_note(&s, &context(), move_req("notes/at.md", "notes/moved.md"))
        .await
        .expect("a note at the limit moves");
    assert_eq!(
        at_head(&s, "notes/moved.md").await.as_deref(),
        Some(at.as_str())
    );
}

// Tests: kb_history (version 0.3 slice C).

const HIST_CLIENT: &str = "history-client";
const HIST_SESSION: &str = "history-session-0001";

fn hist_ctx(reason: &str) -> CommitContext {
    CommitContext {
        client: HIST_CLIENT.to_owned(),
        session: HIST_SESSION.to_owned(),
        reason: reason.to_owned(),
    }
}

fn hist_caller() -> Caller {
    Caller::new(
        "sample-user",
        Scope::Read,
        "history-reader",
        "history-reader-0001",
    )
    .expect("caller")
}

/// A commit through the core, so its message has the recorded form.
async fn hist_write<S: Storage>(s: &S, path: &str, reason: &str) -> CommitId {
    let text = format!("# Note\n\ntext written for {reason}\n");
    writes::write(s, &hist_ctx(reason), write_req(path, &text, None))
        .await
        .expect("write")
        .commit
}

/// A commit as another writer makes it, with a message of the recorded
/// form: `subject` is the first line.
async fn hist_raw<S: Storage>(s: &S, path: &str, subject: &str, reason: &str) -> CommitId {
    let message =
        format!("{subject}\n\nReason: {reason}\nClient: raw-client\nSession: raw-session\n");
    hist_commit(s, path, &message).await
}

/// A commit with any message, touching `path`.
async fn hist_commit<S: Storage>(s: &S, path: &str, message: &str) -> CommitId {
    let head = head(s).await;
    let content = format!("# Raw\n\n{message}\n");
    s.commit(&head, &[put(path, &content)], message)
        .await
        .expect("commit")
}

async fn hist_with<S: Storage>(
    s: &S,
    path: &str,
    since: &str,
    until: Option<&str>,
    limits: &Limits,
) -> Result<History, HistoryError> {
    let at = head(s).await;
    let req = HistoryRequest { path, since, until };
    history::history(s, &hist_caller(), &at, &req, limits).await
}

async fn hist_list<S: Storage>(s: &S, path: &str, since: &str, until: Option<&str>) -> History {
    match hist_with(s, path, since, until, &Limits::DEFAULT).await {
        Ok(h) => h,
        Err(e) => panic!("expected a history of {path:?}, got {e:?}"),
    }
}

fn hist_ids(h: &History) -> Vec<CommitId> {
    h.commits.iter().map(|i| i.sha.clone()).collect()
}

/// The reason is the one given, or the withheld text an encrypting store
/// puts in its place.
fn hist_reason_is(item: &history::Item, want: &str) -> bool {
    item.reason.as_deref() == Some(want)
        || item.reason.as_deref() == Some(crate::encrypted::WITHHELD_REASON)
}

fn hist_shift(date: &str, secs: i64) -> String {
    let t = dates::unix_from_iso(date).expect("a date in the answer");
    dates::iso_from_unix(t + secs)
}

fn hist_refused(got: Result<History, HistoryError>, want: &Refusal) {
    match got {
        Ok(h) => panic!("expected the refusal {want:?}, got {h:?}"),
        Err(e) => assert_eq!(e, HistoryError::Refused(want.clone())),
    }
}

/// The listing is newest first, and each commit shows its id, its date,
/// the reason and the client of its message.
pub async fn history_lists_commits_newest_first_with_reason_and_client<S: Storage>(store: S) {
    let a = hist_write(&store, "notes/a.md", "first reason").await;
    let b = hist_write(&store, "notes/b.md", "second reason").await;
    let c = hist_write(&store, "notes/c.md", "third reason").await;
    let h = hist_list(&store, "notes", "2000-01-01", None).await;
    assert_eq!(hist_ids(&h), vec![c, b, a], "{h:?}");
    let reasons = ["third reason", "second reason", "first reason"];
    for (item, reason) in h.commits.iter().zip(reasons) {
        assert!(hist_reason_is(item, reason), "{item:?}");
        assert_eq!(item.client.as_deref(), Some(HIST_CLIENT), "{item:?}");
        assert!(dates::unix_from_iso(&item.date).is_some(), "{item:?}");
    }
    assert!(h.complete);
    assert_eq!(h.omitted, 0);
    assert_eq!(h.commit, head(&store).await);
}

/// A file names its own commits, a folder those of every file under it,
/// and a name is never matched as the start of another name.
pub async fn history_filters_by_file_and_folder<S: Storage>(store: S) {
    let a = hist_write(&store, "notes/a.md", "note a").await;
    let b = hist_write(&store, "notes/b.md", "note b").await;
    let c = hist_write(&store, "other/c.md", "note c").await;
    let one = hist_list(&store, "notes/a.md", "2000-01-01", None).await;
    assert_eq!(hist_ids(&one), vec![a.clone()], "{one:?}");
    let folder = hist_list(&store, "notes", "2000-01-01", None).await;
    assert_eq!(hist_ids(&folder), vec![b.clone(), a.clone()], "{folder:?}");
    let slash = hist_list(&store, "notes/", "2000-01-01", None).await;
    assert_eq!(hist_ids(&slash), hist_ids(&folder));
    let all = hist_list(&store, "", "2000-01-01", None).await;
    for id in [&a, &b, &c] {
        assert!(hist_ids(&all).contains(id), "{all:?}");
    }
    let part = hist_list(&store, "notes/a", "2000-01-01", None).await;
    assert!(part.commits.is_empty(), "{part:?}");
    let part = hist_list(&store, "note", "2000-01-01", None).await;
    assert!(part.commits.is_empty(), "{part:?}");
}

/// since and until both include their own second, and a date that no
/// commit meets leaves the list empty.
pub async fn history_filters_by_date<S: Storage>(store: S) {
    let a = hist_write(&store, "notes/a.md", "date a").await;
    let b = hist_write(&store, "notes/b.md", "date b").await;
    let c = hist_write(&store, "notes/c.md", "date c").await;
    let all = hist_list(&store, "notes", "2000-01-01", None).await;
    assert_eq!(all.commits.len(), 3, "{all:?}");
    let newest = all.commits[0].date.clone();
    let oldest = all.commits[2].date.clone();
    let ours = [a.clone(), b.clone(), c.clone()];
    let none_of = |h: &History| ours.iter().all(|id| !hist_ids(h).contains(id));

    let h = hist_list(&store, "notes", &newest, None).await;
    assert!(hist_ids(&h).contains(&c), "since includes its own second");
    let h = hist_list(&store, "notes", &hist_shift(&newest, 1), None).await;
    assert!(none_of(&h), "since excludes the second before it: {h:?}");
    let h = hist_list(&store, "notes", "2000-01-01", Some(&oldest)).await;
    assert!(hist_ids(&h).contains(&a), "until includes its own second");
    let h = hist_list(
        &store,
        "notes",
        "2000-01-01",
        Some(&hist_shift(&oldest, -1)),
    )
    .await;
    assert!(none_of(&h), "until excludes the second after it: {h:?}");
    let h = hist_list(&store, "notes", &oldest, Some(&newest)).await;
    assert_eq!(hist_ids(&h), vec![c, b, a], "{h:?}");
    let h = hist_list(&store, "notes", "2099-01-01", None).await;
    assert!(h.commits.is_empty(), "{h:?}");
    let h = hist_list(&store, "notes", "1970-01-01", Some("2000-01-01")).await;
    assert!(h.commits.is_empty(), "{h:?}");
    assert_eq!(h.since, "1970-01-01T00:00:00Z");
    assert_eq!(h.until.as_deref(), Some("2000-01-01T23:59:59Z"));
}

/// A date that is not a date, and a range that ends before it starts, are
/// refused.
pub async fn history_refuses_bad_dates<S: Storage>(store: S) {
    hist_write(&store, "notes/a.md", "dates").await;
    let l = Limits::DEFAULT;
    for since in ["", "yesterday", "2026-13-01", "2026-12-14 08:00:00"] {
        hist_refused(
            hist_with(&store, "notes", since, None, &l).await,
            &Refusal::Since,
        );
    }
    for until in ["", "tomorrow", "2026-02-30"] {
        hist_refused(
            hist_with(&store, "notes", "2026-01-01", Some(until), &l).await,
            &Refusal::Until,
        );
    }
    hist_refused(
        hist_with(&store, "notes", "2026-12-14", Some("2026-12-13"), &l).await,
        &Refusal::Range,
    );
    hist_refused(
        hist_with(
            &store,
            "notes",
            "2026-12-14T10:00:00Z",
            Some("2026-12-14T09:59:59Z"),
            &l,
        )
        .await,
        &Refusal::Range,
    );
    let same = hist_with(&store, "notes", "2026-12-14", Some("2026-12-14"), &l).await;
    assert!(same.is_ok(), "{same:?}");
}

/// A path outside the base, with a dot segment, a backslash or an empty
/// segment, is refused before the storage is asked.
pub async fn history_refuses_a_path_outside_the_base<S: Storage>(store: S) {
    hist_write(&store, "notes/a.md", "paths").await;
    let l = Limits::DEFAULT;
    for path in [
        "..",
        "../x",
        "/x",
        "a\\b",
        ".git",
        ".kb",
        "notes/../x",
        "notes//a",
        "notes/.hidden",
        "a\nb",
        "x\u{202e}y",
    ] {
        match hist_with(&store, path, "2000-01-01", None, &l).await {
            Err(HistoryError::Refused(Refusal::Path(_))) => {}
            other => panic!("{path:?}: expected a path refusal, got {other:?}"),
        }
    }
}

/// An answer holds at most `max_shown` commits, the newest, and says it is
/// not complete.
pub async fn history_shows_at_most_the_cap<S: Storage>(store: S) {
    let _a = hist_write(&store, "notes/a.md", "cap a").await;
    let b = hist_write(&store, "notes/b.md", "cap b").await;
    let c = hist_write(&store, "notes/c.md", "cap c").await;
    let l = Limits {
        max_shown: 2,
        ..Limits::DEFAULT
    };
    let h = hist_with(&store, "notes", "2000-01-01", None, &l)
        .await
        .expect("a listing");
    assert_eq!(hist_ids(&h), vec![c.clone(), b.clone()], "{h:?}");
    assert!(!h.complete, "{h:?}");
    let l = Limits {
        max_shown: 3,
        ..Limits::DEFAULT
    };
    let h = hist_with(&store, "notes", "2000-01-01", None, &l)
        .await
        .expect("a listing");
    assert_eq!(h.commits.len(), 3, "{h:?}");
    assert!(h.complete, "{h:?}");
}

/// A range that holds `per_page * max_pages` commits or more is refused,
/// one commit fewer is listed.
pub async fn history_refuses_a_range_with_too_many_commits<S: Storage>(store: S) {
    let l = Limits {
        per_page: 2,
        max_pages: 2,
        max_shown: 50,
    };
    for name in ["a", "b", "c"] {
        hist_write(&store, &format!("notes/{name}.md"), name).await;
    }
    let h = hist_with(&store, "notes", "2000-01-01", None, &l).await;
    assert_eq!(h.expect("three commits fit").commits.len(), 3);
    hist_write(&store, "notes/d.md", "d").await;
    hist_refused(
        hist_with(&store, "notes", "2000-01-01", None, &l).await,
        &Refusal::TooMany,
    );
    let narrow = hist_with(&store, "notes/d.md", "2000-01-01", None, &l).await;
    assert_eq!(narrow.expect("one file fits").commits.len(), 1);
}

/// A listing that needs several requests returns every commit, in order.
pub async fn history_reads_every_page<S: Storage>(store: S) {
    let mut written = Vec::new();
    for n in 0..5 {
        written.push(hist_write(&store, &format!("notes/n{n}.md"), &format!("page {n}")).await);
    }
    written.reverse();
    let l = Limits {
        per_page: 2,
        max_pages: 3,
        max_shown: 50,
    };
    let h = hist_with(&store, "notes", "2000-01-01", None, &l)
        .await
        .expect("five commits fit in three pages of two");
    assert_eq!(hist_ids(&h), written, "{h:?}");
}

/// The answer never holds the text of a note, a diff, or the first line of
/// a commit message.
pub async fn history_never_returns_note_text_or_a_diff<S: Storage>(store: S) {
    let secret = "SECRET-HISTORY-TEXT-71c";
    let removed = "REMOVED-HISTORY-TEXT-93d";
    let first = writes::write(
        &store,
        &hist_ctx("keep it short"),
        write_req("notes/secret.md", &format!("# S\n\n{removed}\n"), None),
    )
    .await
    .expect("write");
    let sha = sha_at_head(&store, "notes/secret.md").await;
    let second = writes::write(
        &store,
        &hist_ctx("change it"),
        write_req("notes/secret.md", &format!("# S\n\n{secret}\n"), Some(&sha)),
    )
    .await
    .expect("write");
    let h = hist_list(&store, "notes", "2000-01-01", None).await;
    assert_eq!(
        hist_ids(&h),
        vec![second.commit.clone(), first.commit.clone()],
        "{h:?}"
    );
    let json = h.to_json();
    assert_eq!(json["commits"][0]["sha"], second.commit.as_str());
    let text = format!("{json}{h:?}");
    for part in [
        secret,
        removed,
        "kb write",
        "notes/secret.md",
        "+++",
        "---",
        "@@",
    ] {
        assert!(!text.contains(part), "{part}: {text}");
    }
}

/// A commit shows its fields, and no others.
pub async fn history_json_has_only_the_listed_fields<S: Storage>(store: S) {
    let c = hist_write(&store, "notes/a.md", "fields").await;
    let h = hist_list(&store, "notes", "2000-01-01", Some("2099-01-01")).await;
    let v = h.to_json();
    let mut top: Vec<&str> = v
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    top.sort_unstable();
    assert_eq!(
        top,
        [
            "commit",
            "commits",
            "complete",
            "omitted",
            "omitted_unrecorded",
            "path",
            "since",
            "until"
        ]
    );
    assert_eq!(v["path"], "notes");
    assert_eq!(v["since"], "2000-01-01T00:00:00Z");
    assert_eq!(v["until"], "2099-01-01T23:59:59Z");
    assert_eq!(v["complete"], true);
    let item = v["commits"][0].as_object().expect("commit object");
    let mut keys: Vec<&str> = item.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["client", "date", "reason", "sha"]);
    assert_eq!(v["commits"][0]["sha"], c.as_str());
    assert_eq!(v["commits"][0]["client"], HIST_CLIENT);
}

/// Another person's personal folder is answered like a path with no
/// history, and wide areas never list a commit that touched it.
pub async fn history_hides_another_persons_personal_folder<S: Storage>(store: S) {
    let secret = hist_raw(
        &store,
        "users/other-user/personal/diary.md",
        "kb write users/other-user/personal/diary.md",
        "private reason 5d2",
    )
    .await;
    let moved = hist_raw(
        &store,
        "archive/diary.md",
        "kb move users/other-user/personal/old.md to archive/diary.md",
        "private move 8e4",
    )
    .await;
    let shared = hist_raw(
        &store,
        "users/other-user/profile.md",
        "kb write users/other-user/profile.md",
        "profile reason",
    )
    .await;
    let mine = hist_raw(
        &store,
        "users/sample-user/personal/diary.md",
        "kb write users/sample-user/personal/diary.md",
        "my own reason",
    )
    .await;
    let store = Probe::new(store);
    let missing = hist_list(&store, "users/other-user/personal2", "2000-01-01", None).await;
    assert_eq!(store.histories(), 1);
    let strip = |h: &History| {
        let mut v = h.to_json();
        v["path"] = serde_json::Value::Null;
        v
    };
    for path in [
        "users/other-user/personal",
        "users/other-user/personal/diary.md",
        "users/other-user/personal/deeper/x.md",
        "Users/Other-User/Personal",
        "USERS/other-user/PERSONAL/diary.md",
    ] {
        let h = hist_list(&store, path, "2000-01-01", None).await;
        assert!(h.commits.is_empty(), "{path}: {h:?}");
        assert_eq!(strip(&h), strip(&missing), "{path}");
        assert_eq!(
            store.histories(),
            1,
            "{path}: the store was asked for commits"
        );
    }
    for path in ["", "users", "users/other-user", "archive"] {
        let h = hist_list(&store, path, "2000-01-01", None).await;
        let text = format!("{h:?}{}", h.to_json());
        assert!(!hist_ids(&h).contains(&secret), "{path}: {text}");
        assert!(!hist_ids(&h).contains(&moved), "{path}: {text}");
        assert!(!text.contains("private reason 5d2"), "{path}: {text}");
        assert!(!text.contains("private move 8e4"), "{path}: {text}");
    }
    let wide = hist_list(&store, "users/other-user", "2000-01-01", None).await;
    assert_eq!(hist_ids(&wide), vec![shared.clone()], "{wide:?}");
    let all = hist_list(&store, "", "2000-01-01", None).await;
    assert!(hist_ids(&all).contains(&shared), "{all:?}");
    assert!(hist_ids(&all).contains(&mine), "{all:?}");
    let own = hist_list(&store, "users/sample-user/personal", "2000-01-01", None).await;
    assert_eq!(hist_ids(&own), vec![mine], "{own:?}");
}

/// Another person's proposals are answered like a path with no history, in
/// any letter case, and no listing names a commit that touched them, not
/// even in the count of commits left out.
pub async fn history_hides_another_persons_proposals<S: Storage>(store: S) {
    let theirs = hist_raw(
        &store,
        "users/other-user/proposals/2026-12.md",
        "kb append users/other-user/proposals/2026-12.md",
        "their proposal 6b1",
    )
    .await;
    let upper = hist_raw(
        &store,
        "users/third-user/proposals/2026-11.md",
        "kb append users/third-user/proposals/2026-11.md",
        "their proposal 7c2",
    )
    .await;
    let store = Probe::new(store);
    let missing = hist_list(&store, "users/other-user/nothing-here", "2000-01-01", None).await;
    assert_eq!(store.histories(), 1);
    let strip = |h: &History| {
        let mut v = h.to_json();
        v["path"] = serde_json::Value::Null;
        v
    };
    for path in [
        "users/other-user/proposals",
        "users/other-user/proposals/2026-12.md",
        "Users/Other-User/Proposals",
        "USERS/Third-User/PROPOSALS/2026-11.md",
        "users/Sample-User/proposals",
    ] {
        let h = hist_list(&store, path, "2000-01-01", None).await;
        assert!(h.commits.is_empty(), "{path}: {h:?}");
        assert_eq!(strip(&h), strip(&missing), "{path}");
        assert_eq!(
            store.histories(),
            1,
            "{path}: the store was asked for commits"
        );
    }
    for path in ["", "users", "users/other-user", "Users/Other-User"] {
        let h = hist_list(&store, path, "2000-01-01", None).await;
        let text = format!("{h:?}{}", h.to_json());
        assert!(!hist_ids(&h).contains(&theirs), "{path}: {text}");
        assert!(!hist_ids(&h).contains(&upper), "{path}: {text}");
        assert!(!text.contains("their proposal"), "{path}: {text}");
        assert_eq!(h.omitted, 0, "{path}: {text}");
    }
}

/// Logs and proposals are left out of a wide listing and shown when the
/// path is inside them.
pub async fn history_leaves_out_logs_and_proposals_unless_asked<S: Storage>(store: S) {
    let note = hist_raw(
        &store,
        "projects/alpha/overview.md",
        "kb write projects/alpha/overview.md",
        "note reason",
    )
    .await;
    let log = hist_raw(
        &store,
        "logs/runs/2026-12.md",
        "kb append logs/runs/2026-12.md",
        "log reason",
    )
    .await;
    let prop = hist_raw(
        &store,
        "users/sample-user/proposals/2026-12.md",
        "kb append users/sample-user/proposals/2026-12.md",
        "proposal reason",
    )
    .await;
    let all = hist_list(&store, "", "2000-01-01", None).await;
    assert!(hist_ids(&all).contains(&note), "{all:?}");
    for hidden in [&log, &prop] {
        assert!(!hist_ids(&all).contains(hidden), "{all:?}");
    }
    assert_eq!(all.omitted, 2, "{all:?}");
    let text = all.to_json().to_string();
    for part in ["log reason", "proposal reason"] {
        assert!(!text.contains(part), "{part}: {text}");
    }
    let own = hist_list(&store, "users/sample-user", "2000-01-01", None).await;
    assert!(own.commits.is_empty(), "{own:?}");
    assert_eq!(own.omitted, 1, "{own:?}");
    let projects = hist_list(&store, "projects", "2000-01-01", None).await;
    assert_eq!(hist_ids(&projects), vec![note], "{projects:?}");
    assert_eq!(projects.omitted, 0);
    for (path, want) in [
        ("logs", &log),
        ("logs/runs", &log),
        ("logs/runs/2026-12.md", &log),
        ("users/sample-user/proposals", &prop),
        ("users/sample-user/proposals/2026-12.md", &prop),
    ] {
        let h = hist_list(&store, path, "2000-01-01", None).await;
        assert_eq!(hist_ids(&h), vec![want.clone()], "{path}: {h:?}");
        assert_eq!(h.omitted, 0, "{path}");
    }
}

/// A commit that was not made through this server has no recorded targets.
/// Where another person's personal folder may lie, it is left out, so it
/// cannot show a change to a private note. Elsewhere it is listed with no
/// reason and no client.
pub async fn history_omits_unrecorded_commits_where_other_personal_folders_lie<S: Storage>(
    store: S,
) {
    let personal = hist_commit(
        &store,
        "users/other-user/personal/x.md",
        "manual edit of a private note",
    )
    .await;
    let shared = hist_commit(&store, "projects/p.md", "manual edit of a project note").await;
    for path in ["", "users", "users/other-user"] {
        let h = hist_list(&store, path, "2000-01-01", None).await;
        assert!(!hist_ids(&h).contains(&personal), "{path}: {h:?}");
        assert!(!hist_ids(&h).contains(&shared), "{path}: {h:?}");
        assert!(h.omitted_unrecorded >= 1, "{path}: {h:?}");
        let text = format!("{h:?}{}", h.to_json());
        assert!(!text.contains("manual edit"), "{path}: {text}");
    }
    let p = hist_list(&store, "projects", "2000-01-01", None).await;
    assert_eq!(hist_ids(&p), vec![shared.clone()], "{p:?}");
    assert_eq!(p.commits[0].reason, None);
    assert_eq!(p.commits[0].client, None);
    assert_eq!(p.omitted_unrecorded, 0);
    let f = hist_list(&store, "projects/p.md", "2000-01-01", None).await;
    assert_eq!(hist_ids(&f), vec![shared], "{f:?}");
}

/// A commit made by hand can copy the first line of a recorded message for a
/// harmless path while it also touched another person's personal folder. In
/// a listing that is not wide, its reason and client are shown only when a
/// path of its first line is the path asked for or is inside it.
pub async fn history_shows_no_reason_when_the_subject_names_another_path<S: Storage>(store: S) {
    let head = head(&store).await;
    let message =
        "kb write projects/p.md\n\nReason: forged reason 7c1\nClient: forged-client\nSession: s\n";
    let both = store
        .commit(
            &head,
            &[
                put("users/other-user/profile.md", "# Profile\n"),
                put("users/other-user/personal/x.md", "# Private\n"),
            ],
            message,
        )
        .await
        .expect("commit");
    let path = "users/other-user/profile.md";
    let h = hist_list(&store, path, "2000-01-01", None).await;
    assert_eq!(hist_ids(&h), vec![both.clone()], "{h:?}");
    assert_eq!(h.commits[0].reason, None, "{h:?}");
    assert_eq!(h.commits[0].client, None, "{h:?}");
    let text = format!("{h:?}{}", h.to_json());
    assert!(!text.contains("forged"), "{text}");
    let named = hist_raw(
        &store,
        "projects/p.md",
        "kb write projects/p.md",
        "honest reason",
    )
    .await;
    let h = hist_list(&store, "projects", "2000-01-01", None).await;
    assert_eq!(hist_ids(&h), vec![named.clone()], "{h:?}");
    assert!(hist_reason_is(&h.commits[0], "honest reason"), "{h:?}");
    assert_eq!(h.commits[0].client.as_deref(), Some("raw-client"));
    let f = hist_list(&store, "projects/p.md", "2000-01-01", None).await;
    assert!(hist_reason_is(&f.commits[0], "honest reason"), "{f:?}");
    let other = hist_raw(
        &store,
        "notes/a.md",
        "kb write projects/q.md",
        "reason of another path",
    )
    .await;
    let h = hist_list(&store, "notes", "2000-01-01", None).await;
    assert_eq!(hist_ids(&h), vec![other], "{h:?}");
    assert_eq!(h.commits[0].reason, None, "{h:?}");
    assert_eq!(h.commits[0].client, None, "{h:?}");
}

/// The listing starts at the commit given, so later commits are not in it.
pub async fn history_reads_from_the_commit_given<S: Storage>(store: S) {
    let a = hist_write(&store, "notes/a.md", "from a").await;
    let b = hist_write(&store, "notes/b.md", "from b").await;
    let _c = hist_write(&store, "notes/c.md", "from c").await;
    let req = HistoryRequest {
        path: "notes",
        since: "2000-01-01",
        until: None,
    };
    let h = history::history(&store, &hist_caller(), &b, &req, &Limits::DEFAULT)
        .await
        .expect("a listing");
    assert_eq!(hist_ids(&h), vec![b, a], "{h:?}");
}

/// A commit that does not exist is not found, and the answer is the same
/// for a private path.
pub async fn history_of_an_unknown_commit_is_not_found<S: Storage>(store: S) {
    hist_write(&store, "notes/a.md", "unknown").await;
    let at = CommitId::new("0".repeat(40));
    for path in ["notes", "", "users/other-user/personal"] {
        let req = HistoryRequest {
            path,
            since: "2000-01-01",
            until: None,
        };
        let got = history::history(&store, &hist_caller(), &at, &req, &Limits::DEFAULT).await;
        assert_eq!(got, Err(HistoryError::CommitNotFound), "{path:?}");
    }
}

// Version 0.3 slice B: proposals.

const PROPOSER: &str = "sample-user";
const TODAY: &str = "2026-12-14";
const PROPOSALS: &str = "users/sample-user/proposals/2026-12.md";
const FACT: &str = "The sample tool is named Quill.";
const TARGET: &str = "projects/alpha/decisions.md";
const SOURCE: &str = "conversation about the sample tool";

fn propose_req<'a>(fact: &'a str, target: &'a str) -> ProposeRequest<'a> {
    ProposeRequest {
        folder: PROPOSER,
        today: TODAY,
        fact,
        source: SOURCE,
        stated: "2026-12-13",
        target,
    }
}

/// The entry a proposal of `fact` with `id` adds, as the suite sends it.
fn entry_of(id: &str, fact_lines: &str) -> String {
    format!(
        "- id: {id}\n  status: proposed\n  stated: 2026-12-13\n  proposed: {TODAY}\n  target: {TARGET}\n  client: {CLIENT}\n  source: {SOURCE}\n  fact:\n{fact_lines}"
    )
}

/// Runs a proposal and returns its outcome, panicking on a refusal.
async fn proposed<S: Storage>(s: &S, req: ProposeRequest<'_>) -> Proposed {
    match propose(s, &context(), req).await {
        Ok(p) => p,
        Err(e) => panic!("expected the proposal, refused: {e:?}"),
    }
}

/// The refusal of a proposal, as its debug text.
async fn propose_refusal<S: Storage>(s: &S, req: ProposeRequest<'_>) -> String {
    match propose(s, &context(), req).await {
        Ok(p) => panic!("expected a refusal, the proposal was written: {p:?}"),
        Err(e) => format!("{e:?}"),
    }
}

/// A proposal creates the month file in the caller's own folder with the
/// fixed title and heading, and one entry with a stable id, the status
/// proposed, the dates, the target, the client, the source and the fact.
/// A second proposal appends a second entry with another id and leaves the
/// first unchanged. The commit message names the action and the file.
pub async fn propose_creates_the_month_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    assert_eq!(at_head(&s, PROPOSALS).await, None);
    let p = proposed(&s, propose_req(FACT, TARGET)).await;
    assert!(p.id.starts_with("p-"), "{}", p.id);
    assert_eq!(p.id.len(), 14, "{}", p.id);
    assert!(
        p.id[2..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    let first = format!(
        "# Proposals\n\n## Entries\n\n{}",
        entry_of(&p.id, &format!("    {FACT}\n"))
    );
    written(&s, Ok(p.outcome.clone()), PROPOSALS, &first).await;
    assert_eq!(s.messages().len(), 1);
    assert!(
        s.messages()[0].starts_with(&format!("kb propose {PROPOSALS}\n")),
        "{:?}",
        s.messages()
    );
    let q = proposed(&s, propose_req("Line one.\n\nLine three.", TARGET)).await;
    assert_ne!(q.id, p.id);
    let both = format!(
        "{first}\n{}",
        entry_of(&q.id, "    Line one.\n\n    Line three.\n")
    );
    written(&s, Ok(q.outcome), PROPOSALS, &both).await;
}

/// Each month has its own file: a proposal in a new month starts a new
/// file and leaves the old one as it was.
pub async fn propose_starts_a_new_file_each_month<S: Storage>(store: S) {
    let s = Probe::new(store);
    proposed(&s, propose_req(FACT, TARGET)).await;
    let december = at_head(&s, PROPOSALS).await;
    let mut req = propose_req(FACT, TARGET);
    req.today = "2027-01-02";
    let p = proposed(&s, req).await;
    assert_eq!(p.outcome.path, "users/sample-user/proposals/2027-01.md");
    assert_eq!(at_head(&s, PROPOSALS).await, december);
    let jan = at_head(&s, "users/sample-user/proposals/2027-01.md")
        .await
        .expect("new month file");
    assert!(
        jan.starts_with("# Proposals\n\n## Entries\n\n- id: "),
        "{jan}"
    );
}

/// The fact holds no heading line, ATX or setext, and no line that is
/// only the word Now, in any case. Nothing is written. Hashes that make no
/// heading are kept.
pub async fn propose_refuses_headings_and_now_in_the_fact<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    for fact in [
        "# Title",
        "x\n## Two",
        "   ### three",
        "x\n###### Six",
        "x\n===",
        "x\n---",
        "x\n  -- ",
    ] {
        let got = propose_refusal(&s, propose_req(fact, TARGET)).await;
        assert_eq!(got, "ProposalHeadingInText", "{fact:?}");
    }
    for fact in ["Now", "x\n now ", "x\nNOW\ny"] {
        let got = propose_refusal(&s, propose_req(fact, TARGET)).await;
        assert_eq!(got, "ProposalNow", "{fact:?}");
    }
    assert_eq!(head(&s).await, before);
    let fact = "issue #42\n#tag\n####### seven\nnow and then\n- a - b";
    proposed(&s, propose_req(fact, TARGET)).await;
}

/// The fact and the source hold no carriage return; the fact is not empty.
pub async fn propose_refuses_crlf_and_empty_fact<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    let got = propose(&s, &context(), propose_req("a\r\nb", TARGET))
        .await
        .map(|p| p.outcome);
    refused(got, &WriteError::CarriageReturn(CrIn::Text));
    for fact in ["", "  \n \n"] {
        let got = propose(&s, &context(), propose_req(fact, TARGET))
            .await
            .map(|p| p.outcome);
        refused(got, &WriteError::EmptyText);
    }
    assert_eq!(head(&s).await, before);
}

/// The fact holds no control character other than a line feed, no line
/// or paragraph separator and no format character, like the source.
pub async fn propose_refuses_control_and_format_characters_in_the_fact<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    for fact in [
        "a\tb",
        "a\u{0}b",
        "a\u{1b}[31mb",
        "a\u{7f}b",
        "a\u{85}b",
        "a\u{2028}b",
        "a\u{2029}b",
        "a\u{202e}b",
        "a\u{200b}b",
        "a\u{feff}b",
    ] {
        assert_eq!(
            propose_refusal(&s, propose_req(fact, TARGET)).await,
            "ProposalFactCharacter",
            "{fact:?}"
        );
    }
    assert_eq!(head(&s).await, before);
    propose(&s, &context(), propose_req("line one\nline two", TARGET))
        .await
        .expect("a fact of several lines is accepted");
}

/// The source is one line of plain text: not empty, at most 300 bytes, no
/// control, separator or format character.
pub async fn propose_validates_the_source<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    let long = "s".repeat(301);
    for source in [
        "",
        "  ",
        "a\nb",
        "a\r",
        "a\u{2028}b",
        "a\u{202e}b",
        long.as_str(),
    ] {
        let mut req = propose_req(FACT, TARGET);
        req.source = source;
        assert_eq!(
            propose_refusal(&s, req).await,
            "ProposalSource",
            "{source:?}"
        );
    }
    assert_eq!(head(&s).await, before);
    let ok = "s".repeat(300);
    let mut req = propose_req(FACT, TARGET);
    req.source = &ok;
    proposed(&s, req).await;
}

/// The target is a note path under the path rule, outside archive/, logs/
/// and every proposals folder. Nothing is written.
pub async fn propose_validates_the_target<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    for target in [
        "",
        "../x.md",
        "/x.md",
        "Projects/A.md",
        "projects/a",
        "projects/a/",
        "archive/x.md",
        "projects/a/archive/x.md",
        "logs/runs/2026-12.md",
        "users/sample-user/proposals/2026-11.md",
        "users/other-user/proposals/x.md",
    ] {
        let got = propose_refusal(&s, propose_req(FACT, target)).await;
        assert_eq!(got, "ProposalTarget", "{target:?}");
    }
    assert_eq!(head(&s).await, before);
}

/// The stated day and today are real days, YYYY-MM-DD, and the stated day
/// is not after today. Nothing is written.
pub async fn propose_validates_the_dates<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    for stated in [
        "",
        "2026-12-15",
        "2026-13-01",
        "2026-12-32",
        "13-12-2026",
        "2026-12-1",
    ] {
        let mut req = propose_req(FACT, TARGET);
        req.stated = stated;
        assert_eq!(propose_refusal(&s, req).await, "ProposalDate", "{stated:?}");
    }
    for today in ["", "2026-12", "2026-00-10", "x"] {
        let mut req = propose_req(FACT, TARGET);
        req.today = today;
        assert_eq!(propose_refusal(&s, req).await, "ProposalDate", "{today:?}");
    }
    assert_eq!(head(&s).await, before);
    let mut req = propose_req(FACT, TARGET);
    req.stated = TODAY;
    proposed(&s, req).await;
}

/// The folder is one segment the path rule accepts. The core never takes
/// a path from the caller for the proposals file.
pub async fn propose_refuses_a_bad_folder<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    for folder in ["", "a/b", "..", "Other", "archive"] {
        let mut req = propose_req(FACT, TARGET);
        req.folder = folder;
        assert_eq!(
            propose_refusal(&s, req).await,
            "ProposalFolder",
            "{folder:?}"
        );
    }
    assert_eq!(head(&s).await, before);
}

/// A proposals file holds to the log hard limit, not the note limit.
pub async fn size_propose_refuses_above_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let mut big = String::from("# Proposals\n\n## Entries\n\n");
    while big.len() + 21 <= LOG_MAX {
        big.push_str("- invented old line\n");
    }
    seed(&s, &[(PROPOSALS, &big)]).await;
    let before = head(&s).await;
    match propose(&s, &context(), propose_req(FACT, TARGET)).await {
        Err(WriteError::TooLarge { new_bytes, limit }) => {
            assert_eq!(limit, LOG_MAX);
            assert!(new_bytes > LOG_MAX);
        }
        other => panic!("expected TooLarge, got {other:?}"),
    }
    assert_eq!(head(&s).await, before);
}

/// A proposals file above the note hard limit still takes a proposal.
pub async fn size_propose_allows_above_note_limit<S: Storage>(store: S) {
    let s = Probe::new(store);
    let mut big = String::from("# Proposals\n\n## Entries\n\n");
    while big.len() < NOTE_MAX + 100 {
        big.push_str("- invented old line\n");
    }
    seed(&s, &[(PROPOSALS, &big)]).await;
    proposed(&s, propose_req(FACT, TARGET)).await;
}

/// Append, replace section, write and move refuse every path in a
/// proposals folder, as source or destination. Nothing is written.
pub async fn proposals_change_only_through_propose<S: Storage>(store: S) {
    let s = Probe::new(store);
    proposed(&s, propose_req(FACT, TARGET)).await;
    seed(&s, &[("notes/a.md", "# A\n\n## Entries\n\n- one\n")]).await;
    let sha = sha_at_head(&s, PROPOSALS).await;
    let before = head(&s).await;
    let want = "ProposalsByToolOnly";
    let got = append(&s, &context(), append_req(PROPOSALS, "## Entries", "- x")).await;
    refused_as(got, want);
    let got = writes::replace_section(
        &s,
        &context(),
        replace_req(PROPOSALS, "## Entries", "- x", &sha),
    )
    .await;
    refused_as(got, want);
    let got = writes::write(&s, &context(), write_req(PROPOSALS, "# P\n", Some(&sha))).await;
    refused_as(got, want);
    let got = writes::write(
        &s,
        &context(),
        write_req("users/sample-user/proposals/2027-01.md", "# P\n", None),
    )
    .await;
    refused_as(got, want);
    let got = writes::move_note(&s, &context(), move_req(PROPOSALS, "archive/p.md")).await;
    refused_as(got, want);
    let got = writes::move_note(
        &s,
        &context(),
        move_req("notes/a.md", "users/sample-user/proposals/2027-02.md"),
    )
    .await;
    refused_as(got, want);
    assert_eq!(head(&s).await, before);
}

/// Edit in a proposals file changes exactly one status line, from
/// proposed to rejected or to accepted with a full commit id. Any other
/// change, a deleted entry included, is refused.
pub async fn proposals_edit_changes_only_the_status<S: Storage>(store: S) {
    let s = Probe::new(store);
    let p = proposed(&s, propose_req(FACT, TARGET)).await;
    let q = proposed(&s, propose_req("Second invented fact.", TARGET)).await;
    let accepted = format!("  status: accepted {}", "a1".repeat(20));
    let before = head(&s).await;
    let sha = sha_at_head(&s, PROPOSALS).await;
    let p_status = format!("- id: {}\n  status: proposed", p.id);
    let q_status = format!("- id: {}\n  status: proposed", q.id);
    let bad: Vec<(String, String)> = vec![
        (
            format!("    {FACT}"),
            "    The sample tool is named Pen.".to_owned(),
        ),
        (
            p_status.clone(),
            format!("- id: {}\n  status: accepted", p.id),
        ),
        (
            p_status.clone(),
            format!("- id: {}\n  status: accepted zz", p.id),
        ),
        (p_status.clone(), format!("- id: {}\n  status: done", p.id)),
        (
            p_status.clone(),
            format!("- id: {}\n  status: rejected\n  extra: x", p.id),
        ),
        (
            p_status.clone(),
            "- id: p-000000000000\n  status: rejected".to_owned(),
        ),
        (
            format!("{p_status}\n  stated: 2026-12-13"),
            format!("- id: {}\n  status: rejected\n  stated: 2026-12-01", p.id),
        ),
        (format!("\n- id: {}", q.id), "\n".to_owned()),
    ];
    for (passage, replacement) in &bad {
        let got = writes::edit(
            &s,
            &context(),
            edit_req(PROPOSALS, &sha, passage, replacement),
        )
        .await;
        refused_as(got, "ProposalStatusOnly");
    }
    assert_eq!(head(&s).await, before);
    let to = format!("- id: {}\n{accepted}", p.id);
    let got = writes::edit(&s, &context(), edit_req(PROPOSALS, &sha, &p_status, &to)).await;
    assert!(got.is_ok(), "{got:?}");
    let sha = sha_at_head(&s, PROPOSALS).await;
    let to = format!("- id: {}\n  status: rejected", q.id);
    let got = writes::edit(&s, &context(), edit_req(PROPOSALS, &sha, &q_status, &to)).await;
    assert!(got.is_ok(), "{got:?}");
    let text = at_head(&s, PROPOSALS).await.expect("file");
    assert!(text.contains(&format!("{}\n{accepted}\n", p.id)), "{text}");
    assert!(
        text.contains(&format!("{}\n  status: rejected\n", q.id)),
        "{text}"
    );
    // An accepted or rejected entry never goes back.
    let sha = sha_at_head(&s, PROPOSALS).await;
    let got = writes::edit(&s, &context(), edit_req(PROPOSALS, &sha, &to, &q_status)).await;
    refused_as(got, "ProposalStatusOnly");
    let again = format!("- id: {}\n{accepted}", q.id);
    let got = writes::edit(&s, &context(), edit_req(PROPOSALS, &sha, &to, &again)).await;
    refused_as(got, "ProposalStatusOnly");
}

/// A proposals file holding a carriage return takes no proposal.
pub async fn proposals_refuse_a_crlf_file<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[(PROPOSALS, "# Proposals\r\n\r\n## Entries\r\n")]).await;
    let before = head(&s).await;
    let got = propose(&s, &context(), propose_req(FACT, TARGET))
        .await
        .map(|p| p.outcome);
    refused(got, &WriteError::CarriageReturn(CrIn::File));
    assert_eq!(head(&s).await, before);
}

// The short rules block (v0.3 slice G).

const SHORT_ORG: &str = "# Organization rules\n\nOrganization text SR-ORG-FULL-3d9.\n\n## Absolute rules\n\n- Organization absolute SR-ORG-ABS-3d9.\n\n## Background\n\nOrganization background SR-ORG-OTHER-3d9.\n";
const SHORT_PREFS: &str = "---\ntitle: Preferences\nupdated: 2026-12-14\n---\n# Preferences\n\nPersonal text SR-PREFS-FULL-3d9.\n\n## Absolute rules\n\n- First personal rule SR-ABS-ONE-3d9.\n- Last personal rule SR-ABS-LAST-3d9.\n\n## Writing style\n\n- Long personal style SR-PREFS-OTHER-3d9.\n";
const SHORT_NOTE: &str = "# Alpha\n\n## Entries\n\n- one\n";
const SHORT_PREFS_PATH: &str = "users/sample-user/preferences.md";

fn short_server() -> crate::server::ServerInfo {
    crate::server::ServerInfo {
        build: "kb-server guard suite build".to_owned(),
        credential: None,
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
    }
}

fn short_writer() -> Caller {
    Caller::new("sample-user", Scope::Write, CLIENT, SESSION).expect("caller")
}

async fn short_call<S: Storage>(
    s: &S,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, crate::tools::ToolFailure> {
    crate::tools::dispatch(s, &short_server(), &short_writer(), name, &args).await
}

fn short_append_args(heading: &str) -> serde_json::Value {
    serde_json::json!({
        "path": "projects/alpha/overview.md",
        "heading": heading,
        "text": "- two",
        "reason": REASON,
    })
}

/// The short block the standard short seed must give: each file's
/// absolute rules, in the owner's order, nothing else.
fn short_block_wanted() -> serde_json::Value {
    serde_json::json!({
        "files": [
            { "path": crate::rules::ORG_RULES, "rules": "- Organization absolute SR-ORG-ABS-3d9.\n" },
            { "path": SHORT_PREFS_PATH, "rules": "- First personal rule SR-ABS-ONE-3d9.\n- Last personal rule SR-ABS-LAST-3d9.\n" },
        ],
        "left_out_lines": 0,
    })
}

/// A success response of a tool other than the router carries the short
/// block, in the owner's order, and none of the rest of the rule files.
pub async fn short_rules_ride_on_writes_and_reads<S: Storage>(store: S) {
    seed(
        &store,
        &[
            (crate::rules::ORG_RULES, SHORT_ORG),
            (SHORT_PREFS_PATH, SHORT_PREFS),
            ("projects/alpha/overview.md", SHORT_NOTE),
        ],
    )
    .await;
    let v = short_call(&store, "kb_append", short_append_args("## Entries"))
        .await
        .expect("append");
    assert_eq!(v["absolute_rules"], short_block_wanted(), "{v}");
    assert!(
        v.get("rules").is_none(),
        "the full block rode on a write: {v}"
    );
    let text = v.to_string();
    for marker in [
        "SR-PREFS-FULL-3d9",
        "SR-PREFS-OTHER-3d9",
        "SR-ORG-FULL-3d9",
        "SR-ORG-OTHER-3d9",
    ] {
        assert!(!text.contains(marker), "{marker} in {v}");
    }
    let r = short_call(
        &store,
        "kb_read",
        serde_json::json!({ "path": "projects/alpha/overview.md" }),
    )
    .await
    .expect("read");
    assert_eq!(r["absolute_rules"], short_block_wanted(), "{r}");
    assert!(
        r.get("rules").is_none(),
        "the full block rode on a read: {r}"
    );
    let e = short_call(&store, "kb_append", short_append_args("## Missing"))
        .await
        .expect_err("missing heading");
    let j = e.to_json();
    assert_eq!(j["absolute_rules"], short_block_wanted(), "{j}");
    assert!(j.get("rules").is_none(), "{j}");
}

/// kb_router still carries every rule file whole.
pub async fn short_rules_leave_the_router_whole<S: Storage>(store: S) {
    seed(
        &store,
        &[
            (crate::rules::ORG_RULES, SHORT_ORG),
            (SHORT_PREFS_PATH, SHORT_PREFS),
            ("README.md", "# Router\n"),
        ],
    )
    .await;
    let v = short_call(&store, "kb_router", serde_json::json!({}))
        .await
        .expect("router");
    let files = v["rules"]["files"].as_array().expect("full rules files");
    let got: Vec<(&str, &str)> = files
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap_or(""),
                f["content"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (crate::rules::ORG_RULES, SHORT_ORG),
            (SHORT_PREFS_PATH, SHORT_PREFS)
        ],
        "{v}"
    );
}

/// A preferences file with no absolute rules section fails closed: the
/// short block then holds the file's first section, never nothing, on a
/// success and on an error alike.
pub async fn short_rules_fail_closed_without_the_section<S: Storage>(store: S) {
    let prefs = "---\ntitle: Preferences\nupdated: 2026-12-14\n---\n# Preferences\n\n## Standing rules\n\n- Only standing rule SR-FIRST-3d9.\n\n## Writing style\n\n- Style SR-SECOND-3d9.\n";
    seed(
        &store,
        &[
            (SHORT_PREFS_PATH, prefs),
            ("projects/alpha/overview.md", SHORT_NOTE),
        ],
    )
    .await;
    let wanted = serde_json::json!({
        "files": [{ "path": SHORT_PREFS_PATH, "rules": "- Only standing rule SR-FIRST-3d9.\n" }],
        "left_out_lines": 0,
    });
    let v = short_call(&store, "kb_append", short_append_args("## Entries"))
        .await
        .expect("append");
    assert_eq!(v["absolute_rules"], wanted, "{v}");
    let e = short_call(&store, "kb_append", short_append_args("## Missing"))
        .await
        .expect_err("missing heading");
    assert_eq!(e.to_json()["absolute_rules"], wanted);
}

/// A long organization file, with or without an absolute rules section,
/// never uses up the room of the personal absolute rules, on a success or
/// on an error.
pub async fn short_rules_of_one_file_never_push_out_another<S: Storage>(store: S) {
    let line = format!("- {}\n", "o".repeat(97));
    // Lines of 100 bytes: 3 fit under the 300 bytes of text that stands in,
    // 10 under the 1000 bytes of a real section.
    for (heading, kept) in [("", 3), ("## Absolute rules\n\n", 10)] {
        let org = format!("# Organization rules\n\n{heading}{}", line.repeat(12));
        seed(
            &store,
            &[
                (crate::rules::ORG_RULES, org.as_str()),
                (SHORT_PREFS_PATH, SHORT_PREFS),
                ("projects/alpha/overview.md", SHORT_NOTE),
            ],
        )
        .await;
        let wanted = serde_json::json!({
            "files": [
                { "path": crate::rules::ORG_RULES, "rules": line.repeat(kept) },
                { "path": SHORT_PREFS_PATH, "rules": "- First personal rule SR-ABS-ONE-3d9.\n- Last personal rule SR-ABS-LAST-3d9.\n" },
            ],
            "left_out_lines": 12 - kept,
        });
        let v = short_call(&store, "kb_append", short_append_args("## Entries"))
            .await
            .expect("append");
        assert_eq!(v["absolute_rules"], wanted, "{v}");
        let e = short_call(&store, "kb_append", short_append_args("## Missing"))
            .await
            .expect_err("missing heading");
        assert_eq!(e.to_json()["absolute_rules"], wanted);
    }
}
