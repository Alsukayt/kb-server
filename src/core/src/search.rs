//! kb_search: search by meaning, over an index of embeddings.
//!
//! The unit is one section: a heading line down to the next heading of the
//! same or a higher level, as kb_read cuts a section. Lines before the
//! first heading form one more section with an empty heading.
//!
//! The index is derived data. Git stays the source of truth, and
//! [`rebuild`] makes the whole index again from git at any commit. The
//! core never talks to a provider: the platform gives an [`Embedder`] and a
//! [`VectorIndex`]. The tests use [`fake::FakeEmbedder`] and
//! [`fake::MemoryIndex`].
//!
//! Guards, each with a test in the guard suite:
//!
//! - Nothing under a folder marked sensitive (it, or a folder above it,
//!   holds the marker `.sensitive`) is ever embedded. Encrypted folders
//!   always hold that marker. A file whose text is still an encrypted file
//!   is never embedded either. When a folder becomes sensitive, its
//!   vectors are deleted by the next update.
//! - Vector metadata holds only the path, the line range, the commit and
//!   the kind of the unit ([`META_KEYS`]). Never note text, not even the
//!   heading: kb_search reads the heading and the snippet from git.
//! - kb_search skips `logs/` and `users/<login>/proposals/` unless asked,
//!   never returns another person's `users/<login>/personal/`, dot folders
//!   or `archive/`, and caps its answer at [`MAX_RESULTS`].
//! - Every answer names the commit the index was built at and says
//!   whether it is behind the branch head.
//! - The folders and notes read for one answer are at most
//!   [`SEARCH_MAX_LOOKS`], hits that were dropped included. `complete` is
//!   false when that ended the answer early, or when the nearest sections
//!   ran out before it was full ([`Stopped`]).
//! - When the provider's allowance is used up, kb_search refuses with
//!   [`SearchError::Exhausted`], whose message names kb_find and
//!   kb_outline.
//!
//! Updates: a write through the server calls [`reindex`] for the paths it
//! changed, after the commit landed. The scheduled sync ([`sync`]) walks
//! the tree at the head, reads each note and re-embeds those whose blob
//! sha changed, a budget of storage requests at a time, so a large base is
//! done over several runs. kb_related ([`crate::related`])
//! asks the same index.

use crate::caller::Caller;
use crate::markdown;
use crate::seal::{self, FileForm};
use crate::storage::{CommitId, EntryKind, Storage, StorageError};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The embedding model on Workers AI. 1024 dimensions, many languages.
pub const MODEL: &str = "@cf/baai/bge-m3";

/// The dimensions of [`MODEL`]. The Vectorize index is created with them.
pub const DIMENSIONS: usize = 1024;

/// The most bytes of a query. Invented.
pub const MAX_QUERY_BYTES: usize = 500;

/// The most hits in one answer. Invented.
pub const MAX_RESULTS: usize = 10;

/// How many nearest vectors one query asks the index for, before the
/// filters. Vectorize allows at most 50 when metadata is returned.
pub const QUERY_TOP_K: usize = 50;

/// The most bytes of one snippet, before the mark of a cut. Invented.
pub const SNIPPET_BYTES: usize = 200;

/// The most bytes of a section sent to the embedder. Longer sections are
/// cut. Invented; bge-m3 reads far more, this bounds the cost.
pub const MAX_EMBED_BYTES: usize = 8 * 1024;

/// The most texts in one call to the embedder. Invented: the bge-m3
/// page states no batch limit. Half of the 0.4.1 value, after Workers AI
/// refused a sync call of 29 sections.
pub const EMBED_BATCH: usize = 16;

/// The most bytes of text in one call to the embedder. The bge-m3 page
/// gives a context window of 60,000 tokens and no other limit. Arabic in
/// UTF-8 takes two bytes a letter; at a worst case of one token per two
/// bytes, 16 KB is about 8,000 tokens, far inside the window. Half of the
/// 0.4.1 value.
pub const EMBED_BATCH_BYTES: usize = 16 * 1024;

/// The texts cut into calls: at most [`EMBED_BATCH`] texts and at most
/// [`EMBED_BATCH_BYTES`] bytes each, in order. A text over the byte cap by
/// itself still gets a call of its own (every text is cut to
/// [`MAX_EMBED_BYTES`] before this).
pub(crate) fn embed_chunks(texts: &[String]) -> Vec<&[String]> {
    let cap = if cfg!(feature = "break_search_embed_bytes") {
        usize::MAX
    } else {
        EMBED_BATCH_BYTES
    };
    let mut out = Vec::new();
    let (mut start, mut bytes) = (0, 0);
    for (n, t) in texts.iter().enumerate() {
        if n > start && (n - start == EMBED_BATCH || bytes + t.len() > cap) {
            out.push(&texts[start..n]);
            start = n;
            bytes = 0;
        }
        bytes += t.len();
    }
    if start < texts.len() {
        out.push(&texts[start..]);
    }
    out
}

/// An upper bound of the embedder calls for sections of this count and
/// size together.
pub(crate) fn embed_calls_bound(sections: usize, bytes: usize) -> usize {
    if sections == 0 {
        return 0;
    }
    if cfg!(feature = "break_search_embed_calls") {
        // Forget the byte cap: count the calls by section count only.
        return sections.div_ceil(EMBED_BATCH);
    }
    let retry = if cfg!(feature = "break_search_embed_retry_bound") {
        0
    } else {
        // One call refused as too large is tried again in two halves.
        2
    };
    sections.div_ceil(EMBED_BATCH) + 2 * bytes / EMBED_BATCH_BYTES + retry
}

/// Embeds every text, in calls cut by [`embed_chunks`]. The first call the
/// provider refuses as too large is tried again once, in two halves; any
/// further refusal fails, so the calls stay inside [`embed_calls_bound`].
pub async fn embed_texts<E: Embedder>(
    embedder: &E,
    texts: &[String],
) -> Result<Vec<Vec<f32>>, SearchError> {
    let mut retry_left = !cfg!(feature = "break_search_embed_halve");
    let mut values = Vec::with_capacity(texts.len());
    for chunk in embed_chunks(texts) {
        let got = match embedder.embed(chunk).await {
            Err(SearchError::Oversize) if retry_left && chunk.len() > 1 => {
                retry_left = cfg!(feature = "break_search_embed_one_retry");
                let (a, b) = chunk.split_at(chunk.len() / 2);
                let mut got = embed_half(embedder, a, retry_left).await?;
                let second = embed_half(embedder, b, retry_left).await?;
                if cfg!(feature = "break_search_embed_half_order") {
                    // Joins the halves as b then a.
                    let mut swapped = second;
                    swapped.extend(got);
                    got = swapped;
                } else {
                    got.extend(second);
                }
                got
            }
            other => other?,
        };
        if got.len() != chunk.len() {
            return Err(SearchError::Failed("the embedder answered a wrong count"));
        }
        values.extend(got);
    }
    Ok(values)
}

/// One half of a refused call. Without the break feature it is never
/// split again.
async fn embed_half<E: Embedder>(
    embedder: &E,
    texts: &[String],
    split_again: bool,
) -> Result<Vec<Vec<f32>>, SearchError> {
    if split_again {
        return Box::pin(embed_texts_split(embedder, texts)).await;
    }
    embedder.embed(texts).await
}

/// Only under break_search_embed_one_retry: splits on and on.
async fn embed_texts_split<E: Embedder>(
    embedder: &E,
    texts: &[String],
) -> Result<Vec<Vec<f32>>, SearchError> {
    match embedder.embed(texts).await {
        Err(SearchError::Oversize) if texts.len() > 1 => {
            let (a, b) = texts.split_at(texts.len() / 2);
            let mut got = Box::pin(embed_texts_split(embedder, a)).await?;
            got.extend(Box::pin(embed_texts_split(embedder, b)).await?);
            Ok(got)
        }
        other => other,
    }
}

/// The most vectors in one upsert. Vectorize takes 1000 from a Worker.
pub const UPSERT_BATCH: usize = 1000;

/// The most storage requests the hits of one kb_search may cost: each
/// folder above a note and each note, shown or dropped, as the GitHub
/// adapter reads them. Invented. With the rest of a cold call it stays
/// under the free plan's 50 subrequests.
pub const SEARCH_MAX_LOOKS: usize = 30;

/// The storage requests one sync run may make on the Workers Free plan
/// (50 subrequests per invocation). Invented: it leaves room for the
/// embedder, the index and the state.
pub const SYNC_LOOKS_FREE: usize = 30;

/// The same on the Workers Paid plan. Invented.
pub const SYNC_LOOKS_PAID: usize = 2_000;

/// The most ids in one Vectorize deleteByIds call. The Vectorize limits
/// page documents no maximum for deleteByIds (only 1000 per upsert from a
/// Worker), and a call of 1000 ids was refused live. Invented.
pub const DELETE_BATCH: usize = 100;

/// How many section ids an embed of a file clears past its new count when
/// the old count is unknown: a file a rebuild finds after its state was
/// lost, or a file of a saved state that records no count. A file never
/// indexed before has no ids to clear. Invented.
pub const SWEEP_SECTIONS: usize = 64;

/// Index calls one apply makes besides the embedder and the deletes: save
/// the state, upsert, save the state, and the caller's final save, with
/// one to spare.
const APPLY_CALLS: usize = 5;

/// The deleteByIds calls that clearing `ids` ids takes.
pub(crate) fn delete_calls(ids: usize) -> usize {
    if cfg!(feature = "break_search_delete_budget") {
        return 0;
    }
    ids.div_ceil(DELETE_BATCH)
}

/// The upsert calls past the one [`APPLY_CALLS`] counts that writing
/// `vectors` vectors takes.
pub(crate) fn extra_upserts(vectors: usize) -> usize {
    if cfg!(feature = "break_search_upsert_budget") {
        return 0;
    }
    vectors.div_ceil(UPSERT_BATCH).saturating_sub(1)
}

/// The most ids sent in one delete.
fn delete_batch() -> usize {
    if cfg!(feature = "break_search_delete_batch") {
        UPSERT_BATCH
    } else {
        DELETE_BATCH
    }
}

/// The keys of vector metadata, all of them. Nothing else is ever stored.
pub const META_KEYS: [&str; 5] = ["path", "first_line", "last_line", "commit", "kind"];

/// What a unit is: a note, a run log entry or a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    /// Any note.
    Note,
    /// Under the top level `logs/`.
    Log,
    /// Under `users/<login>/proposals/`.
    Proposal,
}

impl UnitKind {
    /// The name stored in metadata.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Log => "log",
            Self::Proposal => "proposal",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "note" => Some(Self::Note),
            "log" => Some(Self::Log),
            "proposal" => Some(Self::Proposal),
            _ => None,
        }
    }

    /// The kind of the note at `path`.
    pub fn of(path: &str) -> Self {
        let s: Vec<&str> = path.split('/').collect();
        if s.first()
            .is_some_and(|t| t.eq_ignore_ascii_case(crate::path::LOGS_FOLDER))
        {
            return Self::Log;
        }
        if s.len() >= 4
            && s[0].eq_ignore_ascii_case("users")
            && s[2].eq_ignore_ascii_case("proposals")
        {
            return Self::Proposal;
        }
        Self::Note
    }
}

/// The metadata of one vector, read back from the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    /// The note.
    pub path: String,
    /// The first line of the section, from 1.
    pub first_line: usize,
    /// The last line of the section, from 1.
    pub last_line: usize,
    /// The commit the section was embedded at.
    pub commit: String,
    /// What the unit is.
    pub kind: UnitKind,
}

impl Meta {
    /// The metadata as stored: exactly [`META_KEYS`].
    pub fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "first_line": self.first_line,
            "last_line": self.last_line,
            "commit": self.commit,
            "kind": self.kind.as_str(),
        })
    }

    /// Reads metadata back. `None` when a key is missing or wrong.
    pub fn from_json(v: &Value) -> Option<Self> {
        let n = |k: &str| {
            v.get(k)
                .and_then(Value::as_u64)
                .and_then(|x| usize::try_from(x).ok())
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            path: s("path")?,
            first_line: n("first_line")?,
            last_line: n("last_line")?,
            commit: s("commit")?,
            kind: UnitKind::parse(v.get("kind")?.as_str()?)?,
        })
    }
}

/// One vector to store: its id, its values and its metadata, as JSON.
#[derive(Clone, PartialEq)]
pub struct Vector {
    /// See [`vector_id`].
    pub id: String,
    /// The embedding.
    pub values: Vec<f32>,
    /// The metadata sent to the index.
    pub metadata: Value,
}

impl fmt::Debug for Vector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vector")
            .field("id", &self.id)
            .field("values", &self.values.len())
            .finish()
    }
}

/// One answer of the index to a query.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// The vector id.
    pub id: String,
    /// The similarity, higher is nearer.
    pub score: f32,
    /// The metadata stored with it.
    pub metadata: Value,
}

/// Why search or an index update failed. Never carries note text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchError {
    /// The platform has no embedder or no index.
    NotConfigured,
    /// The provider's allowance is used up, or it limits the rate. The
    /// provider's words do not always tell the two apart.
    Exhausted,
    /// The index was never built.
    NotBuilt,
    /// The query is empty, too long, or holds a control character.
    Query,
    /// One run may make too few storage requests to list even one folder.
    TooLarge,
    /// The provider refused one call as too large: too many texts, bytes
    /// or tokens. The sync retries such a call once in two halves.
    Oversize,
    /// The provider failed. A fixed text.
    Failed(&'static str),
    /// The storage failed.
    Storage(StorageError),
}

/// The pointer every refusal gives.
pub const FALLBACK: &str =
    "use kb_find for exact words, or the router, kb_outline and kb_read by section";

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConfigured => write!(
                f,
                "search by meaning is not configured on this server; {FALLBACK}"
            ),
            Self::Exhausted => write!(
                f,
                "search by meaning is unavailable: the free allowance of the embedding service or the vector index is used up or rate limited for now; {FALLBACK}"
            ),
            Self::NotBuilt => write!(
                f,
                "the search index is not built yet; the scheduled sync builds it; {FALLBACK}"
            ),
            Self::Query => write!(
                f,
                "the query must be one line of 1 to {MAX_QUERY_BYTES} bytes with no control characters"
            ),
            Self::TooLarge => write!(
                f,
                "one index run may make too few storage requests to list a single folder; raise the plan"
            ),
            Self::Oversize => write!(
                f,
                "search failed: the embedding service refused a call as too large; {FALLBACK}"
            ),
            Self::Failed(what) => write!(f, "search failed: {what}; {FALLBACK}"),
            Self::Storage(e) => write!(f, "{e}"),
        }
    }
}

/// Turns texts into embeddings, one per text, in order.
#[allow(async_fn_in_trait)]
pub trait Embedder {
    /// The embeddings of `texts`.
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, SearchError>;
}

/// Stores vectors and finds the nearest ones. Also keeps the index state
/// ([`IndexState`]), which records what is indexed.
#[allow(async_fn_in_trait)]
pub trait VectorIndex {
    /// Adds or replaces vectors by id.
    async fn upsert(&self, vectors: &[Vector]) -> Result<(), SearchError>;
    /// Deletes vectors by id. Unknown ids are ignored.
    async fn delete(&self, ids: &[String]) -> Result<(), SearchError>;
    /// The `top_k` nearest vectors, nearest first, with their metadata.
    async fn query(&self, vector: &[f32], top_k: usize) -> Result<Vec<Match>, SearchError>;
    /// The saved state, as JSON text, or `None` before the first save.
    async fn load_state(&self) -> Result<Option<String>, SearchError>;
    /// Saves the state, as JSON text.
    async fn save_state(&self, state: &str) -> Result<(), SearchError>;
}

/// The embedder and the index of a server, when it has them.
pub struct Backend<'a, E, V> {
    /// Embeddings.
    pub embedder: &'a E,
    /// Vectors.
    pub index: &'a V,
}

/// What is indexed for one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// The blob sha embedded.
    pub sha: String,
    /// How many sections, so ids `0..sections` exist.
    pub sections: usize,
    /// The commit it was read at.
    pub commit: String,
}

/// The listing of the tree of a pass, done in parts. It is the cursor
/// that lets a tree of many folders be walked over several runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Walk {
    /// Folders not listed yet.
    pub folders: Vec<String>,
    /// Notes found so far, before the folders marked sensitive are cut.
    pub notes: Vec<String>,
    /// Folders found so far that hold a marker (sensitive or encrypted).
    pub markers: BTreeSet<String>,
    /// Notes a write through the server re-embedded while the walk went
    /// on. They are at a newer commit than the pass, so the pass keeps
    /// them in `all` and never reads them.
    pub kept: Vec<String>,
    /// Folders listed so far, for the progress report.
    pub listed: usize,
}

impl Walk {
    /// A walk that has listed nothing: only the root is waiting.
    fn start() -> Self {
        Self {
            folders: vec![String::new()],
            ..Self::default()
        }
    }
}

/// A sync pass in progress: a walk of one commit, done in parts. The
/// commit is fixed when the pass starts and every part reads at it, so a
/// head that moves meanwhile changes nothing until the next pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pass {
    /// The commit walked.
    pub target: String,
    /// Every indexable note at it. Empty while the walk is not done.
    pub all: Vec<String>,
    /// The notes still to read.
    pub todo: Vec<String>,
    /// The listing, while it is not done.
    pub walk: Option<Walk>,
    /// Notes left out so far because one note needs more embedder calls
    /// than one whole run can make. A count, never a path.
    pub skipped: usize,
}

/// How far a sync pass has come. Counts only, never a path or a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// The tree is still being listed.
    Listing {
        /// Folders listed so far.
        folders_listed: usize,
    },
    /// The tree is known and its notes are being read.
    Reading {
        /// Notes read or kept so far.
        files_done: usize,
        /// Notes in the tree.
        files_total: usize,
    },
}

impl Progress {
    /// The JSON form.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Listing { folders_listed } => {
                json!({"state": "listing", "folders_listed": folders_listed})
            }
            Self::Reading {
                files_done,
                files_total,
            } => json!({
                "state": "reading",
                "files_done": files_done,
                "files_total": files_total,
            }),
        }
    }
}

/// What the index holds. Paths and shas only, never note text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexState {
    /// The last commit whose whole tree was indexed.
    pub commit: Option<String>,
    /// Every file with vectors.
    pub files: BTreeMap<String, FileEntry>,
    /// A sync pass not yet finished.
    pub pass: Option<Pass>,
    /// The last rebuild request done (see [`rebuild`]).
    pub rebuilt_for: Option<String>,
    /// Notes the last finished pass left out, see [`Pass::skipped`].
    pub skipped: usize,
    /// Vector ids still to delete: of removed files, of sections a file
    /// no longer has, or of a rebuild. Kept until a delete succeeds, so a
    /// failed or postponed delete is done by a later run.
    pub stale: Vec<String>,
    /// True while a rebuild runs whose old state was lost: a file it finds
    /// may have ids no state recorded, swept up to [`SWEEP_SECTIONS`].
    pub sweep: bool,
}

impl IndexState {
    /// How far the pass in progress has come, if there is one.
    pub fn progress(&self) -> Option<Progress> {
        let p = self.pass.as_ref()?;
        Some(match &p.walk {
            Some(w) => Progress::Listing {
                folders_listed: w.listed,
            },
            None => Progress::Reading {
                files_done: p.all.len().saturating_sub(p.todo.len()),
                files_total: p.all.len(),
            },
        })
    }

    /// The state as JSON text.
    pub fn to_text(&self) -> String {
        let files: Map<String, Value> = self
            .files
            .iter()
            .map(|(p, e)| {
                (
                    p.clone(),
                    json!({"sha": e.sha, "sections": e.sections, "commit": e.commit}),
                )
            })
            .collect();
        let pass = self.pass.as_ref().map(|p| {
            let walk = p.walk.as_ref().map(|w| {
                json!({
                    "folders": w.folders,
                    "notes": w.notes,
                    "markers": w.markers,
                    "kept": w.kept,
                    "listed": w.listed,
                })
            });
            json!({
                "target": p.target,
                "all": p.all,
                "todo": p.todo,
                "walk": walk,
                "skipped": p.skipped,
            })
        });
        json!({
            "version": 1,
            "commit": self.commit,
            "files": files,
            "pass": pass,
            "rebuilt_for": self.rebuilt_for,
            "skipped": self.skipped,
            "stale": self.stale,
            "sweep": self.sweep,
        })
        .to_string()
    }

    /// Reads the state. `None` when the text is not a state of version 1.
    pub fn from_text(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        if v.get("version")?.as_u64()? != 1 {
            return None;
        }
        let opt = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let mut files = BTreeMap::new();
        for (p, e) in v.get("files")?.as_object()? {
            files.insert(
                p.clone(),
                FileEntry {
                    sha: e.get("sha")?.as_str()?.to_owned(),
                    // No count recorded: unknown, so a later embed of the
                    // file sweeps up to SWEEP_SECTIONS.
                    sections: match e.get("sections") {
                        None | Some(Value::Null) => SWEEP_SECTIONS,
                        Some(n) => usize::try_from(n.as_u64()?).ok()?,
                    },
                    commit: e.get("commit")?.as_str()?.to_owned(),
                },
            );
        }
        let list = |x: &Value| -> Option<Vec<String>> {
            x.as_array()?
                .iter()
                .map(|s| s.as_str().map(str::to_owned))
                .collect()
        };
        let count = |x: Option<&Value>| {
            x.and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0)
        };
        let pass = match v.get("pass") {
            Some(Value::Null) | None => None,
            Some(p) => Some(Pass {
                target: p.get("target")?.as_str()?.to_owned(),
                all: list(p.get("all")?)?,
                todo: list(p.get("todo")?)?,
                skipped: count(p.get("skipped")),
                walk: match p.get("walk") {
                    // A state saved before the walk could be resumed.
                    Some(Value::Null) | None => None,
                    Some(w) => Some(Walk {
                        folders: list(w.get("folders")?)?,
                        notes: list(w.get("notes")?)?,
                        markers: list(w.get("markers")?)?.into_iter().collect(),
                        kept: list(w.get("kept")?)?,
                        listed: usize::try_from(w.get("listed")?.as_u64()?).ok()?,
                    }),
                },
            }),
        };
        Some(Self {
            commit: opt("commit"),
            files,
            pass,
            rebuilt_for: opt("rebuilt_for"),
            skipped: count(v.get("skipped")),
            stale: match v.get("stale") {
                Some(Value::Null) | None => Vec::new(),
                Some(x) => list(x)?,
            },
            sweep: v.get("sweep").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// The id of section `n` of `path`: the git sha1 of the path and the
/// number, at most 50 bytes (Vectorize allows 64).
pub fn vector_id(path: &str, n: usize) -> String {
    let mut h = sha1_smol::Sha1::new();
    h.update(path.as_bytes());
    format!("{}-{n}", h.digest())
}

/// One section of a note.
#[derive(Clone, PartialEq, Eq)]
pub struct Section {
    /// The heading line, trimmed, or empty for the lines before the first
    /// heading.
    pub heading: String,
    /// The first line, from 1.
    pub first_line: usize,
    /// The last line, from 1.
    pub last_line: usize,
    /// The text sent to the embedder, at most [`MAX_EMBED_BYTES`].
    pub text: String,
}

impl fmt::Debug for Section {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Section")
            .field("first_line", &self.first_line)
            .field("last_line", &self.last_line)
            .finish()
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The first [`MAX_EMBED_BYTES`] of a text sent to the embedder.
pub(crate) fn cut_for_embedding(mut t: String) -> String {
    t.truncate(floor_boundary(&t, MAX_EMBED_BYTES));
    t
}

/// The sections of a note. Blank sections before the first heading are
/// left out.
pub fn sections(path: &str, content: &str) -> Vec<Section> {
    let lines = markdown::lines_of(content);
    let hs = markdown::headings(&lines);
    let mut out = Vec::new();
    let cut = cut_for_embedding;
    let first = hs.first().map_or(lines.len(), |h| h.line);
    let pre = lines[..first].join("\n");
    if !pre.trim().is_empty() {
        out.push(Section {
            heading: String::new(),
            first_line: 1,
            last_line: first,
            text: cut(format!("{path}\n{pre}")),
        });
    }
    for h in &hs {
        let end = markdown::section_end(&hs, h, lines.len());
        out.push(Section {
            heading: h.text.clone(),
            first_line: h.line + 1,
            last_line: end,
            text: cut(format!("{path}\n{}", lines[h.line..end].join("\n"))),
        });
    }
    out
}

fn is_archive(s: &str) -> bool {
    !cfg!(feature = "break_search_archive") && s.eq_ignore_ascii_case("archive")
}

/// True when a path may ever be indexed: a markdown file, no dot segment,
/// no archive folder.
pub fn path_indexable(path: &str) -> bool {
    let seg: Vec<&str> = path.split('/').collect();
    path.ends_with(".md")
        && !seg.iter().any(|s| s.is_empty() || s.starts_with('.'))
        && !seg[..seg.len() - 1].iter().any(|s| is_archive(s))
}

/// Every folder above `path`, the root as `""`.
pub(crate) fn folders_above(path: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let seg: Vec<&str> = path.split('/').collect();
    for i in 1..seg.len() {
        out.push(seg[..i].join("/"));
    }
    out
}

/// True when `path` lies in a folder that holds a marker, or below one.
fn under_marker(markers: &BTreeSet<String>, path: &str) -> bool {
    if cfg!(feature = "break_search_sensitive") {
        return false;
    }
    folders_above(path).iter().any(|f| markers.contains(f))
}

/// The budget of storage requests of one answer: each folder above a note
/// and each note costs one, once, as the GitHub adapter reads them. Spent
/// before the read, so a note that is dropped counts too.
pub(crate) struct Reads {
    max: usize,
    seen: BTreeSet<String>,
}

impl Reads {
    /// A budget of `max` requests, none spent.
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            seen: BTreeSet::new(),
        }
    }

    /// Spends what reading `path` and the markers above it costs. False,
    /// with nothing spent, when it does not fit.
    pub(crate) fn spend(&mut self, path: &str) -> bool {
        let mut new = folders_above(path);
        new.push(path.to_owned());
        new.retain(|p| !self.seen.contains(p));
        if self.seen.len() + new.len() > self.max {
            return false;
        }
        self.seen.extend(new);
        true
    }
}

/// True when the index gave all the sections it may and each is near, so
/// more near ones may lie behind them.
pub(crate) fn ran_out(matches: &[Match]) -> bool {
    matches.len() >= QUERY_TOP_K
        && matches.iter().all(|m| m.score > 0.0)
        && !cfg!(feature = "break_search_nearest")
}

fn marker_path(folder: &str) -> String {
    if folder.is_empty() {
        seal::MARKER.to_owned()
    } else {
        format!("{folder}/{}", seal::MARKER)
    }
}

/// True when the text is an encrypted file or looks like one.
pub(crate) fn sealed(content: &str) -> bool {
    !cfg!(feature = "break_search_sealed") && !matches!(seal::parse_file(content), FileForm::Plain)
}

fn storage(e: StorageError) -> SearchError {
    SearchError::Storage(e)
}

/// The metadata JSON of one section. Only [`META_KEYS`].
fn metadata(path: &str, s: &Section, commit: &str) -> Value {
    let mut v = Meta {
        path: path.to_owned(),
        first_line: s.first_line,
        last_line: s.last_line,
        commit: commit.to_owned(),
        kind: UnitKind::of(path),
    }
    .to_json();
    if cfg!(feature = "break_search_metadata") {
        v["heading"] = json!(s.heading);
    }
    v
}

/// A note read and cut, ready to embed.
struct Ready {
    path: String,
    sha: String,
    commit: String,
    sections: Vec<Section>,
}

pub(crate) async fn load<V: VectorIndex>(index: &V) -> Result<Option<IndexState>, SearchError> {
    match index.load_state().await? {
        None => Ok(None),
        Some(t) => Ok(Some(
            IndexState::from_text(&t)
                .ok_or(SearchError::Failed("the index state is unreadable"))?,
        )),
    }
}

/// The section count the state knows for `path`, so ids `0..count` may
/// exist. A file the state does not hold has none, except in a rebuild
/// whose old state was lost, where the count is unknown and swept.
fn old_sections(state: &IndexState, path: &str) -> usize {
    match state.files.get(path) {
        Some(e) => e.sections,
        None if state.sweep || cfg!(feature = "break_search_delete_unwritten") => SWEEP_SECTIONS,
        None => 0,
    }
}

/// Deletes the pending ids of `state.stale`, at most `room` calls of at
/// most [`DELETE_BATCH`] ids. An id leaves the list only once its delete
/// succeeded; the rest wait for a later run.
async fn purge<V: VectorIndex>(
    index: &V,
    state: &mut IndexState,
    room: &mut usize,
) -> Result<(), SearchError> {
    while !state.stale.is_empty() && *room > 0 {
        let n = state.stale.len().min(delete_batch());
        index.delete(&state.stale[..n]).await?;
        state.stale.drain(..n);
        *room -= 1;
    }
    Ok(())
}

/// Embeds and stores `ready`, deletes the vectors of `gone` and the extra
/// vectors of files that now have fewer sections, and updates the state.
/// At most `room` delete calls are made; ids past them stay in
/// `state.stale` for a later run.
///
/// Order, so a failure part way never leaves a vector the state forgets
/// and never claims a vector the index does not hold: the ids of `gone`
/// join `state.stale`; the state is saved with, for each file to embed,
/// the larger of its old and new section counts and no sha (so the next
/// sync embeds it again); the pending ids are deleted; then the embed and
/// the upsert; then the state is saved with the files indexed and their
/// unused ids pending, and only then are those deleted. A delete that
/// fails loses nothing: its ids stay pending and the failure is returned
/// beside the count, for the caller to save its own progress first.
async fn apply<E: Embedder, V: VectorIndex>(
    b: &Backend<'_, E, V>,
    state: &mut IndexState,
    ready: Vec<Ready>,
    gone: &[String],
    mut room: usize,
) -> Result<(usize, Option<SearchError>), SearchError> {
    for p in gone {
        if let Some(old) = state.files.remove(p) {
            state
                .stale
                .extend((0..old.sections).map(|n| vector_id(p, n)));
        }
    }
    // An id about to be written again must not be deleted after it.
    let fresh: BTreeSet<String> = ready
        .iter()
        .flat_map(|r| (0..r.sections.len()).map(|n| vector_id(&r.path, n)))
        .collect();
    state.stale.retain(|id| !fresh.contains(id));
    let olds: Vec<usize> = ready.iter().map(|r| old_sections(state, &r.path)).collect();
    if !cfg!(feature = "break_search_state_first") {
        for (r, old) in ready.iter().zip(&olds) {
            state.files.insert(
                r.path.clone(),
                FileEntry {
                    sha: String::new(),
                    sections: (*old).max(r.sections.len()),
                    commit: r.commit.clone(),
                },
            );
        }
    }
    let state_first = !cfg!(feature = "break_search_state_first");
    if (state_first && !ready.is_empty()) || !gone.is_empty() {
        b.index.save_state(&state.to_text()).await?;
    }
    let mut failed = None;
    if !cfg!(feature = "break_search_gone_first")
        && let Err(e) = purge(b.index, state, &mut room).await
    {
        failed = Some(e);
    }
    let texts: Vec<String> = ready
        .iter()
        .flat_map(|r| r.sections.iter().map(|s| s.text.clone()))
        .collect();
    let values = embed_texts(b.embedder, &texts).await?;
    let mut vectors = Vec::with_capacity(values.len());
    let mut it = values.into_iter();
    for r in &ready {
        for (n, s) in r.sections.iter().enumerate() {
            let v = it
                .next()
                .ok_or(SearchError::Failed("the embedder answered a wrong count"))?;
            vectors.push(Vector {
                id: vector_id(&r.path, n),
                values: v,
                metadata: metadata(&r.path, s, &r.commit),
            });
        }
    }
    for chunk in vectors.chunks(UPSERT_BATCH) {
        b.index.upsert(chunk).await?;
    }
    let embedded = vectors.len();
    for (r, old) in ready.into_iter().zip(olds) {
        state
            .stale
            .extend((r.sections.len()..old).map(|n| vector_id(&r.path, n)));
        state.files.insert(
            r.path,
            FileEntry {
                sha: r.sha,
                sections: r.sections.len(),
                commit: r.commit,
            },
        );
    }
    let keep = !cfg!(feature = "break_search_delete_progress");
    if keep && embedded > 0 {
        b.index.save_state(&state.to_text()).await?;
    }
    if failed.is_none()
        && let Err(e) = purge(b.index, state, &mut room).await
    {
        failed = Some(e);
    }
    if !keep && let Some(e) = failed {
        return Err(e);
    }
    Ok((embedded, failed))
}
/// What one sync or rebuild run did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncReport {
    /// The commit fully indexed after the run, if any.
    pub commit: Option<String>,
    /// True when the index now matches that commit.
    pub done: bool,
    /// Sections embedded in this run.
    pub embedded: usize,
    /// Notes this run left out because one note needs more embedder calls
    /// than a whole run can make. They stay unindexed until the budget of
    /// a run grows.
    pub skipped: usize,
}

/// The storage requests a run keeps for the reads and the index calls
/// after the listing: one note read and the calls of one apply. The
/// listing stops this far below the budget, so a run that lists never
/// leaves a pass that cannot move.
const AFTER_WALK: usize = APPLY_CALLS + 1;

/// Lists folders of the pass at `target`, one storage request each, until
/// the folders are done or the budget is. The cursor is `walk`: what it
/// holds survives the run. When the folders are done the notes under a
/// marked folder are cut and the result is the pass's `all` and `todo`.
/// Returns true when the listing is done.
async fn walk_part<S: Storage>(
    store: &S,
    target: &CommitId,
    walk: &mut Walk,
    looks: &mut usize,
    max: usize,
) -> Result<bool, SearchError> {
    let limit = max.saturating_sub(AFTER_WALK);
    if cfg!(feature = "break_search_walk_markers") {
        // Forget what earlier runs found: a note listed before its marker
        // was seen is no longer cut.
        walk.markers.clear();
    }
    if !walk.folders.is_empty() && *looks + 1 > limit {
        // Not one listing fits: the budget is too small to move at all.
        return Err(SearchError::TooLarge);
    }
    while let Some(folder) = walk.folders.last().cloned() {
        if *looks + 1 > limit {
            return Ok(false);
        }
        *looks += 1;
        let entries = store.list(target, &folder).await.map_err(storage)?;
        walk.folders.pop();
        walk.listed += 1;
        for e in entries {
            let path = if folder.is_empty() {
                e.name.clone()
            } else {
                format!("{folder}/{}", e.name)
            };
            match e.kind {
                EntryKind::Folder => {
                    if !e.name.starts_with('.') && !is_archive(&e.name) {
                        walk.folders.push(path);
                    }
                }
                EntryKind::File if e.name == seal::MARKER => {
                    walk.markers.insert(folder.clone());
                }
                EntryKind::File => {
                    if path_indexable(&path) {
                        walk.notes.push(path);
                    }
                }
            }
        }
    }
    Ok(true)
}

/// What the walk found, as the pass's `all` and `todo`.
fn walked(walk: Walk) -> (Vec<String>, Vec<String>) {
    let mut notes = walk.notes;
    notes.retain(|p| !under_marker(&walk.markers, p));
    notes.sort();
    notes.dedup();
    if !cfg!(feature = "break_search_walk_kept") {
        notes.retain(|p| !walk.kept.contains(p));
    }
    let mut all = notes.clone();
    all.extend(walk.kept);
    all.sort();
    all.dedup();
    (all, notes)
}

/// Continues the pass in `state` within `max` storage requests, and saves
/// the state.
async fn step<S: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    b: &Backend<'_, E, V>,
    state: &mut IndexState,
    mut looks: usize,
    max: usize,
) -> Result<SyncReport, SearchError> {
    let Some(pass) = state.pass.clone() else {
        return Ok(SyncReport {
            commit: state.commit.clone(),
            done: true,
            embedded: 0,
            skipped: 0,
        });
    };
    let target = CommitId::new(pass.target.clone());
    let mut pass = pass;
    if let Some(mut walk) = pass.walk.take() {
        let done = walk_part(store, &target, &mut walk, &mut looks, max).await?;
        if done {
            let (all, todo) = walked(walk);
            pass.all = all;
            pass.todo = todo;
        } else {
            pass.walk = Some(walk);
            state.pass = Some(pass);
            b.index.save_state(&state.to_text()).await?;
            return Ok(SyncReport {
                commit: state.commit.clone(),
                done: false,
                embedded: 0,
                skipped: 0,
            });
        }
        state.pass = Some(pass.clone());
    }
    let mut todo = pass.todo.clone();
    let mut ready = Vec::new();
    let mut gone = Vec::new();
    let mut pending_sections: usize = 0;
    let mut pending_bytes: usize = 0;
    // Ids the files read so far will no longer use: their deletes are
    // reserved like the embedder calls.
    let mut pending_unused: usize = 0;
    let mut skipped_now: usize = 0;
    while let Some(path) = todo.first().cloned() {
        // Room for the embedder calls and the index calls of apply.
        let calls = embed_calls_bound(pending_sections, pending_bytes)
            + extra_upserts(pending_sections)
            + delete_calls(pending_unused)
            + APPLY_CALLS;
        if looks + 1 + calls > max {
            break;
        }
        looks += 1;
        let file = store.read(&target, &path).await.map_err(storage)?;
        let Some(file) = file else {
            todo.remove(0);
            gone.push(path);
            continue;
        };
        if sealed(&file.content) {
            todo.remove(0);
            gone.push(path);
            continue;
        }
        if state
            .files
            .get(&path)
            .is_some_and(|e| e.sha == file.sha.as_str())
        {
            todo.remove(0);
            continue;
        }
        let sections = sections(&path, &file.content);
        let added_bytes: usize = sections.iter().map(|s| s.text.len()).sum();
        let unused = old_sections(state, &path).saturating_sub(sections.len());
        // The calls of this file count before it is admitted, not after.
        let need = embed_calls_bound(
            pending_sections + sections.len(),
            pending_bytes + added_bytes,
        ) + extra_upserts(pending_sections + sections.len())
            + delete_calls(pending_unused + unused)
            + APPLY_CALLS;
        if looks + need > max {
            // In an empty run the file needs the head, its own read, its
            // embedder calls and the index calls.
            let alone = 2
                + embed_calls_bound(sections.len(), added_bytes)
                + extra_upserts(sections.len())
                + delete_calls(unused)
                + APPLY_CALLS;
            if alone <= max {
                // It fits a run of its own: the next run takes it.
                break;
            }
            // It can never fit. Leave it out and count it, so the rest of
            // the pass still moves and the status can say so.
            todo.remove(0);
            skipped_now += 1;
            continue;
        }
        todo.remove(0);
        pending_sections += sections.len();
        pending_bytes += added_bytes;
        pending_unused += unused;
        ready.push(Ready {
            path,
            sha: file.sha.as_str().to_owned(),
            commit: pass.target.clone(),
            sections,
        });
    }
    let finished = todo.is_empty();
    if finished && !cfg!(feature = "break_search_removed") {
        let all: BTreeSet<&String> = pass.all.iter().collect();
        gone.extend(state.files.keys().filter(|p| !all.contains(p)).cloned());
    }
    // What is left of the budget goes to deletes: at least those reserved
    // for the files read, and any pending ones it can take.
    let room = if cfg!(feature = "break_search_delete_budget") {
        usize::MAX
    } else {
        max.saturating_sub(
            looks
                + embed_calls_bound(pending_sections, pending_bytes)
                + extra_upserts(pending_sections)
                + APPLY_CALLS,
        )
    };
    let (embedded, failed) = apply(b, state, ready, &gone, room).await?;
    let skipped_total = pass.skipped + skipped_now;
    if finished {
        state.commit = Some(pass.target.clone());
        state.pass = None;
        state.skipped = skipped_total;
        state.sweep = false;
    } else if let Some(p) = state.pass.as_mut() {
        p.todo = todo;
        p.skipped = skipped_total;
    }
    b.index.save_state(&state.to_text()).await?;
    if let Some(e) = failed {
        return Err(e);
    }
    Ok(SyncReport {
        commit: state.commit.clone(),
        done: finished,
        embedded,
        skipped: skipped_now,
    })
}

/// The scheduled sync: brings the index to the branch head, `max` storage
/// requests at a time. A pass started earlier is finished first.
pub async fn sync<S: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    b: &Backend<'_, E, V>,
    max: usize,
) -> Result<SyncReport, SearchError> {
    let mut state = load(b.index).await?.unwrap_or_default();
    let looks = 1;
    let head = store.head().await.map_err(storage)?;
    if state.pass.is_none() {
        if state.commit.as_deref() == Some(head.as_str()) {
            // Deletes an earlier run could not finish are done now: the
            // head, the load and the save leave the rest for them.
            if !state.stale.is_empty() {
                let mut room = max.saturating_sub(looks + 2);
                let r = purge(b.index, &mut state, &mut room).await;
                b.index.save_state(&state.to_text()).await?;
                r?;
            }
            return Ok(SyncReport {
                commit: state.commit,
                done: true,
                embedded: 0,
                skipped: 0,
            });
        }
        state.pass = Some(Pass {
            target: head.as_str().to_owned(),
            all: Vec::new(),
            todo: Vec::new(),
            walk: Some(Walk::start()),
            skipped: 0,
        });
    }
    step(store, b, &mut state, looks, max).await
}

/// Rebuilds the index from git at `at`: deletes every vector the state
/// knows and starts a pass at `at`, which later sync runs finish. `token`
/// names the request, so the same request runs once.
pub async fn rebuild<S: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    b: &Backend<'_, E, V>,
    at: &CommitId,
    token: &str,
    max: usize,
) -> Result<SyncReport, SearchError> {
    let loaded = load(b.index).await?;
    let had_state = loaded.is_some();
    let old = loaded.unwrap_or_default();
    if old.rebuilt_for.as_deref() == Some(token) {
        return sync(store, b, max).await;
    }
    // Every id the old state knows waits to be deleted, within the budget
    // of the runs that follow.
    let mut stale = old.stale.clone();
    stale.extend(
        old.files
            .iter()
            .flat_map(|(p, e)| (0..e.sections).map(move |n| vector_id(p, n))),
    );
    let mut state = IndexState {
        commit: None,
        files: BTreeMap::new(),
        pass: Some(Pass {
            target: at.as_str().to_owned(),
            all: Vec::new(),
            todo: Vec::new(),
            walk: Some(Walk::start()),
            skipped: 0,
        }),
        rebuilt_for: Some(token.to_owned()),
        skipped: 0,
        stale,
        sweep: !had_state && !cfg!(feature = "break_search_rebuild_sweep"),
    };
    step(store, b, &mut state, 0, max).await
}

/// Re-embeds `paths` as they are at `at`, after a write through the
/// server. A path that is gone, not indexable, sealed or under a folder
/// marked sensitive loses its vectors. Does nothing before the first build.
/// The indexed commit does not move: the next sync confirms the rest.
pub async fn reindex<S: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    b: &Backend<'_, E, V>,
    at: &CommitId,
    paths: &[&str],
) -> Result<usize, SearchError> {
    let Some(mut state) = load(b.index).await? else {
        return Ok(0);
    };
    let mut ready = Vec::new();
    let mut gone = Vec::new();
    for path in paths {
        let path = (*path).to_owned();
        if !path_indexable(&path) {
            gone.push(path);
            continue;
        }
        let mut marked = false;
        if !cfg!(feature = "break_search_reindex_sensitive") {
            for f in folders_above(&path) {
                if store
                    .read(at, &marker_path(&f))
                    .await
                    .map_err(storage)?
                    .is_some()
                {
                    marked = true;
                    break;
                }
            }
        }
        if marked {
            gone.push(path);
            continue;
        }
        match store.read(at, &path).await.map_err(storage)? {
            Some(f) if !sealed(&f.content) => {
                let sections = sections(&path, &f.content);
                ready.push(Ready {
                    path,
                    sha: f.sha.as_str().to_owned(),
                    commit: at.as_str().to_owned(),
                    sections,
                });
            }
            _ => gone.push(path),
        }
    }
    // A sync pass in progress walks an older commit: it must not embed
    // these paths again with older text, nor drop a new one at its end.
    if !cfg!(feature = "break_search_reindex_pass")
        && let Some(pass) = state.pass.as_mut()
    {
        let touched: BTreeSet<&str> = paths.iter().copied().collect();
        pass.todo.retain(|p| !touched.contains(p.as_str()));
        pass.all.retain(|p| !touched.contains(p.as_str()));
        pass.all.extend(ready.iter().map(|r| r.path.clone()));
        // The listing is not done: the same holds for what it found, and
        // the notes written meanwhile are kept apart so the pass never
        // reads them at its older commit.
        if let Some(w) = pass.walk.as_mut() {
            w.notes.retain(|p| !touched.contains(p.as_str()));
            w.kept.retain(|p| !touched.contains(p.as_str()));
            w.kept.extend(ready.iter().map(|r| r.path.clone()));
        }
    }
    // A write touches few notes: their deletes are not capped here.
    let (n, failed) = apply(b, &mut state, ready, &gone, usize::MAX).await?;
    b.index.save_state(&state.to_text()).await?;
    if let Some(e) = failed {
        return Err(e);
    }
    Ok(n)
}

/// What a search may include beyond notes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Include {
    /// Run logs under `logs/`.
    pub logs: bool,
    /// Proposals under `users/<login>/proposals/`.
    pub proposals: bool,
}

/// Checks a query.
pub fn check_query(q: &str) -> Result<(), SearchError> {
    if q.trim().is_empty() || q.len() > MAX_QUERY_BYTES || q.chars().any(char::is_control) {
        return Err(SearchError::Query);
    }
    Ok(())
}

/// One hit.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The note.
    pub path: String,
    /// The heading line, read from git, or empty.
    pub heading: String,
    /// First line, from 1.
    pub first_line: usize,
    /// Last line, from 1.
    pub last_line: usize,
    /// The similarity.
    pub score: f32,
    /// The start of the section's text.
    pub snippet: String,
    /// The commit the section was embedded at and read at.
    pub commit: String,
}

impl Hit {
    /// The hit as the tools answer it.
    pub fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "heading": self.heading,
            "first_line": self.first_line,
            "last_line": self.last_line,
            "score": (f64::from(self.score) * 10_000.0).round() / 10_000.0,
            "snippet": self.snippet,
            "commit": self.commit,
        })
    }
}

/// Why an answer of kb_search or kb_related may miss something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The budget of folders and notes read ended it.
    Reads,
    /// The index gives [`QUERY_TOP_K`] sections at most, and too few of
    /// them could be shown.
    Nearest,
    /// The section has text that cannot be compared by words.
    Words,
}

impl Stopped {
    /// The text in the answer. It names no hidden note and no count.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reads => {
                "stopped at the cap of notes read in one call: there may be more results"
            }
            Self::Nearest => {
                "the index gives a fixed number of nearest sections, and they ran out before the answer was full, because sections that are never returned here take places too: there may be more results"
            }
            Self::Words => {
                "this section has text that matching by words cannot compare (only words under 3 characters, or a script written without spaces): related notes may be missing"
            }
        }
    }
}

/// The answer of a search.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// Nearest first, at most [`MAX_RESULTS`].
    pub hits: Vec<Hit>,
    /// The last commit fully indexed.
    pub indexed_commit: Option<String>,
    /// The branch head now.
    pub head: String,
    /// True when the index is behind the head.
    pub behind_head: bool,
    /// Why more hits may exist. `None` when the answer is complete.
    pub stopped: Option<Stopped>,
    /// How far the sync pass in progress has come, when there is one.
    pub sync: Option<Progress>,
    /// Notes the last finished sync left out because they are too large
    /// for one run. A count. Zero when none.
    pub skipped_files: usize,
}

impl Answer {
    /// The JSON answer, without the rules.
    pub fn to_json(&self) -> Value {
        let hits: Vec<Value> = self.hits.iter().map(Hit::to_json).collect();
        let mut v = json!({
            "hits": hits,
            "indexed_commit": self.indexed_commit,
            "head": self.head,
            "behind_head": self.behind_head,
            "complete": self.stopped.is_none(),
        });
        if let Some(s) = self.stopped {
            v["stopped"] = json!(s.as_str());
        }
        if let Some(p) = &self.sync {
            v["sync"] = p.to_json();
        }
        if self.skipped_files > 0 {
            v["skipped_files"] = json!(self.skipped_files);
        }
        v
    }
}

pub(crate) fn snippet(lines: &[&str], first: usize, last: usize, has_heading: bool) -> String {
    let start = if has_heading { first } else { first - 1 };
    let text: Vec<&str> = lines
        .get(start..last.min(lines.len()))
        .unwrap_or(&[])
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    let joined = text.join(" ");
    if joined.len() <= SNIPPET_BYTES {
        return joined;
    }
    let end = floor_boundary(&joined, SNIPPET_BYTES);
    format!("{}...", &joined[..end])
}

/// True when a hit may be shown to `caller` with these options.
fn shown(caller: &Caller, meta: &Meta, include: Include) -> bool {
    if !path_indexable(&meta.path) {
        return false;
    }
    if !caller.may_read(&meta.path) && !cfg!(feature = "break_search_privacy") {
        return false;
    }
    match meta.kind {
        UnitKind::Note => true,
        UnitKind::Log => include.logs || cfg!(feature = "break_search_logs"),
        UnitKind::Proposal => include.proposals || cfg!(feature = "break_search_proposals"),
    }
}

/// Runs one search for `caller`.
pub async fn search<S: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    b: &Backend<'_, E, V>,
    caller: &Caller,
    query: &str,
    include: Include,
) -> Result<Answer, SearchError> {
    check_query(query)?;
    let state = load(b.index).await?.ok_or(SearchError::NotBuilt)?;
    let head = store.head().await.map_err(storage)?;
    let nearest = async {
        let mut v = b.embedder.embed(&[query.to_owned()]).await?;
        let v = v
            .pop()
            .ok_or(SearchError::Failed("the embedder answered nothing"))?;
        b.index.query(&v, QUERY_TOP_K).await
    };
    let matches = match nearest.await {
        Ok(m) => m,
        Err(SearchError::Exhausted) if cfg!(feature = "break_search_exhausted") => Vec::new(),
        Err(e) => return Err(e),
    };
    let cap = if cfg!(feature = "break_search_cap") {
        usize::MAX
    } else {
        MAX_RESULTS
    };
    let mut files: BTreeMap<(String, String), Option<String>> = BTreeMap::new();
    let mut marked: BTreeMap<String, bool> = BTreeMap::new();
    let mut hits = Vec::new();
    let mut seen = BTreeSet::new();
    let mut reads = Reads::new(if cfg!(feature = "break_search_looks") {
        usize::MAX
    } else {
        SEARCH_MAX_LOOKS
    });
    let ran_out = ran_out(&matches);
    let mut stopped = None;
    for m in matches {
        if hits.len() >= cap {
            break;
        }
        let Some(meta) = Meta::from_json(&m.metadata) else {
            continue;
        };
        if !shown(caller, &meta, include) || !seen.insert(m.id.clone()) {
            continue;
        }
        if !reads.spend(&meta.path) {
            stopped = Some(Stopped::Reads);
            break;
        }
        // The index may be older than the head: a folder marked or a file
        // sealed or removed since is never shown, and the text comes from
        // the head, never from the commit the vector was made at.
        if !cfg!(feature = "break_search_head_marker")
            && marked_at(store, &head, &meta.path, &mut marked).await?
        {
            continue;
        }
        let read_at = if cfg!(feature = "break_search_head_read") {
            meta.commit.clone()
        } else {
            head.as_str().to_owned()
        };
        let key = (read_at.clone(), meta.path.clone());
        if !files.contains_key(&key) {
            let at = CommitId::new(read_at.clone());
            let content = match store.read(&at, &meta.path).await {
                Ok(Some(f)) if !sealed(&f.content) => Some(f.content),
                Ok(_) | Err(StorageError::NotFound) => None,
                Err(e) => return Err(storage(e)),
            };
            files.insert(key.clone(), content);
        }
        let Some(Some(content)) = files.get(&key) else {
            continue;
        };
        let lines = markdown::lines_of(content);
        let Some(first) = lines.get(meta.first_line.saturating_sub(1)) else {
            continue;
        };
        let has_heading = markdown::heading_level(first).is_some();
        let heading = if has_heading {
            first.trim().to_owned()
        } else {
            String::new()
        };
        hits.push(Hit {
            snippet: snippet(&lines, meta.first_line, meta.last_line, has_heading),
            path: meta.path,
            heading,
            first_line: meta.first_line,
            last_line: meta.last_line,
            score: m.score,
            commit: read_at,
        });
    }
    if stopped.is_none() && ran_out && hits.len() < MAX_RESULTS {
        stopped = Some(Stopped::Nearest);
    }
    let behind = !cfg!(feature = "break_search_behind")
        && (state.commit.as_deref() != Some(head.as_str()) || state.pass.is_some());
    let sync = state.progress();
    Ok(Answer {
        hits,
        sync,
        skipped_files: state.skipped,
        indexed_commit: state.commit,
        head: head.as_str().to_owned(),
        behind_head: behind,
        stopped,
    })
}

/// True when a folder above `path` holds a marker at `at`. Answers are
/// kept in `seen` by folder.
pub(crate) async fn marked_at<S: Storage>(
    store: &S,
    at: &CommitId,
    path: &str,
    seen: &mut BTreeMap<String, bool>,
) -> Result<bool, SearchError> {
    for f in folders_above(path) {
        let m = match seen.get(&f) {
            Some(m) => *m,
            None => {
                let m = match store.read(at, &marker_path(&f)).await {
                    Ok(x) => x.is_some(),
                    Err(StorageError::NotFound) => false,
                    Err(e) => return Err(storage(e)),
                };
                seen.insert(f, m);
                m
            }
        };
        if m {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The answer when a server has no embedder or index.
pub struct NoEmbedder;

impl Embedder for NoEmbedder {
    async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, SearchError> {
        Err(SearchError::NotConfigured)
    }
}

/// The answer when a server has no index.
pub struct NoIndex;

impl VectorIndex for NoIndex {
    async fn upsert(&self, _: &[Vector]) -> Result<(), SearchError> {
        Err(SearchError::NotConfigured)
    }
    async fn delete(&self, _: &[String]) -> Result<(), SearchError> {
        Err(SearchError::NotConfigured)
    }
    async fn query(&self, _: &[f32], _: usize) -> Result<Vec<Match>, SearchError> {
        Err(SearchError::NotConfigured)
    }
    async fn load_state(&self) -> Result<Option<String>, SearchError> {
        Err(SearchError::NotConfigured)
    }
    async fn save_state(&self, _: &str) -> Result<(), SearchError> {
        Err(SearchError::NotConfigured)
    }
}

/// In memory fakes for the tests: a word hashing embedder and an index.
#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    use super::{Embedder, Match, SearchError, Vector, VectorIndex};
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// Dimensions of the fake embeddings.
    pub const FAKE_DIMENSIONS: usize = 64;

    /// Embeds by hashing lowercase words into buckets. Keeps every text it
    /// was given, so a test can check what left the core.
    #[derive(Default)]
    pub struct FakeEmbedder {
        /// Every text embedded, in order.
        pub seen: RefCell<Vec<String>>,
        /// When set, every call fails as exhausted.
        pub exhausted: Cell<bool>,
        /// Calls made.
        pub calls: Cell<usize>,
        /// When not zero, a call of more texts than this fails as
        /// oversize, as Workers AI refuses a call past its limits.
        pub max_batch: Cell<usize>,
    }

    /// The fake embedding of one text.
    pub fn embed_one(text: &str) -> Vec<f32> {
        let mut v = vec![0f32; FAKE_DIMENSIONS];
        for w in text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2)
        {
            let mut h: u32 = 2_166_136_261;
            for b in w.to_lowercase().bytes() {
                h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
            }
            v[h as usize % FAKE_DIMENSIONS] += 1.0;
        }
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if n > 0.0 {
            v.iter_mut().for_each(|x| *x /= n);
        }
        v
    }

    impl Embedder for FakeEmbedder {
        async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, SearchError> {
            self.calls.set(self.calls.get() + 1);
            if self.exhausted.get() {
                return Err(SearchError::Exhausted);
            }
            let max = self.max_batch.get();
            if max > 0 && texts.len() > max {
                return Err(SearchError::Oversize);
            }
            self.seen.borrow_mut().extend(texts.iter().cloned());
            Ok(texts.iter().map(|t| embed_one(t)).collect())
        }
    }

    /// The most vectors per upsert, as Vectorize from a Worker.
    pub const MAX_BATCH: usize = super::UPSERT_BATCH;
    /// The most ids per delete, see [`super::DELETE_BATCH`].
    pub const MAX_DELETE: usize = super::DELETE_BATCH;
    /// The most nearest vectors one query may ask for with metadata.
    pub const MAX_TOP_K: usize = 50;
    /// The most bytes of one vector's metadata.
    pub const MAX_METADATA_BYTES: usize = 10 * 1024;
    /// The most bytes of one vector id.
    pub const MAX_ID_BYTES: usize = 64;

    /// An index in memory, cosine similarity. It refuses what Vectorize
    /// refuses, so a core change past those limits fails the tests.
    #[derive(Default)]
    pub struct MemoryIndex {
        /// Every vector, by id.
        pub vectors: RefCell<BTreeMap<String, Vector>>,
        /// The saved state text.
        pub state: RefCell<Option<String>>,
        /// When set, every query fails as exhausted.
        pub exhausted: Cell<bool>,
        /// When set, every save of the state fails.
        pub fail_save: Cell<bool>,
        /// When set, every delete fails.
        pub fail_delete: Cell<bool>,
        /// The ids of every delete that succeeded, one list per call.
        pub deleted: RefCell<Vec<Vec<String>>>,
        /// Every call made: upsert, delete, query, load and save.
        pub calls: Cell<usize>,
    }

    impl MemoryIndex {
        fn tick(&self) {
            self.calls.set(self.calls.get() + 1);
        }
    }

    impl VectorIndex for MemoryIndex {
        async fn upsert(&self, vectors: &[Vector]) -> Result<(), SearchError> {
            self.tick();
            if vectors.len() > MAX_BATCH {
                return Err(SearchError::Failed("too many vectors in one upsert"));
            }
            for v in vectors {
                if v.id.len() > MAX_ID_BYTES {
                    return Err(SearchError::Failed("a vector id is too long"));
                }
                if v.metadata.to_string().len() > MAX_METADATA_BYTES {
                    return Err(SearchError::Failed("vector metadata is too large"));
                }
            }
            let mut m = self.vectors.borrow_mut();
            for v in vectors {
                m.insert(v.id.clone(), v.clone());
            }
            Ok(())
        }
        async fn delete(&self, ids: &[String]) -> Result<(), SearchError> {
            self.tick();
            if ids.len() > MAX_DELETE {
                return Err(SearchError::Failed("too many ids in one delete"));
            }
            if self.fail_delete.get() {
                return Err(SearchError::Failed("the fake delete failed"));
            }
            self.deleted.borrow_mut().push(ids.to_vec());
            let mut m = self.vectors.borrow_mut();
            for id in ids {
                m.remove(id);
            }
            Ok(())
        }
        async fn query(&self, vector: &[f32], top_k: usize) -> Result<Vec<Match>, SearchError> {
            self.tick();
            if top_k > MAX_TOP_K {
                return Err(SearchError::Failed("topK past the limit with metadata"));
            }
            if self.exhausted.get() {
                return Err(SearchError::Exhausted);
            }
            let mut out: Vec<Match> = self
                .vectors
                .borrow()
                .values()
                .map(|v| Match {
                    id: v.id.clone(),
                    score: v.values.iter().zip(vector).map(|(a, b)| a * b).sum(),
                    metadata: v.metadata.clone(),
                })
                .collect();
            out.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.id.cmp(&b.id)));
            out.truncate(top_k);
            Ok(out)
        }
        async fn load_state(&self) -> Result<Option<String>, SearchError> {
            self.tick();
            Ok(self.state.borrow().clone())
        }
        async fn save_state(&self, state: &str) -> Result<(), SearchError> {
            self.tick();
            if self.fail_save.get() {
                return Err(SearchError::Failed("the fake state store failed"));
            }
            *self.state.borrow_mut() = Some(state.to_owned());
            Ok(())
        }
    }
}
