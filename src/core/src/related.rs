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
//!   allowance is used up or rate limited, the notes are read as kb_find reads them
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
//!   [`RELATED_MAX_LOOKS`] folders and notes read. The note asked about
//!   lies at most [`RELATED_SOURCE_LOOKS`] deep. By words on the free plan,
//!   at most [`WORDS_FREE_SCAN_BYTES`] of notes.
//! - `complete` is false, and `stopped` says why, when the budget ended the
//!   answer early, when the nearest sections ran out before it was full, or
//!   when the section has text that words cannot compare. `section_cut` is
//!   true when only the start of a long section was compared.
//! - Nothing is written: no vector, no metadata, no state.

use crate::caller::Caller;
use crate::find::{self, FindError, FindPlan, FindRefusal, Visit};
use crate::markdown;
use crate::path::{ReadPath, ReadRule};
use crate::seal::{self, FileForm};
use crate::search::{
    self, Backend, Embedder, Hit, IndexState, Match, Meta, Reads, SearchError, Section, Stopped,
    UnitKind, VectorIndex,
};
use crate::storage::{CommitId, Storage, StorageError};
use crate::writes::WriteError;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The most candidates in one answer. Invented.
pub const MAX_RELATED: usize = 5;

/// The most storage requests the candidates of one answer by meaning may
/// cost: each folder above a note and each note, the source's included, as
/// the GitHub adapter reads them. Invented; the same as
/// [`crate::find::FREE_MAX_LOOKS`], which bounds the answer by words.
pub const RELATED_MAX_LOOKS: usize = 22;

/// The most storage requests the note asked about may cost: the folders
/// above it, the root included, and the note. A deeper one is refused
/// before it is read. Invented: with [`crate::find::FREE_MAX_LOOKS`] for
/// the words on top, a cold call stays under the free plan's 50.
pub const RELATED_SOURCE_LOOKS: usize = 12;

/// Free plan: the most bytes of notes compared by words in one call.
/// Invented, unmeasured. Less than kb_find reads, because cutting every
/// note into words costs more CPU than looking for one text.
pub const WORDS_FREE_SCAN_BYTES: u64 = 256 * 1024;

/// What a refusal by words says when the notes are too many or too large.
pub const TOO_MANY_FOR_WORDS: &str = "there are too many notes to compare by words on this plan; build the search index, or use kb_find on one area";

/// When a section and one inside it are both near, the inner one is shown
/// if its score is at least this part of the outer one's. Invented.
pub const NARROW_SHARE: f32 = 0.8;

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
    /// The note lies deeper than [`RELATED_SOURCE_LOOKS`] allows.
    TooDeep,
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
            Self::TooDeep => write!(
                f,
                "this note lies in too many folders to be compared (at most {} folders above it)",
                RELATED_SOURCE_LOOKS - 2
            ),
            Self::Section(e) => write!(f, "{e}"),
            Self::Search(e) => write!(f, "{e}"),
            // kb_find's own words for these name a smaller area, which
            // kb_related does not take.
            Self::Words {
                why,
                refusal: FindRefusal::TooLargeForFree | FindRefusal::OverBudget,
            } if !cfg!(feature = "break_related_words_message") => {
                write!(
                    f,
                    "{why}. Matching by words was refused too: {TOO_MANY_FOR_WORDS}"
                )
            }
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
    /// Why more candidates may exist. `None` when the answer is complete.
    pub stopped: Option<Stopped>,
    /// True when the section is longer than
    /// [`crate::search::MAX_EMBED_BYTES`], so only its start was compared.
    pub section_cut: bool,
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
            .field("stopped", &self.stopped)
            .field("section_cut", &self.section_cut);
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
            "complete": self.stopped.is_none(),
            "section_cut": self.section_cut,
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
        if let Some(s) = self.stopped {
            v["stopped"] = json!(s.as_str());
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
            "the free allowance of the embedding service or the vector index is used up or rate limited for now"
        }
        _ => "search by meaning is unavailable",
    }
}

/// The section asked about, read and checked.
struct Asked {
    /// The heading line, as the note has it.
    heading: String,
    /// The text of the section, cut as the index cuts one.
    text: String,
    /// True when the cut left a part out.
    cut: bool,
}

/// Reads the source at the head and refuses what may not be compared.
/// `marked` keeps the folders already looked at.
async fn read_source<S: Storage>(
    files: &S,
    caller: &Caller,
    path: &str,
    section: &str,
    head: &CommitId,
    marked: &mut BTreeMap<String, bool>,
) -> Result<Asked, RelatedError> {
    if !caller.may_read(path) && !cfg!(feature = "break_related_source_private") {
        return Err(RelatedError::NotFound);
    }
    if !search::path_indexable(path) && !cfg!(feature = "break_related_source_archive") {
        return Err(RelatedError::NotCompared);
    }
    // Reading it costs a request for each folder above it.
    if !Reads::new(RELATED_SOURCE_LOOKS).spend(path)
        && !cfg!(feature = "break_related_source_depth")
    {
        return Err(RelatedError::TooDeep);
    }
    let file = match files.read(head, path).await {
        Ok(Some(f)) => f,
        Ok(None) | Err(StorageError::NotFound) => return Err(RelatedError::NotFound),
        Err(e) => return Err(RelatedError::Storage(e)),
    };
    if !cfg!(feature = "break_related_source_marker")
        && search::marked_at(files, head, path, marked)
            .await
            .map_err(failed)?
    {
        return Err(RelatedError::Sensitive);
    }
    if !cfg!(feature = "break_related_source_sealed")
        && !matches!(seal::parse_file(&file.content), FileForm::Plain)
    {
        return Err(RelatedError::Sensitive);
    }
    let lines = markdown::lines_of(&file.content);
    let headings = markdown::headings(&lines);
    let target = match markdown::find(&headings, section) {
        markdown::Found::One(h) => h,
        markdown::Found::Missing => {
            return Err(RelatedError::Section(WriteError::HeadingMissing {
                existing: headings.iter().map(|h| h.text.clone()).collect(),
            }));
        }
        markdown::Found::Repeated(count, _) => {
            return Err(RelatedError::Section(WriteError::HeadingRepeated { count }));
        }
    };
    let end = markdown::section_end(&headings, target, lines.len());
    let text = if cfg!(feature = "break_related_section_only") {
        file.content.clone()
    } else {
        lines[target.line..end].join("\n")
    };
    Ok(Asked {
        heading: target.text.clone(),
        cut: text.len() > search::MAX_EMBED_BYTES && !cfg!(feature = "break_related_section_cut"),
        text: search::cut_for_embedding(text),
    })
}

/// An error of the shared search code, as this tool names it.
fn failed(e: SearchError) -> RelatedError {
    match e {
        SearchError::Storage(e) => RelatedError::Storage(e),
        e => RelatedError::Search(e),
    }
}

/// The state of the index and the nearest vectors to `text`.
async fn nearest<E: Embedder, V: VectorIndex>(
    b: &Backend<'_, E, V>,
    text: &str,
) -> Result<(IndexState, Vec<Match>), SearchError> {
    let state = search::load(b.index).await?.ok_or(SearchError::NotBuilt)?;
    // Before the first pass ends the index holds a part of the notes.
    if state.commit.is_none() && !cfg!(feature = "break_related_not_built") {
        return Err(SearchError::NotBuilt);
    }
    let v = b.embedder.embed(&[text.to_owned()]).await?;
    let v = v
        .first()
        .ok_or(SearchError::Failed("the embedder answered nothing"))?;
    let matches = b.index.query(v, search::QUERY_TOP_K).await?;
    Ok((state, matches))
}

/// The candidates for `source` at `head`. `files` must be the store below
/// any encrypting layer, so text still encrypted is seen as such and never
/// opened for the embedder.
pub async fn related<S: Storage, E: Embedder, V: VectorIndex>(
    files: &S,
    plan: FindPlan,
    caller: &Caller,
    source: Source<'_>,
    head: &CommitId,
    search: Option<&Backend<'_, E, V>>,
) -> Result<Related, RelatedError> {
    let path = ReadPath::parse(source.path).map_err(RelatedError::Path)?;
    let path = path.as_str();
    let mut marked = BTreeMap::new();
    let asked = read_source(files, caller, path, source.section, head, &mut marked).await?;
    let found = match search {
        Some(b) => nearest(b, &asked.text).await,
        None => Err(SearchError::NotConfigured),
    };
    let mut out = Related {
        path: path.to_owned(),
        section: asked.heading,
        commit: head.as_str().to_owned(),
        method: Method::Meaning,
        fallback: None,
        hits: Vec::new(),
        stopped: None,
        section_cut: asked.cut,
        indexed_commit: None,
        behind_head: false,
    };
    match found {
        Ok((state, matches)) => {
            out.behind_head = !cfg!(feature = "break_related_behind")
                && (state.commit.as_deref() != Some(head.as_str()) || state.pass.is_some());
            out.indexed_commit = state.commit;
            let mut picker = Picker {
                files,
                caller,
                source: path,
                head,
                marked,
                reads: Reads::new(if cfg!(feature = "break_related_looks") {
                    usize::MAX
                } else {
                    RELATED_MAX_LOOKS
                }),
                notes: BTreeMap::new(),
            };
            // The source was read already and always fits.
            picker.reads.spend(path);
            (out.hits, out.stopped) = picker.pick(matches).await?;
        }
        Err(
            why @ (SearchError::NotConfigured | SearchError::NotBuilt | SearchError::Exhausted),
        ) => by_words(files, plan, caller, &asked.text, head, why, &mut out).await?,
        Err(why @ SearchError::Failed(_)) if cfg!(feature = "break_related_failed") => {
            by_words(files, plan, caller, &asked.text, head, why, &mut out).await?;
        }
        Err(e) => return Err(failed(e)),
    }
    Ok(out)
}

/// The most candidates, unless a test removes the cap.
fn cap() -> usize {
    if cfg!(feature = "break_related_cap") {
        usize::MAX
    } else {
        MAX_RELATED
    }
}

/// Adds a candidate; they come nearest first. Two that share lines of one
/// note take one place: the first, or the one inside it when that is
/// nearly as near ([`NARROW_SHARE`]), because it says more precisely where
/// to look.
pub(crate) fn place(hits: &mut Vec<Hit>, new: Hit) {
    let shares = |h: &Hit| {
        !cfg!(feature = "break_related_overlap")
            && h.path == new.path
            && h.first_line <= new.last_line
            && new.first_line <= h.last_line
    };
    if let Some(h) = hits.iter_mut().find(|h| shares(h)) {
        let inside = h.first_line <= new.first_line && new.last_line <= h.last_line;
        if inside && (new.score >= h.score * NARROW_SHARE || cfg!(feature = "break_related_narrow"))
        {
            *h = new;
        }
    } else if hits.len() < cap() {
        hits.push(new);
    }
}

/// The candidates in their last order, nearest first.
fn ordered(mut hits: Vec<Hit>) -> Vec<Hit> {
    if !cfg!(feature = "break_related_ranking") {
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    }
    hits
}

/// True when a vector of `path` may be a candidate for `caller`. The kind
/// comes from the path, not from the metadata.
fn shown(caller: &Caller, source: &str, path: &str) -> bool {
    // Two checks below hide another person's proposals; this removes both.
    if cfg!(feature = "break_related_other_proposals")
        && UnitKind::of(path) == UnitKind::Proposal
        && !caller.may_read(path)
    {
        return true;
    }
    (path != source || cfg!(feature = "break_related_self"))
        && (search::path_indexable(path) || cfg!(feature = "break_related_archive"))
        && (caller.may_read(path) || cfg!(feature = "break_related_privacy"))
        && (UnitKind::of(path) == UnitKind::Note || cfg!(feature = "break_related_kinds"))
}

/// A note at the head: its text and its sections, or `None` when it is
/// gone or sealed.
type Note = Option<(String, Vec<Section>)>;

/// Turns vectors into candidates, reading each note at the head.
struct Picker<'a, S> {
    files: &'a S,
    caller: &'a Caller,
    source: &'a str,
    head: &'a CommitId,
    marked: BTreeMap<String, bool>,
    /// The budget of folders and notes read.
    reads: Reads,
    notes: BTreeMap<String, Note>,
}

impl<S: Storage> Picker<'_, S> {
    /// The candidates, and why there may be more.
    async fn pick(
        &mut self,
        mut matches: Vec<Match>,
    ) -> Result<(Vec<Hit>, Option<Stopped>), RelatedError> {
        matches.sort_by(|a, b| b.score.total_cmp(&a.score));
        if cfg!(feature = "break_related_ranking") {
            matches.reverse();
        }
        let ran_out = search::ran_out(&matches);
        let mut hits: Vec<Hit> = Vec::new();
        for m in matches {
            // A vector that shares nothing with the section is not near it.
            if m.score <= 0.0 && !cfg!(feature = "break_related_score") {
                continue;
            }
            let Some(meta) = Meta::from_json(&m.metadata) else {
                continue;
            };
            if !shown(self.caller, self.source, &meta.path) {
                continue;
            }
            // With every place taken, only a section inside one of them
            // still matters, and its note was read already.
            if hits.len() >= cap() && !hits.iter().any(|h| h.path == meta.path) {
                continue;
            }
            if !self.reads.spend(&meta.path) {
                return Ok((ordered(hits), Some(Stopped::Reads)));
            }
            if !cfg!(feature = "break_related_head_marker")
                && search::marked_at(self.files, self.head, &meta.path, &mut self.marked)
                    .await
                    .map_err(failed)?
            {
                continue;
            }
            let Some((content, sections)) = self.note(&meta).await? else {
                continue;
            };
            // The section as the head has it. One that no longer starts on
            // its line is dropped; the next sync finds it again.
            let cut = sections.iter().find(|s| s.first_line == meta.first_line);
            let (heading, last) = match cut {
                Some(s) => (s.heading.clone(), s.last_line),
                None if cfg!(feature = "break_related_moved") => (String::new(), meta.last_line),
                None => continue,
            };
            let lines = markdown::lines_of(content);
            let hit = Hit {
                snippet: search::snippet(&lines, meta.first_line, last, !heading.is_empty()),
                path: meta.path,
                heading,
                first_line: meta.first_line,
                last_line: last,
                score: m.score,
                commit: self.head.as_str().to_owned(),
            };
            place(&mut hits, hit);
        }
        // Sections of the source itself and ones never returned take
        // places among the nearest too.
        let stopped = (ran_out && hits.len() < MAX_RELATED).then_some(Stopped::Nearest);
        Ok((ordered(hits), stopped))
    }

    /// The note of `meta` at the head, read once.
    async fn note(&mut self, meta: &Meta) -> Result<&Note, RelatedError> {
        if !self.notes.contains_key(&meta.path) {
            let at = if cfg!(feature = "break_related_head_read") {
                CommitId::new(meta.commit.clone())
            } else {
                self.head.clone()
            };
            let note = match self.files.read(&at, &meta.path).await {
                Ok(Some(f)) if !search::sealed(&f.content) => {
                    let s = search::sections(&meta.path, &f.content);
                    Some((f.content, s))
                }
                Ok(_) | Err(StorageError::NotFound | StorageError::NotAFile) => None,
                Err(e) => return Err(RelatedError::Storage(e)),
            };
            self.notes.insert(meta.path.clone(), note);
        }
        Ok(self.notes.get(&meta.path).unwrap_or(&None))
    }
}

/// The words of a text: lowercase runs of letters and digits of three
/// characters or more.
fn words_of(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(str::to_lowercase)
}

/// True for a letter of a script that is written without spaces between
/// words (Chinese, Japanese, Thai, Lao, Tibetan, Burmese, Khmer):
/// [`words_of`] takes a whole phrase of it as one word.
fn unspaced(c: char) -> bool {
    matches!(c,
        '\u{e00}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' | '\u{3040}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{ff66}'..='\u{ff9f}' | '\u{20000}'..='\u{3ffff}')
}

/// A section that shares words with the source.
struct Shared {
    hit: Hit,
    /// The words shared.
    words: Vec<String>,
    /// How many distinct words the section has.
    size: usize,
}

/// Compares every note kb_find may search with the words of the source.
struct Words<'a> {
    source: &'a str,
    commit: &'a str,
    wanted: BTreeSet<String>,
    /// Sections compared.
    sections: usize,
    found: Vec<Shared>,
}

impl Visit for Words<'_> {
    fn free_scan_bytes(&self) -> u64 {
        if cfg!(feature = "break_related_word_bytes") {
            find::FREE_MAX_SCAN_BYTES
        } else {
            WORDS_FREE_SCAN_BYTES
        }
    }

    fn note(&mut self, path: &str, content: &str) -> bool {
        if path == self.source && !cfg!(feature = "break_related_self") {
            return true;
        }
        let lines = markdown::lines_of(content);
        let by_line: Vec<Vec<String>> = lines.iter().map(|l| words_of(l).collect()).collect();
        for s in search::sections(path, content) {
            self.sections += 1;
            let all: BTreeSet<&String> = by_line[s.first_line - 1..s.last_line]
                .iter()
                .flatten()
                .collect();
            let words: Vec<String> = all
                .iter()
                .filter(|w| self.wanted.contains(**w))
                .map(|w| (*w).clone())
                .collect();
            if words.is_empty() {
                continue;
            }
            self.found.push(Shared {
                size: all.len(),
                words,
                hit: Hit {
                    snippet: search::snippet(
                        &lines,
                        s.first_line,
                        s.last_line,
                        !s.heading.is_empty(),
                    ),
                    path: path.to_owned(),
                    heading: s.heading,
                    first_line: s.first_line,
                    last_line: s.last_line,
                    score: 0.0,
                    commit: self.commit.to_owned(),
                },
            });
        }
        true
    }
}

impl Words<'_> {
    /// The candidates, nearest first. A shared word counts more the fewer
    /// sections have it. The score, from 0 to 1, is the part of the
    /// source's word weight that is shared, times the square root of the
    /// part of the section's words that are shared, so a long section does
    /// not win by its length.
    #[allow(clippy::cast_precision_loss)]
    fn ranked(self) -> Vec<Hit> {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for w in self.found.iter().flat_map(|f| &f.words) {
            *count.entry(w).or_default() += 1;
        }
        let weight = |w: &str| {
            let n = count.get(w).copied().unwrap_or(0);
            (1.0 + self.sections as f32 / (n as f32 + 1.0)).ln()
        };
        let total: f32 = self.wanted.iter().map(|w| weight(w)).sum();
        let mut hits: Vec<Hit> = self
            .found
            .iter()
            .map(|f| {
                let shared: f32 = f.words.iter().map(|w| weight(w)).sum();
                let part = f.words.len() as f32 / f.size as f32;
                let mut hit = f.hit.clone();
                hit.score = shared / total * part.sqrt();
                hit
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.path.cmp(&b.path))
                .then(a.first_line.cmp(&b.first_line))
        });
        if cfg!(feature = "break_related_ranking") {
            hits.reverse();
        }
        let mut out: Vec<Hit> = Vec::new();
        for h in hits {
            place(&mut out, h);
        }
        ordered(out)
    }
}

/// Fills `out` by shared words, over the notes kb_find would search in the
/// whole base, with its limits and its privacy rules.
async fn by_words<S: Storage>(
    files: &S,
    plan: FindPlan,
    caller: &Caller,
    text: &str,
    head: &CommitId,
    why: SearchError,
    out: &mut Related,
) -> Result<(), RelatedError> {
    let source = out.path.clone();
    let mut words = Words {
        source: &source,
        commit: head.as_str(),
        wanted: words_of(text).collect(),
        sections: 0,
        found: Vec::new(),
    };
    let no_words = words.wanted.is_empty() || text.chars().any(unspaced);
    match find::visit(files, plan, caller, "", head, &mut words).await {
        Ok(_) => {}
        Err(FindError::Refused(refusal)) => return Err(RelatedError::Words { why, refusal }),
        Err(FindError::CommitNotFound) => {
            return Err(RelatedError::Storage(StorageError::NotFound));
        }
        Err(FindError::Storage(e)) => return Err(RelatedError::Storage(e)),
    }
    out.hits = words.ranked();
    if no_words && !cfg!(feature = "break_related_no_words") {
        out.stopped = Some(Stopped::Words);
    }
    if !cfg!(feature = "break_related_fallback_said") {
        out.method = Method::Words;
        out.fallback = Some(why);
    }
    Ok(())
}
