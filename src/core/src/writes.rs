//! The four write operations: append, edit, write and move.
//!
//! Each one resolves the head commit, reads what it needs at that commit,
//! applies its guards, and commits through [`crate::commit`] with that head as
//! the expected parent. When another commit lands in between, the storage
//! refuses and the operation returns [`WriteError::BranchMoved`].
//!
//! Every path goes through [`NotePath::parse`]. Append, edit and write refuse
//! a path inside an `archive` folder. Move may go into or out of one.
//! A file in the top level `logs` folder is a run log: only append may
//! change it, its path must be `logs/<name>/YYYY-MM.md`, and append creates
//! a missing month file with a fixed title and the heading [`LOG_HEADING`].
//! Append into a log names only that heading, and its text holds no
//! heading line, so the heading can never appear twice.
//! Edit, write and move refuse any path in `logs`, as source or
//! destination.
//! Content holding a carriage return is refused wherever the guards look at
//! it, so a file never mixes line endings.

use crate::commit::{self, Action, CommitContext, ContextField};
use crate::limits::{self, Limits, LimitsError};
use crate::markdown;
use crate::path::{NotePath, PathRule};
use crate::storage::{BlobSha, Change, CommitId, Storage, StorageError};
use std::fmt;

/// Where a carriage return was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrIn {
    /// In the file as stored.
    File,
    /// In the text to append.
    Text,
    /// In the content to write.
    Content,
    /// In the passage to replace.
    Passage,
    /// In the replacement.
    Replacement,
}

impl fmt::Display for CrIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CrIn::File => "the file",
            CrIn::Text => "the text",
            CrIn::Content => "the content",
            CrIn::Passage => "the passage",
            CrIn::Replacement => "the replacement",
        })
    }
}

/// A refused or failed write. Messages never quote note content, except the
/// list of existing headings when a heading is missing. The `Debug` output
/// gives only the number of those headings, so a log line made with `{:?}`
/// never holds note text.
#[derive(Clone, PartialEq, Eq)]
pub enum WriteError {
    /// A path broke the path rule.
    InvalidPath(PathRule),
    /// Append, edit and write refuse a path inside an archive folder.
    Archive,
    /// A path in the logs folder is not `logs/<name>/YYYY-MM.md`.
    LogPath,
    /// Only append may change a file in the logs folder.
    LogAppendOnly,
    /// Text appended to a log holds a heading line. A second heading could
    /// repeat "## Entries" and lock the log, so log text holds none.
    LogHeadingInText,
    /// The file to append to or edit does not exist.
    NotFound,
    /// A file in a proposals folder is changed only by kb_propose, and by
    /// kb_edit for its status line.
    ProposalsByToolOnly,
    /// An edit in a proposals file changed more than one status line from
    /// proposed to accepted with a commit id or to rejected.
    ProposalStatusOnly,
    /// The fact of a proposal holds a heading line.
    ProposalHeadingInText,
    /// The fact of a proposal holds a line that is only the word Now.
    ProposalNow,
    /// The fact of a proposal holds a control character other than a line
    /// feed, a line or paragraph separator, or a format character.
    ProposalFactCharacter,
    /// The source of a proposal is empty, too long, or not one line of
    /// plain text.
    ProposalSource,
    /// The target of a proposal is not a note path the caller may write,
    /// or lies in archive/, logs/ or a proposals folder.
    ProposalTarget,
    /// The day a fact was stated, or today, is not a real YYYY-MM-DD day,
    /// or the fact was stated after today.
    ProposalDate,
    /// The caller's folder is not one segment the path rule accepts.
    ProposalFolder,
    /// No heading matches. Lists the headings the file has.
    HeadingMissing {
        /// Every heading of the file, in order.
        existing: Vec<String>,
    },
    /// The heading appears more than once.
    HeadingRepeated {
        /// How many times.
        count: usize,
    },
    /// The text to append is empty or only whitespace.
    EmptyText,
    /// The passage to replace is not in the file.
    PassageMissing,
    /// The passage appears more than once, overlaps counted.
    PassageRepeated {
        /// How many times.
        count: usize,
    },
    /// The passage to replace is empty.
    EmptyPassage,
    /// The file's blob sha is not the expected one.
    StaleSha,
    /// Replacing an existing file needs its expected sha.
    ShaRequired,
    /// The new content is under half the old length.
    Shrink {
        /// Old length in bytes.
        old_bytes: usize,
        /// New length in bytes.
        new_bytes: usize,
    },
    /// A carriage return was found.
    CarriageReturn(CrIn),
    /// The result is above the size limit for the file and the write does
    /// not make the file smaller.
    TooLarge {
        /// New length in bytes.
        new_bytes: usize,
        /// The limit in bytes.
        limit: usize,
    },
    /// The settings file `.kb/limits.toml` is malformed. Every write that
    /// checks a size is refused until it is fixed.
    LimitsInvalid(LimitsError),
    /// kb_append was asked to add to the section named Now, which is
    /// replaced, never appended to.
    NowIsReplaced,
    /// The new section text would change the outline of the file: it holds
    /// a heading of the same or a higher level than the section, or it
    /// opens a block that hides a heading after it.
    OutlineChange,
    /// The move destination exists.
    DestinationExists,
    /// The move source does not exist, is empty or holds only whitespace.
    SourceEmpty,
    /// A commit context field is empty.
    MissingContext(ContextField),
    /// A commit context field holds a control character, a line or
    /// paragraph separator, or a format character.
    ContextControlChar(ContextField),
    /// A commit context field is longer than
    /// [`MAX_CONTEXT_BYTES`](crate::commit::MAX_CONTEXT_BYTES).
    ContextTooLong(ContextField),
    /// The branch moved between the read and the commit. Nothing was
    /// written.
    BranchMoved,
    /// The storage failed.
    Storage(StorageError),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::InvalidPath(rule) => write!(f, "path refused: {rule}"),
            WriteError::Archive => {
                f.write_str("files in an archive folder can only be moved, not changed")
            }
            WriteError::LogPath => f.write_str(
                "a log must be logs/<name>/YYYY-MM.md, with <name> one lowercase word and a month from 01 to 12",
            ),
            WriteError::LogAppendOnly => {
                f.write_str("files under logs/ are changed only by kb_append")
            }
            WriteError::LogHeadingInText => {
                f.write_str("text appended to a log must not hold a heading line")
            }
            WriteError::NotFound => f.write_str("the file does not exist"),
            WriteError::ProposalsByToolOnly => f.write_str(
                "files under users/<login>/proposals/ are written only by kb_propose; kb_edit may change one status line",
            ),
            WriteError::ProposalStatusOnly => f.write_str(
                "in a proposals file kb_edit changes one line only: status: proposed to status: accepted <full commit id> or status: rejected",
            ),
            WriteError::ProposalHeadingInText => {
                f.write_str("the fact must not hold a heading line")
            }
            WriteError::ProposalNow => {
                f.write_str("the fact must not hold a line that is only the word Now")
            }
            WriteError::ProposalFactCharacter => f.write_str(
                "the fact must be plain text: no control character other than a line feed, no line or paragraph separator, no format character",
            ),
            WriteError::ProposalSource => f.write_str(
                "the source must be one line of plain text, 1 to 300 bytes: the conversation or the file the fact came from",
            ),
            WriteError::ProposalTarget => f.write_str(
                "the target must be a note path you may write, outside archive/, logs/ and proposals folders",
            ),
            WriteError::ProposalDate => f.write_str(
                "stated must be a day as YYYY-MM-DD, not after today, and the server must know today",
            ),
            WriteError::ProposalFolder => f.write_str("the caller's folder is not usable"),
            WriteError::HeadingMissing { existing } if existing.is_empty() => {
                f.write_str("heading not found; the file has no headings")
            }
            WriteError::HeadingMissing { existing } => {
                write!(
                    f,
                    "heading not found; the file has: {}",
                    existing.join(" | ")
                )
            }
            WriteError::HeadingRepeated { count } => {
                write!(f, "the heading appears {count} times; it must appear once")
            }
            WriteError::EmptyText => f.write_str("the text to append is empty"),
            WriteError::PassageMissing => f.write_str("the passage was found 0 times"),
            WriteError::PassageRepeated { count } => {
                write!(
                    f,
                    "the passage was found {count} times; it must appear once"
                )
            }
            WriteError::EmptyPassage => f.write_str("the passage to replace is empty"),
            WriteError::StaleSha => {
                f.write_str("the file changed since it was read; read it again")
            }
            WriteError::ShaRequired => {
                f.write_str("the file exists; replacing it needs its expected sha")
            }
            WriteError::Shrink {
                old_bytes,
                new_bytes,
            } => write!(
                f,
                "the new content ({new_bytes} bytes) is under half the old ({old_bytes} bytes); set allow_shrink to replace it"
            ),
            WriteError::CarriageReturn(place) => {
                write!(f, "{place} holds Windows line endings; only LF is accepted")
            }
            WriteError::TooLarge { new_bytes, limit } => write!(
                f,
                "the result ({new_bytes} bytes) is above the limit of {limit} bytes for this file; split the note: put a section in a new note with kb_write (or kb_move a note out), shorten this one, then route the new note in a router"
            ),
            WriteError::LimitsInvalid(e) => write!(f, "writes are refused: {e}"),
            WriteError::NowIsReplaced => f.write_str(
                "the section Now is replaced, never appended to; use kb_replace_section",
            ),
            WriteError::OutlineChange => f.write_str(
                "the text would change the outline of the file: it holds a heading of the same or a higher level than the section, or an unclosed code fence; use lower level headings only",
            ),
            WriteError::DestinationExists => f.write_str("the destination exists"),
            WriteError::SourceEmpty => f.write_str("the source is missing or empty"),
            WriteError::MissingContext(field) => write!(f, "the commit {field} is empty"),
            WriteError::ContextControlChar(field) => write!(
                f,
                "the commit {field} must be one line of plain text, with no control or format character"
            ),
            WriteError::ContextTooLong(field) => write!(
                f,
                "the commit {field} is longer than {} bytes",
                crate::commit::MAX_CONTEXT_BYTES
            ),
            WriteError::BranchMoved => {
                f.write_str("another change landed first; nothing was written; read again")
            }
            WriteError::Storage(e) => write!(f, "{e}"),
        }
    }
}

impl fmt::Debug for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::InvalidPath(rule) => f.debug_tuple("InvalidPath").field(rule).finish(),
            WriteError::Archive => f.write_str("Archive"),
            WriteError::LogPath => f.write_str("LogPath"),
            WriteError::LogAppendOnly => f.write_str("LogAppendOnly"),
            WriteError::LogHeadingInText => f.write_str("LogHeadingInText"),
            WriteError::NotFound => f.write_str("NotFound"),
            WriteError::ProposalsByToolOnly => f.write_str("ProposalsByToolOnly"),
            WriteError::ProposalStatusOnly => f.write_str("ProposalStatusOnly"),
            WriteError::ProposalHeadingInText => f.write_str("ProposalHeadingInText"),
            WriteError::ProposalNow => f.write_str("ProposalNow"),
            WriteError::ProposalFactCharacter => f.write_str("ProposalFactCharacter"),
            WriteError::ProposalSource => f.write_str("ProposalSource"),
            WriteError::ProposalTarget => f.write_str("ProposalTarget"),
            WriteError::ProposalDate => f.write_str("ProposalDate"),
            WriteError::ProposalFolder => f.write_str("ProposalFolder"),
            WriteError::HeadingMissing { existing } => {
                let mut d = f.debug_struct("HeadingMissing");
                d.field("headings", &existing.len());
                if cfg!(feature = "break_debug_redaction") {
                    d.field("existing", existing);
                }
                d.finish()
            }
            WriteError::HeadingRepeated { count } => f
                .debug_struct("HeadingRepeated")
                .field("count", count)
                .finish(),
            WriteError::EmptyText => f.write_str("EmptyText"),
            WriteError::PassageMissing => f.write_str("PassageMissing"),
            WriteError::PassageRepeated { count } => f
                .debug_struct("PassageRepeated")
                .field("count", count)
                .finish(),
            WriteError::EmptyPassage => f.write_str("EmptyPassage"),
            WriteError::StaleSha => f.write_str("StaleSha"),
            WriteError::ShaRequired => f.write_str("ShaRequired"),
            WriteError::Shrink {
                old_bytes,
                new_bytes,
            } => f
                .debug_struct("Shrink")
                .field("old_bytes", old_bytes)
                .field("new_bytes", new_bytes)
                .finish(),
            WriteError::CarriageReturn(place) => {
                f.debug_tuple("CarriageReturn").field(place).finish()
            }
            WriteError::TooLarge { new_bytes, limit } => f
                .debug_struct("TooLarge")
                .field("new_bytes", new_bytes)
                .field("limit", limit)
                .finish(),
            WriteError::LimitsInvalid(e) => f.debug_tuple("LimitsInvalid").field(e).finish(),
            WriteError::NowIsReplaced => f.write_str("NowIsReplaced"),
            WriteError::OutlineChange => f.write_str("OutlineChange"),
            WriteError::DestinationExists => f.write_str("DestinationExists"),
            WriteError::SourceEmpty => f.write_str("SourceEmpty"),
            WriteError::MissingContext(field) => {
                f.debug_tuple("MissingContext").field(field).finish()
            }
            WriteError::ContextControlChar(field) => {
                f.debug_tuple("ContextControlChar").field(field).finish()
            }
            WriteError::ContextTooLong(field) => {
                f.debug_tuple("ContextTooLong").field(field).finish()
            }
            WriteError::BranchMoved => f.write_str("BranchMoved"),
            WriteError::Storage(e) => f.debug_tuple("Storage").field(e).finish(),
        }
    }
}

impl std::error::Error for WriteError {}

impl From<StorageError> for WriteError {
    fn from(e: StorageError) -> Self {
        match e {
            StorageError::BranchMoved => WriteError::BranchMoved,
            other => WriteError::Storage(other),
        }
    }
}

/// What a successful write produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteOutcome {
    /// The new commit.
    pub commit: CommitId,
    /// The file written: the path, or the destination of a move.
    pub path: String,
    /// The git blob sha of that file at the new commit.
    pub sha: BlobSha,
}

/// Adds text at the end of a named section. Its `Debug` output shows the
/// path and lengths only.
#[derive(Clone, Copy)]
pub struct AppendRequest<'a> {
    /// The file.
    pub path: &'a str,
    /// The whole heading line, for example `## Decisions`.
    pub heading: &'a str,
    /// The text. It goes on the line after the last non blank line of the
    /// section. Start it with an empty line to begin a new paragraph.
    pub text: &'a str,
}

/// Replaces one exact passage. Its `Debug` output shows the path, the sha
/// and lengths only.
#[derive(Clone, Copy)]
pub struct EditRequest<'a> {
    /// The file.
    pub path: &'a str,
    /// The blob sha the caller read. Required.
    pub expect_sha: &'a str,
    /// The passage to replace. It must appear exactly once.
    pub passage: &'a str,
    /// What replaces it.
    pub replacement: &'a str,
}

/// Creates or replaces a whole file. Its `Debug` output shows the path,
/// the sha and the length only.
#[derive(Clone, Copy)]
pub struct WriteRequest<'a> {
    /// The file.
    pub path: &'a str,
    /// The whole new content.
    pub content: &'a str,
    /// The blob sha the caller read. Required when the file exists. When it
    /// is given and the file does not exist, the write is refused as stale.
    pub expect_sha: Option<&'a str>,
    /// Allows a result under half the old length.
    pub allow_shrink: bool,
}

/// Replaces the body of one section, keeping its heading line. Its `Debug`
/// output shows the path, the sha and lengths only.
#[derive(Clone, Copy)]
pub struct ReplaceSectionRequest<'a> {
    /// The file.
    pub path: &'a str,
    /// The whole heading line of the section, for example `## Now`.
    pub heading: &'a str,
    /// The new body of the section. Leading and trailing blank lines are
    /// dropped; one blank line goes after the heading.
    pub text: &'a str,
    /// The blob sha the caller read. Required.
    pub expect_sha: &'a str,
    /// Allows a result under half the old length of the file.
    pub allow_shrink: bool,
}

/// Renames a file in one commit.
#[derive(Clone, Copy, Debug)]
pub struct MoveRequest<'a> {
    /// The file to move.
    pub from: &'a str,
    /// The new path. It must not exist.
    pub to: &'a str,
}

/// Adds a note text field to a `Debug` struct: its length, and the text
/// itself only when a break_ feature removes the redaction.
fn text_field(d: &mut fmt::DebugStruct<'_, '_>, name: &str, text: &str) {
    if cfg!(feature = "break_debug_redaction") {
        d.field(name, &text);
    } else {
        d.field(name, &format_args!("{} bytes", text.len()));
    }
}

impl fmt::Debug for AppendRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("AppendRequest");
        d.field("path", &self.path);
        text_field(&mut d, "heading", self.heading);
        text_field(&mut d, "text", self.text);
        d.finish()
    }
}

impl fmt::Debug for EditRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("EditRequest");
        d.field("path", &self.path)
            .field("expect_sha", &self.expect_sha);
        text_field(&mut d, "passage", self.passage);
        text_field(&mut d, "replacement", self.replacement);
        d.finish()
    }
}

impl fmt::Debug for ReplaceSectionRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("ReplaceSectionRequest");
        d.field("path", &self.path)
            .field("expect_sha", &self.expect_sha);
        text_field(&mut d, "heading", self.heading);
        text_field(&mut d, "text", self.text);
        d.finish()
    }
}

impl fmt::Debug for WriteRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("WriteRequest");
        d.field("path", &self.path);
        text_field(&mut d, "content", self.content);
        d.field("expect_sha", &self.expect_sha)
            .field("allow_shrink", &self.allow_shrink);
        d.finish()
    }
}

pub(crate) fn note_path(path: &str, check_off: bool) -> Result<NotePath, WriteError> {
    match NotePath::parse(path) {
        Ok(p) => Ok(p),
        // Only taken when a break_ feature removes this path check.
        Err(_) if check_off => Ok(NotePath::unchecked(path)),
        Err(rule) => Err(WriteError::InvalidPath(rule)),
    }
}

/// The heading every log month file holds. Append into a log names it.
pub const LOG_HEADING: &str = "## Entries";

/// The content of a new log month file for the log `name`.
pub fn new_log_file(name: &str) -> String {
    format!("# {name} log\n\n{LOG_HEADING}\n")
}

/// True when `line` is an ATX heading: up to three spaces, one to six
/// `#`, then a space, a tab or the end of the line.
pub(crate) fn is_atx_heading(line: &str) -> bool {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return false;
    }
    let hashes = t.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&hashes) && (t.len() == hashes || t[hashes..].starts_with([' ', '\t']))
}

/// Refuses a path in the logs folder for every write but append. Any new
/// write tool calls it too.
pub(crate) fn refuse_logs(path: &NotePath, check_off: bool) -> Result<(), WriteError> {
    if path.is_in_logs() && !check_off {
        return Err(WriteError::LogAppendOnly);
    }
    Ok(())
}

/// Refuses a path in a proposals folder for append, replace section,
/// write and move. kb_propose writes there; kb_edit changes a status
/// line only ([`refuse_proposal_edit`]). Any new write tool calls it too.
pub(crate) fn refuse_proposals(path: &NotePath, check_off: bool) -> Result<(), WriteError> {
    if path.is_in_proposals() && !check_off {
        return Err(WriteError::ProposalsByToolOnly);
    }
    Ok(())
}

/// The status line of a proposal waiting for the owner.
pub const STATUS_PROPOSED: &str = "  status: proposed";

/// True when `line` is a status the owner set: rejected, or accepted with
/// a full commit id (40 or 64 lowercase hex digits).
fn is_final_status(line: &str) -> bool {
    if line == "  status: rejected" {
        return true;
    }
    let Some(id) = line.strip_prefix("  status: accepted ") else {
        return false;
    };
    matches!(id.len(), 40 | 64)
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Refuses an edit of a proposals file unless it changes exactly one line,
/// from [`STATUS_PROPOSED`] to a final status. So an entry is never
/// deleted or reworded, and a decision is never taken back.
fn refuse_proposal_edit(old: &str, new: &str) -> Result<(), WriteError> {
    if cfg!(feature = "break_proposal_edit") {
        return Ok(());
    }
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let changed: Vec<usize> = (0..a.len().min(b.len()))
        .filter(|i| a[*i] != b[*i])
        .collect();
    let one = a.len() == b.len() && changed.len() == 1;
    let status_ok = changed.first().is_some_and(|i| {
        (a[*i] == STATUS_PROPOSED || cfg!(feature = "break_proposal_status_from"))
            && (is_final_status(b[*i]) || cfg!(feature = "break_proposal_status_to"))
    });
    if one && status_ok {
        Ok(())
    } else {
        Err(WriteError::ProposalStatusOnly)
    }
}

pub(crate) fn refuse_cr(s: &str, place: CrIn, check_off: bool) -> Result<(), WriteError> {
    if s.contains('\r') && !check_off {
        return Err(WriteError::CarriageReturn(place));
    }
    Ok(())
}

/// Counts occurrences of `needle` in `hay`, overlapping ones included, and
/// returns the byte offset of the first.
fn occurrences(hay: &str, needle: &str) -> (usize, Option<usize>) {
    if needle.is_empty() {
        return (hay.chars().count() + 1, Some(0));
    }
    let step = needle.chars().next().map_or(1, char::len_utf8);
    let mut count = 0;
    let mut first = None;
    let mut from = 0;
    while let Some(p) = hay[from..].find(needle) {
        count += 1;
        first.get_or_insert(from + p);
        from += p + step;
    }
    (count, first)
}

/// Reads the size limits at `head`. A missing file gives the defaults; a
/// malformed one refuses the write.
async fn limits_at<S: Storage>(store: &S, head: &CommitId) -> Result<Limits, WriteError> {
    match store.read(head, limits::LIMITS_PATH).await? {
        None => Ok(Limits::default()),
        Some(f) => match limits::parse(&f.content) {
            Ok(l) => Ok(l),
            Err(_) if cfg!(feature = "break_limits_fail_closed") => Ok(Limits::default()),
            Err(e) => Err(WriteError::LimitsInvalid(e)),
        },
    }
}

/// Refuses a result above the limit for `path`, unless the write makes the
/// file smaller. Sizes are bytes of plaintext: the content before any
/// encryption, the same bytes the shrink guard measures. `old_bytes` is
/// `None` for a new file.
pub(crate) async fn refuse_too_large<S: Storage>(
    store: &S,
    head: &CommitId,
    path: &NotePath,
    old_bytes: Option<usize>,
    new_bytes: usize,
    off: bool,
) -> Result<(), WriteError> {
    let limit = limits_at(store, head).await?.max_for(path.as_str());
    let smaller =
        old_bytes.is_some_and(|old| new_bytes < old) && !cfg!(feature = "break_size_smaller_only");
    if new_bytes > limit && !smaller && !off {
        return Err(WriteError::TooLarge { new_bytes, limit });
    }
    Ok(())
}

/// The title of the section that holds what is true today. kb_append
/// refuses it; kb_replace_section replaces it.
pub const NOW: &str = "Now";

/// Adds text at the end of a named section.
pub async fn append<S: Storage>(
    store: &S,
    ctx: &CommitContext,
    req: AppendRequest<'_>,
) -> Result<WriteOutcome, WriteError> {
    let path = note_path(req.path, cfg!(feature = "break_append_path"))?;
    if path.is_in_archive() && !cfg!(feature = "break_append_archive") {
        return Err(WriteError::Archive);
    }
    refuse_proposals(&path, cfg!(feature = "break_proposals_append"))?;
    let log = if path.is_in_logs() {
        match path.log_name() {
            Some(name) => Some(name.to_owned()),
            None if !cfg!(feature = "break_log_name") => return Err(WriteError::LogPath),
            None => Some("log".to_owned()),
        }
    } else {
        None
    };
    refuse_cr(
        req.text,
        CrIn::Text,
        cfg!(feature = "break_append_crlf_text"),
    )?;
    let text = req.text.trim_end();
    if text.trim().is_empty() && !cfg!(feature = "break_append_empty_text") {
        return Err(WriteError::EmptyText);
    }
    if markdown::title(req.heading).eq_ignore_ascii_case(NOW) && !cfg!(feature = "break_append_now")
    {
        return Err(WriteError::NowIsReplaced);
    }
    let head = store.head().await?;
    let file = match (store.read(&head, path.as_str()).await?, &log) {
        (Some(f), _) => f.content,
        (None, Some(name)) if !cfg!(feature = "break_log_create") => new_log_file(name),
        (None, Some(_)) => return Err(WriteError::NotFound),
        (None, None) => return Err(WriteError::NotFound),
    };
    refuse_cr(&file, CrIn::File, cfg!(feature = "break_append_crlf_file"))?;

    let body = file.strip_suffix('\n').unwrap_or(&file);
    let lines: Vec<&str> = body.split('\n').collect();
    let headings = markdown::headings(&lines);
    let wanted = req.heading.trim();
    if log.is_some() {
        if text.split('\n').any(is_atx_heading) && !cfg!(feature = "break_log_heading_text") {
            return Err(WriteError::LogHeadingInText);
        }
        if wanted != LOG_HEADING && !cfg!(feature = "break_log_target_heading") {
            return Err(WriteError::HeadingMissing {
                existing: vec![LOG_HEADING.to_owned()],
            });
        }
    }
    let found: Vec<&markdown::Heading> = headings.iter().filter(|h| h.text == wanted).collect();
    let target = match found.as_slice() {
        [] if !cfg!(feature = "break_append_missing_heading") => {
            return Err(WriteError::HeadingMissing {
                existing: headings.iter().map(|h| h.text.clone()).collect(),
            });
        }
        [] => None,
        [one] => Some(*one),
        many if !cfg!(feature = "break_append_repeated_heading") => {
            return Err(WriteError::HeadingRepeated { count: many.len() });
        }
        many => Some(many[0]),
    };

    let (start, end) = match target {
        Some(h) => {
            let end = headings
                .iter()
                .find(|n| n.line > h.line && n.level <= h.level)
                .map_or(lines.len(), |n| n.line);
            (h.line, end)
        }
        None => (lines.len().saturating_sub(1), lines.len()),
    };
    let mut insert = end;
    while insert > start + 1 && lines[insert - 1].trim().is_empty() {
        insert -= 1;
    }
    let mut out: Vec<&str> = Vec::with_capacity(lines.len() + 4);
    out.extend_from_slice(&lines[..insert]);
    if insert == start + 1 && target.is_some() {
        out.push("");
    }
    out.extend(text.split('\n'));
    if insert == end && end < lines.len() {
        out.push("");
    }
    out.extend_from_slice(&lines[insert..]);
    let content = out.join("\n") + "\n";
    refuse_too_large(
        store,
        &head,
        &path,
        Some(file.len()),
        content.len(),
        cfg!(feature = "break_append_size"),
    )
    .await?;

    let sha = BlobSha::of(&content);
    let changes = vec![Change::Put {
        path: path.as_str().to_owned(),
        content,
    }];
    let commit = commit::commit(store, &head, Action::Append(path.as_str()), changes, ctx).await?;
    Ok(WriteOutcome {
        commit,
        path: path.as_str().to_owned(),
        sha,
    })
}

/// Replaces one exact passage.
pub async fn edit<S: Storage>(
    store: &S,
    ctx: &CommitContext,
    req: EditRequest<'_>,
) -> Result<WriteOutcome, WriteError> {
    let path = note_path(req.path, cfg!(feature = "break_edit_path"))?;
    if path.is_in_archive() && !cfg!(feature = "break_edit_archive") {
        return Err(WriteError::Archive);
    }
    refuse_logs(&path, cfg!(feature = "break_log_edit"))?;
    refuse_cr(
        req.passage,
        CrIn::Passage,
        cfg!(feature = "break_edit_crlf_passage"),
    )?;
    refuse_cr(
        req.replacement,
        CrIn::Replacement,
        cfg!(feature = "break_edit_crlf_replacement"),
    )?;
    if req.passage.is_empty() && !cfg!(feature = "break_edit_empty_passage") {
        return Err(WriteError::EmptyPassage);
    }
    let head = store.head().await?;
    let file = store
        .read(&head, path.as_str())
        .await?
        .ok_or(WriteError::NotFound)?;
    if file.sha.as_str() != req.expect_sha && !cfg!(feature = "break_edit_stale_sha") {
        return Err(WriteError::StaleSha);
    }
    refuse_cr(
        &file.content,
        CrIn::File,
        cfg!(feature = "break_edit_crlf_file"),
    )?;
    let (count, first) = occurrences(&file.content, req.passage);
    let at = match (count, first) {
        (0, _) if !cfg!(feature = "break_edit_missing_passage") => {
            return Err(WriteError::PassageMissing);
        }
        (1, Some(at)) => Some(at),
        (n, _) if n > 1 && !cfg!(feature = "break_edit_repeated_passage") => {
            return Err(WriteError::PassageRepeated { count: n });
        }
        (_, at) => at,
    };
    let content = match at {
        Some(at) => format!(
            "{}{}{}",
            &file.content[..at],
            req.replacement,
            &file.content[at + req.passage.len()..]
        ),
        None => file.content.clone(),
    };
    if path.is_in_proposals() {
        refuse_proposal_edit(&file.content, &content)?;
    }
    refuse_too_large(
        store,
        &head,
        &path,
        Some(file.content.len()),
        content.len(),
        cfg!(feature = "break_edit_size"),
    )
    .await?;

    let sha = BlobSha::of(&content);
    let changes = vec![Change::Put {
        path: path.as_str().to_owned(),
        content,
    }];
    let commit = commit::commit(store, &head, Action::Edit(path.as_str()), changes, ctx).await?;
    Ok(WriteOutcome {
        commit,
        path: path.as_str().to_owned(),
        sha,
    })
}

/// Replaces the body of one section, keeping its heading line. The
/// section runs to the next heading of the same or a higher level, so its
/// lower level headings are part of the body and are replaced too.
pub async fn replace_section<S: Storage>(
    store: &S,
    ctx: &CommitContext,
    req: ReplaceSectionRequest<'_>,
) -> Result<WriteOutcome, WriteError> {
    let path = note_path(req.path, cfg!(feature = "break_replace_path"))?;
    refuse_logs(&path, cfg!(feature = "break_log_replace_section"))?;
    refuse_proposals(&path, cfg!(feature = "break_proposals_replace_section"))?;
    if path.is_in_archive() && !cfg!(feature = "break_replace_archive") {
        return Err(WriteError::Archive);
    }
    refuse_cr(
        req.text,
        CrIn::Text,
        cfg!(feature = "break_replace_crlf_text"),
    )?;
    let head = store.head().await?;
    let file = store
        .read(&head, path.as_str())
        .await?
        .ok_or(WriteError::NotFound)?;
    if file.sha.as_str() != req.expect_sha && !cfg!(feature = "break_replace_stale_sha") {
        return Err(WriteError::StaleSha);
    }
    refuse_cr(
        &file.content,
        CrIn::File,
        cfg!(feature = "break_replace_crlf_file"),
    )?;
    let lines = markdown::lines_of(&file.content);
    let headings = markdown::headings(&lines);
    let target = match markdown::find(&headings, req.heading) {
        markdown::Found::One(h) => h,
        markdown::Found::Missing if !cfg!(feature = "break_replace_missing_heading") => {
            return Err(WriteError::HeadingMissing {
                existing: headings.iter().map(|h| h.text.clone()).collect(),
            });
        }
        markdown::Found::Missing => {
            // Only taken when a break_ feature removes the check: the text
            // lands at the end of the file.
            let content = format!("{}{}\n", file.content, req.text.trim_end());
            return commit_put(store, &head, &path, content, ctx).await;
        }
        markdown::Found::Repeated(count, _)
            if !cfg!(feature = "break_replace_repeated_heading") =>
        {
            return Err(WriteError::HeadingRepeated { count });
        }
        markdown::Found::Repeated(_, first) => first,
    };
    let start = target.line;
    let end = markdown::section_end(&headings, target, lines.len());
    let body = req.text.trim_end().trim_start_matches(['\n', ' ', '\t']);
    let body = if body.is_empty() {
        ""
    } else {
        // Keep the indent of the first line; drop only leading blank lines.
        let lead = req.text.len() - req.text.trim_start_matches(['\n', ' ', '\t']).len();
        let from = req.text[..lead].rfind('\n').map_or(0, |i| i + 1);
        req.text[from..].trim_end()
    };
    let mut out: Vec<&str> = Vec::with_capacity(lines.len() + 4);
    out.extend_from_slice(&lines[..=start]);
    if !body.is_empty() {
        out.push("");
        out.extend(body.split('\n'));
    }
    if end < lines.len() {
        out.push("");
    }
    let rest_new = out.len();
    out.extend_from_slice(&lines[end..]);
    let content = out.join("\n") + "\n";

    if !body.is_empty()
        && markdown::leaves_fence_open(&body.split('\n').collect::<Vec<_>>())
        && !cfg!(feature = "break_replace_fence")
    {
        return Err(WriteError::OutlineChange);
    }
    let new_lines = markdown::lines_of(&content);
    let new_headings = markdown::headings(&new_lines);
    let level_ok = inner_levels_ok(&new_headings, target, rest_new)
        || cfg!(feature = "break_replace_outline_level");
    let rest_ok = same_outside(&headings, &new_headings, target.line, end, rest_new)
        || cfg!(feature = "break_replace_outline_compare");
    if !level_ok || !rest_ok {
        return Err(WriteError::OutlineChange);
    }
    let (new_bytes, old_bytes) = (content.len(), file.content.len());
    if new_bytes * 2 < old_bytes && !req.allow_shrink && !cfg!(feature = "break_replace_shrink") {
        return Err(WriteError::Shrink {
            old_bytes,
            new_bytes,
        });
    }
    refuse_too_large(
        store,
        &head,
        &path,
        Some(old_bytes),
        new_bytes,
        cfg!(feature = "break_replace_size"),
    )
    .await?;
    commit_put(store, &head, &path, content, ctx).await
}

/// True when every heading inside the new body is of a lower level than
/// the section. `rest_new` is the line where the old text after the section
/// now starts. The lines between the end of the body and `rest_new` hold
/// only the one blank line added before the next heading, so no heading can
/// stand there and the body needs no bound of its own.
fn inner_levels_ok(new: &[markdown::Heading], target: &markdown::Heading, rest_new: usize) -> bool {
    new.iter()
        .filter(|h| h.line > target.line && h.line < rest_new)
        .all(|h| h.level > target.level)
}

/// True when the headings before the section and after it are the same
/// before and after the replacement. `end` is the old first line after the
/// section, `rest_new` the new one.
fn same_outside(
    old: &[markdown::Heading],
    new: &[markdown::Heading],
    start: usize,
    end: usize,
    rest_new: usize,
) -> bool {
    let before = |hs: &[markdown::Heading]| -> Vec<(usize, usize, String)> {
        hs.iter()
            .filter(|h| h.line <= start)
            .map(|h| (h.line, h.level, h.text.clone()))
            .collect()
    };
    let after = |hs: &[markdown::Heading], from: usize| -> Vec<(usize, usize, String)> {
        hs.iter()
            .filter(|h| h.line >= from)
            .map(|h| (h.line - from, h.level, h.text.clone()))
            .collect()
    };
    before(old) == before(new) && after(old, end) == after(new, rest_new)
}

/// Commits one file through the one commit function.
async fn commit_put<S: Storage>(
    store: &S,
    head: &CommitId,
    path: &NotePath,
    content: String,
    ctx: &CommitContext,
) -> Result<WriteOutcome, WriteError> {
    let sha = BlobSha::of(&content);
    let changes = vec![Change::Put {
        path: path.as_str().to_owned(),
        content,
    }];
    let action = Action::ReplaceSection(path.as_str());
    let commit = commit::commit(store, head, action, changes, ctx).await?;
    Ok(WriteOutcome {
        commit,
        path: path.as_str().to_owned(),
        sha,
    })
}

/// Creates or replaces a whole file.
pub async fn write<S: Storage>(
    store: &S,
    ctx: &CommitContext,
    req: WriteRequest<'_>,
) -> Result<WriteOutcome, WriteError> {
    let path = note_path(req.path, cfg!(feature = "break_write_path"))?;
    if path.is_in_archive() && !cfg!(feature = "break_write_archive") {
        return Err(WriteError::Archive);
    }
    refuse_logs(&path, cfg!(feature = "break_log_write"))?;
    refuse_proposals(&path, cfg!(feature = "break_proposals_write"))?;
    refuse_cr(
        req.content,
        CrIn::Content,
        cfg!(feature = "break_write_crlf"),
    )?;
    let head = store.head().await?;
    let current = store.read(&head, path.as_str()).await?;
    match (&current, req.expect_sha) {
        (Some(_), None) if !cfg!(feature = "break_write_requires_sha") => {
            return Err(WriteError::ShaRequired);
        }
        (Some(file), Some(expect))
            if file.sha.as_str() != expect && !cfg!(feature = "break_write_stale_sha") =>
        {
            return Err(WriteError::StaleSha);
        }
        (None, Some(_)) if !cfg!(feature = "break_write_sha_for_absent") => {
            return Err(WriteError::StaleSha);
        }
        _ => {}
    }
    if let Some(file) = &current {
        let old_bytes = file.content.len();
        let new_bytes = req.content.len();
        if new_bytes * 2 < old_bytes && !req.allow_shrink && !cfg!(feature = "break_write_shrink") {
            return Err(WriteError::Shrink {
                old_bytes,
                new_bytes,
            });
        }
    }

    refuse_too_large(
        store,
        &head,
        &path,
        current.as_ref().map(|f| f.content.len()),
        req.content.len(),
        cfg!(feature = "break_write_size"),
    )
    .await?;

    let sha = BlobSha::of(req.content);
    let changes = vec![Change::Put {
        path: path.as_str().to_owned(),
        content: req.content.to_owned(),
    }];
    let commit = commit::commit(store, &head, Action::Write(path.as_str()), changes, ctx).await?;
    Ok(WriteOutcome {
        commit,
        path: path.as_str().to_owned(),
        sha,
    })
}

/// Renames a file in one commit.
pub async fn move_note<S: Storage>(
    store: &S,
    ctx: &CommitContext,
    req: MoveRequest<'_>,
) -> Result<WriteOutcome, WriteError> {
    let from = note_path(req.from, cfg!(feature = "break_move_source_path"))?;
    let to = note_path(req.to, cfg!(feature = "break_move_destination_path"))?;
    refuse_logs(&from, cfg!(feature = "break_log_move_source"))?;
    refuse_logs(&to, cfg!(feature = "break_log_move_destination"))?;
    refuse_proposals(&from, cfg!(feature = "break_proposals_move_source"))?;
    refuse_proposals(&to, cfg!(feature = "break_proposals_move_destination"))?;
    let head = store.head().await?;
    let source = store.read(&head, from.as_str()).await?;
    let content = match source {
        Some(f) if !f.content.trim().is_empty() => f.content,
        _ if !cfg!(feature = "break_move_empty_source") => return Err(WriteError::SourceEmpty),
        Some(f) => f.content,
        None => String::new(),
    };
    if store.read(&head, to.as_str()).await?.is_some()
        && !cfg!(feature = "break_move_destination_exists")
    {
        return Err(WriteError::DestinationExists);
    }
    // A move never changes the size, so a note destination adds no
    // protection: a note above the note limit may still move, into
    // archive/ included. A router destination has a smaller limit, so a
    // note moved onto a router path is held to the router limit.
    if cfg!(feature = "break_move_router_only")
        || crate::limits::kind_of(to.as_str()) != crate::limits::Kind::Note
    {
        refuse_too_large(
            store,
            &head,
            &to,
            None,
            content.len(),
            cfg!(feature = "break_move_size"),
        )
        .await?;
    }

    let sha = BlobSha::of(&content);
    let changes = vec![
        Change::Put {
            path: to.as_str().to_owned(),
            content,
        },
        Change::Delete {
            path: from.as_str().to_owned(),
        },
    ];
    let action = Action::Move {
        from: from.as_str(),
        to: to.as_str(),
    };
    let commit = commit::commit(store, &head, action, changes, ctx).await?;
    Ok(WriteOutcome {
        commit,
        path: to.as_str().to_owned(),
        sha,
    })
}

#[cfg(test)]
mod tests {
    use super::{AppendRequest, EditRequest, MoveRequest, WriteError, WriteRequest};

    const SECRET: &str = "distinctive note text 9d4b";

    #[test]
    fn debug_of_requests_hides_content() {
        let text = format!("- {SECRET}");
        let heading = format!("## {SECRET}");
        let a = AppendRequest {
            path: "notes/a.md",
            heading: &heading,
            text: &text,
        };
        let e = EditRequest {
            path: "notes/a.md",
            expect_sha: "0000",
            passage: &text,
            replacement: &heading,
        };
        let w = WriteRequest {
            path: "notes/a.md",
            content: &text,
            expect_sha: None,
            allow_shrink: false,
        };
        for d in [format!("{a:?}"), format!("{e:?}"), format!("{w:?}")] {
            assert!(!d.contains(SECRET), "{d}");
            assert!(d.contains("notes/a.md"), "{d}");
        }
        let m = MoveRequest {
            from: "notes/a.md",
            to: "notes/b.md",
        };
        assert!(format!("{m:?}").contains("notes/b.md"));
    }

    #[test]
    fn debug_of_heading_missing_hides_headings() {
        let e = WriteError::HeadingMissing {
            existing: vec![format!("## {SECRET}"), "# Title".to_owned()],
        };
        let d = format!("{e:?}");
        assert!(!d.contains(SECRET), "{d}");
        assert!(d.contains('2'), "{d}");
        // Display is the answer to the client and lists them on purpose.
        assert!(e.to_string().contains(SECRET));
    }
}
