//! kb_related: the sections elsewhere in the base that are nearest to one
//! section, so a reader can look for notes that disagree.
//!
//! The server compares nothing for truth and runs no language model. It
//! returns candidates, and every answer says so ([`CANDIDATES_NOTE`]). The
//! assistant in the conversation reads the pairs and judges.
//!
//! Two methods, named in the answer ([`Method`]):
//!
//! - Meaning: the section, as it is at the head, is embedded and the index
//!   of kb_search ([`crate::search`]) gives the nearest vectors.
//! - Words: when search by meaning is not configured, not built yet or its
//!   allowance is used up, the notes are read as kb_find reads them
//!   ([`crate::find`]) and ranked by the words they share with the section.
//!   The answer then names the reason. Where kb_find would refuse the whole
//!   base, this refuses too: a part is never passed off as the whole.
//!
//! A provider that fails in any other way is a refusal, not a fallback.
//!
//! Guards, each with a test in [`crate::related_suite`]:
//!
//! - The source: a path the caller may not read answers like a missing
//!   file. A note in a folder marked sensitive, or still encrypted, is
//!   refused before its text goes anywhere. Only the section asked for is
//!   sent to the embedder, never the rest of the note.
//! - The candidates: never another person's personal/ or proposals/, never
//!   the caller's own proposals, logs/, archive/ or a dot folder, never a
//!   folder marked sensitive or a sealed file, as they are at the head.
//!   There is no option to include them.
//! - Text comes from the head only. A vector whose note is gone, or whose
//!   section no longer starts where it did, is dropped.
//! - At most [`MAX_RELATED`] candidates and, by meaning, at most
//!   [`RELATED_MAX_LOOKS`] folders and notes read. `complete` is false when
//!   that budget ended the answer early.
//! - Nothing is written: no vector, no metadata, no state.

use crate::caller::Caller;
use crate::find::FindPlan;
use crate::find::FindRefusal;
use crate::path::ReadRule;
use crate::search::{Backend, Embedder, Hit, SearchError, VectorIndex};
use crate::storage::{CommitId, Storage, StorageError};
use crate::writes::WriteError;
use serde_json::{Value, json};
use std::fmt;

/// The most candidates in one answer. Invented.
pub const MAX_RELATED: usize = 5;

/// The most storage requests the candidates of one answer by meaning may
/// cost: each folder above a note and each note, the source's included, as
/// the GitHub adapter reads them. Invented; the same as
/// [`crate::find::FREE_MAX_LOOKS`], which bounds the answer by words.
pub const RELATED_MAX_LOOKS: usize = 22;

/// What every answer says about its candidates.
pub const CANDIDATES_NOTE: &str = "candidates only: these sections are near the one asked about, which does not mean that they disagree with it; read both sections with kb_read before you say so";

/// How the candidates were found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Nearest embeddings.
    Meaning,
    /// Shared words.
    Words,
}

impl Method {
    /// The name in the answer.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Meaning => "meaning",
            Self::Words => "words",
        }
    }
}

/// The section asked about, as the client named it.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    /// The note.
    pub path: &'a str,
    /// The whole heading line.
    pub section: &'a str,
}

/// Why there is no answer. Never carries note text but the heading lines of
/// a note the caller may read, as kb_read does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelatedError {
    /// The path breaks the read rule.
    Path(ReadRule),
    /// The note does not exist at the head, or the caller may not read it.
    /// The two are one answer.
    NotFound,
    /// The note lies in archive/ or a dot folder, or is not markdown.
    NotCompared,
    /// The note lies in a folder marked sensitive, or is encrypted.
    Sensitive,
    /// The heading is missing or appears more than once.
    Section(WriteError),
    /// Search by meaning failed.
    Search(SearchError),
    /// Search by meaning is unavailable and the words cannot be compared
    /// within the limits either.
    Words {
        /// Why search by meaning is unavailable.
        why: SearchError,
        /// Why the notes cannot be read for their words.
        refusal: FindRefusal,
    },
    /// The storage failed.
    Storage(StorageError),
}

impl fmt::Display for RelatedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(rule) => write!(f, "path refused: {rule}"),
            Self::NotFound => f.write_str("the file does not exist at that commit"),
            Self::NotCompared => f.write_str(
                "kb_related compares markdown notes outside archive/ and dot folders only",
            ),
            Self::Sensitive => f.write_str(
                "this note is encrypted or lies in a folder marked sensitive, so it is never compared: its text is not sent to the embedding service",
            ),
            Self::Section(e) => write!(f, "{e}"),
            Self::Search(e) => write!(f, "{e}"),
            Self::Words { why, refusal } => {
                write!(f, "{why}. Matching by words was refused too: {refusal}")
            }
            Self::Storage(e) => write!(f, "{e}"),
        }
    }
}

/// The answer. Its `Debug` output holds no note text.
#[derive(Clone, PartialEq)]
pub struct Related {
    /// The note asked about.
    pub path: String,
    /// The heading line asked about.
    pub section: String,
    /// The head: the source and every candidate were read at it.
    pub commit: String,
    /// How the candidates were found.
    pub method: Method,
    /// Why search by meaning was not used, when it was not.
    pub fallback: Option<SearchError>,
    /// Nearest first, at most [`MAX_RELATED`].
    pub hits: Vec<Hit>,
    /// False when [`RELATED_MAX_LOOKS`] ended the answer early.
    pub complete: bool,
    /// The last commit fully indexed. `None` by words.
    pub indexed_commit: Option<String>,
    /// True when the index is behind the head. False by words, which reads
    /// the head itself.
    pub behind_head: bool,
}

impl fmt::Debug for Related {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Related");
        d.field("path", &self.path)
            .field("commit", &self.commit)
            .field("method", &self.method)
            .field("hits", &self.hits.len())
            .field("complete", &self.complete);
        if cfg!(feature = "break_related_debug") {
            d.field("text", &self.hits);
        }
        d.finish()
    }
}

impl Related {
    /// The JSON answer, without the rules.
    pub fn to_json(&self) -> Value {
        let candidates: Vec<Value> = self.hits.iter().map(Hit::to_json).collect();
        let mut v = json!({
            "path": self.path,
            "section": self.section,
            "commit": self.commit,
            "method": self.method.as_str(),
            "candidates": candidates,
            "complete": self.complete,
        });
        if !cfg!(feature = "break_related_note") {
            v["note"] = json!(CANDIDATES_NOTE);
        }
        if let Some(why) = &self.fallback {
            v["fallback"] = json!(format!(
                "matched by shared words, not by meaning, because {}",
                reason(why)
            ));
        }
        if self.method == Method::Meaning {
            v["indexed_commit"] = json!(self.indexed_commit);
            v["behind_head"] = json!(self.behind_head);
        }
        if !self.complete {
            v["stopped"] =
                json!("stopped at the cap of notes read in one call: there may be more candidates");
        }
        v
    }
}

/// Why search by meaning was not used, in a few words.
fn reason(why: &SearchError) -> &'static str {
    match why {
        SearchError::NotConfigured => "search by meaning is not configured on this server",
        SearchError::NotBuilt => "the search index is not built yet",
        SearchError::Exhausted => {
            "the free allowance of the embedding service or the vector index is used up for now"
        }
        _ => "search by meaning is unavailable",
    }
}

/// The candidates for `source` at `head`.
pub async fn related<S: Storage, E: Embedder, V: VectorIndex>(
    files: &S,
    plan: FindPlan,
    caller: &Caller,
    source: Source<'_>,
    head: &CommitId,
    search: Option<&Backend<'_, E, V>>,
) -> Result<Related, RelatedError> {
    let _ = (files, plan, caller, source, head, search);
    Err(RelatedError::Search(SearchError::Failed(
        "kb_related is not built yet",
    )))
}
