//! The storage interface every storage adapter implements.
//!
//! It is the Storage row of the table in docs/ARCHITECTURE.md, "Adapters":
//! resolve the head commit, read a file at a commit with its blob sha, list a
//! folder, and commit several file changes at once, refusing when the branch
//! moved.
//!
//! The methods are async without a `Send` bound, because futures on
//! Cloudflare Workers are not `Send`.
//!
//! No type here prints note content in its `Debug` output: a file or a
//! change shows its path, its sha and its length in bytes only, so a log
//! line made with `{:?}` never holds a note.

use crate::encrypted::{EncryptionError, EncryptionStatus};
use std::fmt;

/// A commit id as the storage reports it. For git, the commit sha.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommitId(String);

impl CommitId {
    /// Wraps an id reported by the storage.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The git blob sha of a file's content: lowercase hex sha1 of
/// `blob <length in bytes>\0<content>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlobSha(String);

impl BlobSha {
    /// Wraps a sha reported by the storage or sent by a client.
    pub fn new(sha: impl Into<String>) -> Self {
        Self(sha.into())
    }

    /// Computes the git blob sha of `content`, the same value git and GitHub
    /// report for a file holding exactly these bytes.
    pub fn of(content: &str) -> Self {
        let mut h = sha1_smol::Sha1::new();
        h.update(format!("blob {}\0", content.len()).as_bytes());
        h.update(content.as_bytes());
        Self(h.digest().to_string())
    }

    /// The sha as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BlobSha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A file read at one commit. Its `Debug` output shows the sha and the
/// length, never the content.
#[derive(Clone, PartialEq, Eq)]
pub struct FileAtCommit {
    /// The whole content.
    pub content: String,
    /// The git blob sha of that content.
    pub sha: BlobSha,
}

impl fmt::Debug for FileAtCommit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("FileAtCommit");
        d.field("sha", &self.sha)
            .field("bytes", &self.content.len());
        if cfg!(feature = "break_debug_redaction") {
            d.field("content", &self.content);
        }
        d.finish()
    }
}

/// The kind of a folder entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    /// A file.
    File,
    /// A folder.
    Folder,
}

/// One entry of a folder listing: its name inside the folder, not its path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    /// The name inside the folder.
    pub name: String,
    /// File or folder.
    pub kind: EntryKind,
}

/// One file change inside a commit. Its `Debug` output shows the path and
/// the length, never the content.
#[derive(Clone, PartialEq, Eq)]
pub enum Change {
    /// Creates the file or replaces its whole content.
    Put {
        /// Path from the repository root, no leading slash.
        path: String,
        /// The new content.
        content: String,
    },
    /// Deletes the file. Deleting a file that does not exist fails the
    /// whole commit.
    Delete {
        /// Path from the repository root, no leading slash.
        path: String,
    },
}

impl fmt::Debug for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Change::Put { path, content } => {
                let mut d = f.debug_struct("Put");
                d.field("path", path).field("bytes", &content.len());
                if cfg!(feature = "break_debug_redaction") {
                    d.field("content", content);
                }
                d.finish()
            }
            Change::Delete { path } => f.debug_struct("Delete").field("path", path).finish(),
        }
    }
}

impl Change {
    /// The path the change touches.
    pub fn path(&self) -> &str {
        match self {
            Change::Put { path, .. } | Change::Delete { path } => path,
        }
    }
}

/// The fixed reason given for a path that is a link or a submodule. It
/// never names the target.
pub const NOT_A_FILE: &str = "not a regular file";

/// A storage failure. It never carries note content or credentials: the
/// adapter error holds only a fixed text chosen in the adapter's code and an
/// optional status code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageError {
    /// The branch head is no longer the expected parent. Nothing was
    /// committed.
    BranchMoved,
    /// The commit, folder or file named does not exist.
    NotFound,
    /// A change would put a file where the parent commit, or another change
    /// of the same commit, has a folder. Nothing was committed.
    PathIsFolder,
    /// A change would put a file under a path that is a file in the parent
    /// commit or in another change of the same commit. Nothing was
    /// committed.
    ParentIsFile,
    /// A read named a path that is a symbolic link or a submodule. Both
    /// are refused, never followed, and the answer never says where they
    /// point.
    NotAFile,
    /// Any other failure of the adapter.
    Adapter {
        /// A fixed description, written in the adapter's source.
        what: &'static str,
        /// A status code from the provider, when there is one.
        status: Option<u16>,
    },
    /// A read would pass a size or work limit the caller set, such as the
    /// archive limits of [`Storage::archive`]. Nothing partial is returned.
    OverBudget,
    /// An encrypted read or write was refused
    /// ([`EncryptingStore`](crate::encrypted::EncryptingStore)). Nothing
    /// was committed.
    Encryption(EncryptionError),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::BranchMoved => f.write_str("the branch moved since it was read"),
            StorageError::NotFound => f.write_str("not found in storage"),
            StorageError::PathIsFolder => f.write_str("the destination is a folder"),
            StorageError::ParentIsFile => f.write_str("a parent of the destination is a file"),
            StorageError::NotAFile => f.write_str(NOT_A_FILE),
            StorageError::Adapter {
                what,
                status: Some(s),
            } => write!(f, "storage failed: {what} (status {s})"),
            StorageError::Adapter { what, status: None } => write!(f, "storage failed: {what}"),
            StorageError::OverBudget => f.write_str("the read passed its size or work limit"),
            StorageError::Encryption(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for StorageError {}

/// The limits of one archive read ([`Storage::archive`]). They stand in
/// for a CPU budget: on Workers the clock does not move while code runs,
/// so the work is bounded by bytes, checked as it goes, before the
/// platform would end the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveLimits {
    /// The most bytes of the packed archive, as it comes over the wire.
    pub max_packed_bytes: u64,
    /// The most bytes unpacked, every entry counted, kept or not.
    pub max_unpacked_bytes: u64,
    /// The most bytes of the files kept.
    pub max_kept_bytes: u64,
    /// The most files kept.
    pub max_kept_files: usize,
}

/// One regular file of an archive. Its `Debug` output shows the path and
/// the length, never the content.
#[derive(Clone, PartialEq, Eq)]
pub struct ArchivedFile {
    /// Path from the repository root, no leading slash.
    pub path: String,
    /// The bytes as stored. An encrypted file comes as its ciphertext.
    pub content: Vec<u8>,
}

impl fmt::Debug for ArchivedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("ArchivedFile");
        d.field("path", &self.path)
            .field("bytes", &self.content.len());
        if cfg!(feature = "break_debug_redaction") {
            d.field("content", &String::from_utf8_lossy(&self.content));
        }
        d.finish()
    }
}

/// The adapter error of a store that has no archive read.
pub const NO_ARCHIVE: &str = "this storage cannot read an archive";

/// The adapter error of a store that cannot list commits.
pub const NO_HISTORY: &str = "this storage cannot list commits";

/// What a commit listing asks for ([`Storage::history`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryQuery<'a> {
    /// A file or a folder, from the repository root, no leading slash. The
    /// empty text means the whole base.
    pub path: &'a str,
    /// Only commits made at or after this time, `YYYY-MM-DDTHH:MM:SSZ`.
    pub since: Option<&'a str>,
    /// Only commits made at or before this time, `YYYY-MM-DDTHH:MM:SSZ`.
    pub until: Option<&'a str>,
    /// Commits asked for in one request, 1 to 100.
    pub per_page: usize,
    /// The most requests the listing may make.
    pub max_pages: usize,
}

/// One commit of a listing. Its `Debug` output shows the id, the date and
/// the length of the message, never the message.
#[derive(Clone, PartialEq, Eq)]
pub struct CommitInfo {
    /// The commit.
    pub id: CommitId,
    /// When it was made, `YYYY-MM-DDTHH:MM:SSZ`, UTC.
    pub date: String,
    /// The whole commit message.
    pub message: String,
}

impl fmt::Debug for CommitInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("CommitInfo");
        d.field("id", &self.id)
            .field("date", &self.date)
            .field("message_bytes", &self.message.len());
        if cfg!(feature = "break_debug_redaction") {
            d.field("message", &self.message);
        }
        d.finish()
    }
}

/// The interface between the core and a storage provider.
///
/// Every implementation must pass the guard suite in
/// [`crate::guard_suite`] unchanged.
// Futures on Cloudflare Workers are not Send, so the trait states no Send
// bound. That is what the async_fn_in_trait lint warns about.
#[allow(async_fn_in_trait)]
pub trait Storage {
    /// The commit the branch points at now.
    async fn head(&self) -> Result<CommitId, StorageError>;

    /// One file at a commit, or `None` when the file does not exist there.
    /// `NotFound` means the commit does not exist.
    ///
    /// Paths compare byte for byte: no folding of letter case, no Unicode
    /// normalization, no trimming. `Users/a.md` and `users/a.md` are two
    /// different paths, and a path that matches no file exactly reads as
    /// `None`, even on a provider or a disk that ignores case. The core's
    /// read privacy rule ([`Caller::may_read`](crate::caller::Caller::may_read))
    /// is safe only because of this.
    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError>;

    /// The entries directly inside `folder` at a commit, sorted by name.
    /// The root folder is `""`. `NotFound` when the commit or the folder
    /// does not exist. For an unknown commit, the answer is the same
    /// `NotFound` that [`read`](Storage::read) gives, also for the root:
    /// kb_read relies on it to answer a private path like a missing file.
    /// `folder` compares byte for byte, as in `read`.
    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError>;

    /// Commits all `changes` at once as one new commit whose parent is
    /// `parent`, and moves the branch to it.
    ///
    /// What an adapter must guarantee:
    ///
    /// 1. The new commit's only parent is `parent`, and its tree is the tree
    ///    of `parent` with every change applied.
    /// 2. All or nothing. When any change fails, the branch does not move
    ///    and no change is visible on it. A `Delete` of a file that does not
    ///    exist at `parent` fails the whole commit (`NotFound` or an adapter
    ///    error). An empty `changes` list is refused with an adapter error.
    /// 3. One path is never both a file and a folder, in the parent and the
    ///    result taken together, so a path never changes kind inside one
    ///    commit. Each `Put` is checked in change order. When its path is a
    ///    folder in `parent` or in the result (some path starts with
    ///    `<path>/`), the whole commit fails with `PathIsFolder`. Otherwise,
    ///    when a folder on its way is a file in `parent` or in the result,
    ///    it fails with `ParentIsFile`. So a commit that deletes
    ///    `notes/alpha` and puts `notes/alpha/b.md` is `ParentIsFile`. When
    ///    one commit breaks both ways, either answer will do. These two are
    ///    typed so the model is told plainly what is wrong, whatever text
    ///    the provider gave.
    /// 4. The branch is never forced. The adapter reads the branch head
    ///    immediately before it moves the branch, refuses with
    ///    `BranchMoved` when that head is not `parent`, and moves the branch
    ///    only as a fast forward from that head to the new commit.
    ///
    /// Point 4 is stronger than a ref update with force set to false, which
    /// refuses only a move that is not a fast forward. If the branch was
    /// reset to an ancestor of `parent`, such an update would still be a
    /// fast forward and would bring back the commits the reset dropped; the
    /// head check refuses it. An adapter that cannot make the check and the
    /// move one atomic step keeps a narrow race between them: a reset of
    /// the branch to an ancestor of `parent` landing in that gap is not
    /// caught. A writer that only adds commits is always caught, because
    /// the move is then not a fast forward. Each adapter states this limit
    /// in its own documentation.
    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError>;

    /// Every regular file at a commit whose path `keep` accepts, read as
    /// one archive, sorted by path. Links and submodules are never
    /// returned. Paths compare byte for byte, as in `read`. `NotFound` when
    /// the commit does not exist. Passing any of `limits` is `OverBudget`,
    /// and then nothing is returned, never a part of the files.
    ///
    /// The default has no archive and answers an adapter error
    /// ([`NO_ARCHIVE`]); kb_find then refuses its archive plan.
    async fn archive(
        &self,
        at: &CommitId,
        keep: &dyn Fn(&str) -> bool,
        limits: &ArchiveLimits,
    ) -> Result<Vec<ArchivedFile>, StorageError> {
        let _ = (at, keep, limits);
        Err(StorageError::Adapter {
            what: NO_ARCHIVE,
            status: None,
        })
    }

    /// The commits reachable from `at` that changed `query.path`, newest
    /// first, made within `query.since` and `query.until` (both ends
    /// included). A commit changed a path when the path, or any file under
    /// it, differs between the commit and its parent; the whole base
    /// (`""`) lists every commit. Names match whole segments: `notes/a`
    /// does not match `notes/a.md`. Only ids, dates and messages come back,
    /// never a file or a diff.
    ///
    /// At most `query.max_pages` requests are made, `query.per_page`
    /// commits each. A range that holds `per_page * max_pages` commits or
    /// more is `OverBudget`, and then nothing is returned, never a part of
    /// the list. `NotFound` when `at` does not exist.
    ///
    /// The default cannot list commits and answers an adapter error
    /// ([`NO_HISTORY`]).
    async fn history(
        &self,
        at: &CommitId,
        query: &HistoryQuery<'_>,
    ) -> Result<Vec<CommitInfo>, StorageError> {
        let _ = (at, query);
        Err(StorageError::Adapter {
            what: NO_HISTORY,
            status: None,
        })
    }

    /// Whether this store encrypts, for kb_status. `None` for a store that
    /// is not an [`EncryptingStore`](crate::encrypted::EncryptingStore).
    fn encryption(&self) -> Option<EncryptionStatus> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{BlobSha, Change, CommitId, CommitInfo, FileAtCommit};

    const SECRET: &str = "distinctive note text 5c1e";

    #[test]
    fn debug_of_file_at_commit_hides_content() {
        let f = FileAtCommit {
            content: format!("# Title\n\n{SECRET}\n"),
            sha: BlobSha::of("x"),
        };
        let d = format!("{f:?}");
        assert!(!d.contains(SECRET), "{d}");
        assert!(d.contains(BlobSha::of("x").as_str()), "{d}");
        assert!(d.contains(&f.content.len().to_string()), "{d}");
    }

    #[test]
    fn debug_of_commit_info_hides_the_message() {
        let c = CommitInfo {
            id: CommitId::new("a".repeat(40)),
            date: "2026-12-14T08:15:00Z".to_owned(),
            message: format!("kb write notes/a.md\n\nReason: {SECRET}\n"),
        };
        let d = format!("{c:?}");
        assert!(!d.contains(SECRET), "{d}");
        assert!(d.contains("2026-12-14T08:15:00Z"), "{d}");
        assert!(d.contains(&c.message.len().to_string()), "{d}");
    }

    #[test]
    fn debug_of_change_hides_content() {
        let put = Change::Put {
            path: "notes/a.md".to_owned(),
            content: SECRET.to_owned(),
        };
        let d = format!("{put:?}");
        assert!(!d.contains(SECRET), "{d}");
        assert!(d.contains("notes/a.md"), "{d}");
        let del = Change::Delete {
            path: "notes/b.md".to_owned(),
        };
        assert!(format!("{del:?}").contains("notes/b.md"));
    }

    // Reference values from `git hash-object --stdin`.
    #[test]
    fn blob_sha_matches_git() {
        assert_eq!(
            BlobSha::of("").as_str(),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
        assert_eq!(
            BlobSha::of("hello\n").as_str(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
        assert_eq!(
            BlobSha::of("# Title\n\n## Decisions\n").as_str(),
            "e35127d764d33943f08808954630502e48f08564"
        );
    }
}
