//! The guard suite: the tests every storage adapter must pass unchanged.
//!
//! Each test is a public async function that takes an empty store, as a
//! fresh adapter would give it, and panics when a guard does not hold. The
//! [`guard_suite!`](crate::guard_suite!) macro turns all of them into
//! `#[test]` functions. A storage adapter runs the whole suite with:
//!
//! ```ignore
//! // In the adapter's tests, with kb-core as a dev dependency with the
//! // feature test-support. The closure gets the test name and returns an
//! // empty store for that test.
//! mod guard_suite {
//!     kb_core::guard_suite!(|_test: &str| my_adapter::Store::for_test());
//! }
//! ```
//!
//! The suite needs no runtime: [`block_on`] is a tiny executor that parks
//! the test thread until the future wakes it.
//!
//! Every value written by the suite is invented.

use crate::commit::{CommitContext, ContextField};
use crate::path::PathRule;
use crate::storage::{
    BlobSha, Change, CommitId, Entry, EntryKind, FileAtCommit, Storage, StorageError,
};
use crate::writes::{
    self, AppendRequest, CrIn, EditRequest, MoveRequest, WriteError, WriteOutcome, WriteRequest,
    append,
};
use std::cell::RefCell;
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

/// Turns every test of the guard suite into a `#[test]` function.
///
/// The argument is a closure, or any value callable as
/// `fn(&'static str) -> S` with `S: Storage`. It receives the test name and
/// returns an empty store for that test.
#[macro_export]
macro_rules! guard_suite {
    ($make:expr) => {
        $crate::__guard_suite_tests!($make;
            storage_blob_sha_matches_git,
            storage_read_absent_is_none,
            storage_reads_old_commits,
            storage_lists_a_folder,
            storage_commit_refuses_stale_parent,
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
            move_renames_in_one_commit,
            move_out_of_archive,
            move_refuses_existing_destination,
            move_refuses_absent_source,
            move_refuses_empty_source,
            move_checks_source_path,
            move_checks_destination_path,
            move_refuses_moved_branch,
            commit_message_holds_client_session_reason,
            every_write_refuses_empty_reason,
            every_write_refuses_empty_client,
            every_write_refuses_empty_session,
            every_write_refuses_control_characters,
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
                $crate::guard_suite::block_on($crate::guard_suite::$name(make(stringify!($name))));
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
}

impl<S: Storage> Probe<S> {
    /// Wraps `inner`.
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            messages: RefCell::new(Vec::new()),
            interfere: RefCell::new(None),
        }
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

/// Append checks the path rule, even for a file that exists.
pub async fn append_checks_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("Notes/Log.md", LOG)]).await;
    let before = head(&s).await;
    let got = append(
        &s,
        &context(),
        append_req("Notes/Log.md", "## Items", "- x"),
    )
    .await;
    refused(got, &WriteError::InvalidPath(PathRule::Uppercase));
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

/// Edit checks the path rule, even for a file that exists.
pub async fn edit_checks_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("Notes/A.md", "Status: draft.\n")]).await;
    let sha = sha_at_head(&s, "Notes/A.md").await;
    let before = head(&s).await;
    let got = writes::edit(
        &s,
        &context(),
        edit_req("Notes/A.md", &sha, "draft", "final"),
    )
    .await;
    refused(got, &WriteError::InvalidPath(PathRule::Uppercase));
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

/// Write checks the path rule.
pub async fn write_checks_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    let before = head(&s).await;
    let got = writes::write(&s, &context(), write_req("Notes/New.md", "# New\n", None)).await;
    refused(got, &WriteError::InvalidPath(PathRule::Uppercase));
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

/// Move checks the path rule on the source.
pub async fn move_checks_source_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("Notes/A.md", "# A\n")]).await;
    let before = head(&s).await;
    let got = writes::move_note(&s, &context(), move_req("Notes/A.md", "notes/a.md")).await;
    refused(got, &WriteError::InvalidPath(PathRule::Uppercase));
    assert_eq!(head(&s).await, before);
}

/// Move checks the path rule on the destination.
pub async fn move_checks_destination_path<S: Storage>(store: S) {
    let s = Probe::new(store);
    seed(&s, &[("notes/a.md", "# A\n")]).await;
    let before = head(&s).await;
    let got = writes::move_note(&s, &context(), move_req("notes/a.md", "Notes/A.md")).await;
    refused(got, &WriteError::InvalidPath(PathRule::Uppercase));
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

// Tests: commit.

const OPS_FILES: [(&str, &str); 3] = [
    ("ops/log.md", "# Log\n\n## Items\n\n- one\n"),
    ("ops/status.md", "Status: draft.\n"),
    ("ops/old.md", "# Old\n"),
];

/// Runs each of the four writes once, with `ctx`, on the files of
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
    let r = writes::write(s, ctx, write_req("ops/new.md", "# New\n", None)).await;
    out.push(("write", r));
    let r = writes::move_note(s, ctx, move_req("ops/old.md", "archive/old.md")).await;
    out.push(("move", r));
    out
}

async fn every_write_refuses<S: Storage>(store: S, contexts: &[(CommitContext, WriteError)]) {
    seed(&store, &OPS_FILES).await;
    let s = Probe::new(store);
    let before = head(&s).await;
    for (ctx, want) in contexts {
        for (op, got) in every_write(&s, ctx).await {
            match got {
                Ok(o) => panic!("{op}: expected {want:?}, the write succeeded: {o:?}"),
                Err(e) => assert_eq!(&e, want, "{op}"),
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
        "kb write ops/new.md",
        "kb move ops/old.md to archive/old.md",
    ]
    .iter()
    .map(|first| format!("{first}{tail}"))
    .collect();
    assert_eq!(s.messages(), want);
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
