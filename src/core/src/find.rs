//! kb_find: exact text search inside one area at one commit.
//!
//! Plain text search: no regular expression, no index, no embeddings. The
//! text is matched byte for byte, letter case included. Each hit names the
//! path, the nearest ATX heading above the line, the line number (from 1)
//! and a short snippet of the line.
//!
//! Two plans, chosen by the platform's setting ([`FindPlan`]):
//!
//! - Free: trees plus blobs. The area is listed folder by folder and each
//!   note is read on its own, one storage request each. When the listings
//!   and the reads together would pass [`FREE_MAX_LOOKS`], the search is
//!   refused before any note is read, with a message that names kb_outline
//!   and kb_read by section.
//! - Paid: the archive. The whole commit comes as one archive
//!   ([`Storage::archive`]) within [`PAID_LIMITS`].
//!
//! The work budget: on Workers the clock does not move while code runs,
//! so the guard counts bytes and requests instead of time. Every limit is
//! checked before the work it bounds, or while it runs, and the search is
//! refused whole when one is passed. A partial result is returned only at
//! the caps on hits and bytes, and then `complete` is false and `stopped`
//! says which cap ended it.
//!
//! Privacy, the same on both plans:
//!
//! - Another person's `users/<folder>/personal/` is never searched and
//!   never returned, in any letter case ([`Caller::may_read`]). An area
//!   inside it is answered exactly like an area that does not exist.
//! - Folders and files whose name starts with a dot are never searched.
//! - `archive/` (any letter case, at any depth) is searched only when the
//!   area itself is inside an archive folder.
//! - `logs/` (the top level run logs, any letter case) is searched only when
//!   the area is `logs` itself or inside it. Logs are noise for a question
//!   about notes.
//! - A folder marked sensitive (it, or a folder above it, holds the marker
//!   `.sensitive`) is never searched, encrypted or not; its notes are
//!   counted in `skipped_sensitive`. A note that is still an encrypted
//!   file, or that cannot be decrypted, is skipped and counted the same
//!   way. Read such a note with kb_read.

use crate::caller::Caller;
use crate::commit;
use crate::markdown;
use crate::path::ReadRule;
use crate::seal::{self, FileForm};
use crate::storage::{ArchiveLimits, CommitId, Entry, EntryKind, Storage, StorageError};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt;

/// The most bytes of the text searched for. Invented.
pub const MAX_FIND_TEXT_BYTES: usize = 200;

/// The most hits in one answer. Invented.
pub const MAX_HITS: usize = 50;

/// The most bytes of paths, headings and snippets in one answer, together.
/// Invented.
pub const MAX_HIT_BYTES: usize = 16 * 1024;

/// The most bytes of one snippet, before the marks of a cut. Invented.
pub const SNIPPET_BYTES: usize = 160;

/// Free plan: the most storage requests one search may make, folder
/// listings and note reads together. Invented. A cold tool call spends
/// about ten requests on the grant, the head and the rules, so 22 keeps a
/// whole kb_find within two thirds of the free plan's 50 subrequests.
pub const FREE_MAX_LOOKS: usize = 22;

/// Free plan: the most bytes of notes one search reads. Invented; it keeps
/// the scan far below the free plan's 10 ms of CPU.
pub const FREE_MAX_SCAN_BYTES: u64 = 2 * 1024 * 1024;

/// Paid plan: the archive limits. Invented, unmeasured. The packed size
/// and the unpacked size bound the CPU of decompression (the Workers Paid
/// plan allows 30 seconds of CPU by default). Memory per call is about the
/// packed body plus the kept files (the unpacked stream is never held
/// whole): 24 MiB at these limits, well under half of a 128 MB isolate.
pub const PAID_LIMITS: ArchiveLimits = ArchiveLimits {
    max_packed_bytes: 16 * 1024 * 1024,
    max_unpacked_bytes: 64 * 1024 * 1024,
    max_kept_bytes: 8 * 1024 * 1024,
    max_kept_files: 5_000,
};

/// How kb_find reads an area, from the platform setting KB_FIND_PLAN.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FindPlan {
    /// The Workers Free plan: trees plus blobs, small areas only.
    #[default]
    Free,
    /// The Workers Paid plan: one archive of the commit.
    Paid,
}

impl FindPlan {
    /// `free` or `paid`, exactly. Anything else is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "free" => Some(Self::Free),
            "paid" => Some(Self::Paid),
            _ => None,
        }
    }

    /// The name, as the setting spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Paid => "paid",
        }
    }
}

/// Why a search was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindRefusal {
    /// The text is empty, too long, or holds a line break or a control
    /// character.
    Text,
    /// The area breaks the folder form of the read rule.
    Area(ReadRule),
    /// The area does not exist at that commit, or the caller may not read
    /// it. The two are one answer.
    AreaNotFound,
    /// Free plan: the area needs more requests than [`FREE_MAX_LOOKS`].
    TooLargeForFree,
    /// A size or work limit would be passed.
    OverBudget,
}

/// The pointer every refusal for size gives.
const SMALLER: &str =
    "search a smaller area, or read the router, then kb_outline and kb_read by section";

impl fmt::Display for FindRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FindRefusal::Text => write!(
                f,
                "text must hold 1 to {MAX_FIND_TEXT_BYTES} bytes on one line, with no control character"
            ),
            FindRefusal::Area(rule) => write!(f, "area refused: {rule}"),
            FindRefusal::AreaNotFound => f.write_str("the area does not exist at that commit"),
            FindRefusal::TooLargeForFree => write!(
                f,
                "the area is too large for search on the free plan (more than {FREE_MAX_LOOKS} reads); {SMALLER}"
            ),
            FindRefusal::OverBudget => write!(
                f,
                "the area is too large to search within this server's limits; {SMALLER}"
            ),
        }
    }
}

/// One hit.
#[derive(Clone, PartialEq, Eq)]
pub struct Hit {
    /// The note, from the repository root.
    pub path: String,
    /// The nearest ATX heading at or above the line, empty when none.
    pub heading: String,
    /// The line number, from 1.
    pub line: usize,
    /// The line, or a part of it around the match.
    pub snippet: String,
}

impl fmt::Debug for Hit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hit")
            .field("path", &self.path)
            .field("line", &self.line)
            .finish()
    }
}

/// The cap a search stopped at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// [`MAX_HITS`].
    Hits,
    /// [`MAX_HIT_BYTES`].
    Bytes,
}

/// What a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The commit searched.
    pub commit: CommitId,
    /// The area, as normalised (no trailing slash; empty for the root).
    pub area: String,
    /// The hits, by path and line.
    pub hits: Vec<Hit>,
    /// `None` when every note of the area was searched to the end.
    pub stopped: Option<Stopped>,
    /// Notes searched.
    pub files_searched: usize,
    /// Notes left out because they lie in a folder marked sensitive, are
    /// encrypted, or cannot be decrypted.
    pub skipped_sensitive: usize,
}

impl Found {
    /// The JSON of the answer, without the rules.
    pub fn to_json(&self, plan: FindPlan) -> Value {
        let complete = self.stopped.is_none() || cfg!(feature = "break_find_complete_flag");
        let hits: Vec<Value> = self
            .hits
            .iter()
            .map(|h| json!({ "path": h.path, "heading": h.heading, "line": h.line, "snippet": h.snippet }))
            .collect();
        let mut v = json!({
            "commit": self.commit.as_str(),
            "area": self.area,
            "plan": plan.as_str(),
            "hits": hits,
            "complete": complete,
            "files_searched": self.files_searched,
            "skipped_sensitive": self.skipped_sensitive,
        });
        if let (Some(s), false) = (self.stopped, complete)
            && let Some(m) = v.as_object_mut()
        {
            let why = match s {
                Stopped::Hits => format!(
                    "stopped at the cap of {MAX_HITS} hits: more matches may exist; search a smaller area or a longer text"
                ),
                Stopped::Bytes => format!(
                    "stopped at the cap of {MAX_HIT_BYTES} bytes of hits: more matches may exist; search a smaller area or a longer text"
                ),
            };
            m.insert("stopped".to_owned(), json!(why));
        }
        v
    }
}

/// Checks the text searched for.
pub fn check_text(text: &str) -> Result<(), FindRefusal> {
    if cfg!(feature = "break_find_text_rule") {
        return Ok(());
    }
    let ok = !text.is_empty()
        && text.len() <= MAX_FIND_TEXT_BYTES
        && !text
            .chars()
            .any(|c| c.is_control() || commit::is_separator(c) || commit::is_format(c));
    if ok { Ok(()) } else { Err(FindRefusal::Text) }
}

/// Checks the area: a folder by the read rule (no `.md` needed), or the
/// root as an empty text. One trailing slash is dropped.
pub fn check_area(area: &str) -> Result<String, FindRefusal> {
    let area = area.strip_suffix('/').unwrap_or(area);
    if cfg!(feature = "break_find_area_rule") || area.is_empty() {
        return Ok(area.to_owned());
    }
    if area.len() > 1024 {
        return Err(FindRefusal::Area(ReadRule::Length));
    }
    if area.contains('\\') {
        return Err(FindRefusal::Area(ReadRule::Backslash));
    }
    if area
        .chars()
        .any(|c| c.is_control() || commit::is_format(c) || commit::is_separator(c))
    {
        return Err(FindRefusal::Area(ReadRule::Control));
    }
    for seg in area.split('/') {
        if seg.is_empty() {
            return Err(FindRefusal::Area(ReadRule::EmptySegment));
        }
        if seg.starts_with('.') {
            return Err(FindRefusal::Area(ReadRule::DotSegment));
        }
    }
    Ok(area.to_owned())
}

/// True when a folder segment is named archive, in any letter case.
fn is_archive_segment(s: &str) -> bool {
    if cfg!(feature = "break_find_archive_case") {
        s == "archive"
    } else {
        s.eq_ignore_ascii_case("archive")
    }
}

/// True when the first segment of `path` is the logs folder, in any
/// letter case.
pub(crate) fn is_logs_top(path: &str) -> bool {
    path.split('/')
        .next()
        .is_some_and(|top| top.eq_ignore_ascii_case(crate::path::LOGS_FOLDER))
}

/// The rules of what a search may look at, for one caller and one area.
struct Scope<'a> {
    caller: &'a Caller,
    area: &'a str,
    in_archive: bool,
    in_logs: bool,
    in_proposals: bool,
}

impl<'a> Scope<'a> {
    fn new(caller: &'a Caller, area: &'a str) -> Self {
        let in_archive = area.split('/').any(is_archive_segment);
        let in_logs = is_logs_top(area);
        let in_proposals = crate::path::is_proposals_path(&format!("{area}/x.md"));
        Self {
            caller,
            area,
            in_archive,
            in_logs,
            in_proposals,
        }
    }

    /// True when `path` lies under the area.
    fn under(&self, path: &str) -> bool {
        self.area.is_empty()
            || path
                .strip_prefix(self.area)
                .is_some_and(|rest| rest.starts_with('/'))
    }

    /// True when the caller may read the area at all.
    fn area_readable(&self) -> bool {
        if cfg!(feature = "break_find_area_private") || self.area.is_empty() {
            return true;
        }
        self.caller.may_read(&format!("{}/x.md", self.area))
    }

    /// True when a folder may be entered: not a dot folder, not another
    /// person's personal folder, not archive unless the area is in one.
    fn folder_ok(&self, folder: &str) -> bool {
        self.path_ok(&format!("{folder}/x.md"))
    }

    /// True when a note may be searched, wherever it was found.
    fn path_ok(&self, path: &str) -> bool {
        if !path.ends_with(".md") || !self.under(path) {
            return false;
        }
        let segments: Vec<&str> = path.split('/').collect();
        if segments.iter().any(|s| s.starts_with('.')) && !cfg!(feature = "break_find_dot") {
            return false;
        }
        let folders = &segments[..segments.len() - 1];
        if !self.in_logs && is_logs_top(path) && !cfg!(feature = "break_find_logs") {
            return false;
        }
        if !self.in_proposals
            && crate::path::is_proposals_path(path)
            && !cfg!(feature = "break_find_proposals")
        {
            return false;
        }
        if !self.in_archive
            && folders.iter().any(|s| is_archive_segment(s))
            && !cfg!(feature = "break_find_archive")
        {
            return false;
        }
        self.caller.may_read(path) || cfg!(feature = "break_find_personal")
    }
}

/// The folder of a path: everything before the last slash, or the root.
fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(f, _)| f)
}

/// True when `folder` or a folder above it holds a marker.
fn marked(markers: &BTreeSet<String>, folder: &str) -> bool {
    if cfg!(feature = "break_find_sensitive") {
        return false;
    }
    if markers.contains("") {
        return true;
    }
    let mut at = 0;
    loop {
        let end = folder[at..].find('/').map_or(folder.len(), |i| at + i);
        if markers.contains(&folder[..end]) {
            return true;
        }
        if end == folder.len() {
            return false;
        }
        at = end + 1;
    }
}

/// Every folder from the root down to `area`, the root as `""`.
fn ancestors_and_self(area: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    if area.is_empty() {
        return out;
    }
    let mut at = 0;
    loop {
        let end = area[at..].find('/').map_or(area.len(), |i| at + i);
        out.push(area[..end].to_owned());
        if end == area.len() {
            return out;
        }
        at = end + 1;
    }
}

/// Sees every note a search may look at, one by one.
pub(crate) trait Visit {
    /// One note. Returns false to stop.
    fn note(&mut self, path: &str, content: &str) -> bool;

    /// Free plan: the most bytes of notes read for this visitor.
    fn free_scan_bytes(&self) -> u64 {
        FREE_MAX_SCAN_BYTES
    }
}

impl Visit for Collector<'_> {
    fn note(&mut self, path: &str, content: &str) -> bool {
        self.search(path, content)
    }
}

/// Collects hits as notes are searched, up to the caps.
struct Collector<'t> {
    text: &'t str,
    hits: Vec<Hit>,
    bytes: usize,
    stopped: Option<Stopped>,
}

impl<'t> Collector<'t> {
    fn new(text: &'t str) -> Self {
        Self {
            text,
            hits: Vec::new(),
            bytes: 0,
            stopped: None,
        }
    }

    /// Searches one note. Returns false once a cap was reached.
    fn search(&mut self, path: &str, content: &str) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        if !content.contains(self.text) {
            return true;
        }
        let lines: Vec<&str> = content.split('\n').collect();
        let heads = markdown::headings(&lines);
        for (i, line) in lines.iter().enumerate() {
            let Some(pos) = line.find(self.text) else {
                continue;
            };
            let heading = heads
                .iter()
                .rev()
                .find(|h| h.line <= i)
                .map(|h| cut(&h.text))
                .unwrap_or_default();
            let hit = Hit {
                path: path.to_owned(),
                heading,
                line: i + 1,
                snippet: snippet(line.trim_end_matches('\r'), pos, self.text.len()),
            };
            if self.hits.len() >= MAX_HITS && !cfg!(feature = "break_find_hits_cap") {
                self.stopped = Some(Stopped::Hits);
                return false;
            }
            let cost = hit.path.len() + hit.heading.len() + hit.snippet.len();
            if self.bytes + cost > MAX_HIT_BYTES && !cfg!(feature = "break_find_bytes_cap") {
                self.stopped = Some(Stopped::Bytes);
                return false;
            }
            self.bytes += cost;
            self.hits.push(hit);
        }
        true
    }
}

/// The largest char boundary of `s` at or below `i`.
fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The line, or [`SNIPPET_BYTES`] of it around the match at `pos`, with
/// `...` where it was cut.
fn snippet(line: &str, pos: usize, len: usize) -> String {
    if line.len() <= SNIPPET_BYTES {
        return line.to_owned();
    }
    let room = SNIPPET_BYTES.saturating_sub(len) / 2;
    let start = floor_boundary(line, pos.saturating_sub(room));
    let end = floor_boundary(line, (start + SNIPPET_BYTES).max(pos + len));
    let mut out = String::new();
    if start > 0 {
        out.push_str("...");
    }
    out.push_str(&line[start..end]);
    if end < line.len() {
        out.push_str("...");
    }
    out
}

/// True when a note's text is still an encrypted file or looks like one.
fn sealed(content: &str) -> bool {
    !cfg!(feature = "break_find_sealed") && !matches!(seal::parse_file(content), FileForm::Plain)
}

/// Runs one search. `area` and `text` are already checked. The commit is
/// checked first, the same way for every area, so an area the caller may
/// not read gets exactly the answer of an area that does not exist.
pub async fn find<S: Storage>(
    store: &S,
    plan: FindPlan,
    caller: &Caller,
    text: &str,
    area: &str,
    at: &CommitId,
) -> Result<Found, FindError> {
    let mut collector = Collector::new(text);
    let mut found = visit(store, plan, caller, area, at, &mut collector).await?;
    found.hits = collector.hits;
    found.stopped = collector.stopped;
    Ok(found)
}

/// Shows `visitor` every note of `area` that `caller` may search, under the
/// limits of `plan`. Every rule of a search is here, so kb_related's
/// matching by words holds the same ones. The answer has no hits.
pub(crate) async fn visit<S: Storage, V: Visit>(
    store: &S,
    plan: FindPlan,
    caller: &Caller,
    area: &str,
    at: &CommitId,
    visitor: &mut V,
) -> Result<Found, FindError> {
    let scope = Scope::new(caller, area);
    let root = match store.list(at, "").await {
        Ok(r) => r,
        Err(StorageError::NotFound) => return Err(FindError::CommitNotFound),
        Err(e) => return Err(FindError::Storage(e)),
    };
    if !scope.area_readable() {
        if cfg!(feature = "break_find_area_answer") {
            return Err(FindError::Storage(StorageError::NotFound));
        }
        return Err(FindRefusal::AreaNotFound.into());
    }
    let mut found = Found {
        commit: at.clone(),
        area: area.to_owned(),
        hits: Vec::new(),
        stopped: None,
        files_searched: 0,
        skipped_sensitive: 0,
    };
    let plan = if cfg!(feature = "break_find_plan") {
        FindPlan::Paid
    } else {
        plan
    };
    let mut markers = BTreeSet::new();
    if root.iter().any(|e| e.name == seal::MARKER) {
        markers.insert(String::new());
    }
    match plan {
        FindPlan::Free => free(store, &scope, at, &root, &mut markers, &mut found, visitor).await?,
        FindPlan::Paid => paid(store, &scope, at, &mut markers, &mut found, visitor).await?,
    }
    Ok(found)
}

/// Why a search failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindError {
    /// The search itself was refused.
    Refused(FindRefusal),
    /// The commit does not exist.
    CommitNotFound,
    /// The storage failed.
    Storage(StorageError),
}

impl From<FindRefusal> for FindError {
    fn from(r: FindRefusal) -> Self {
        FindError::Refused(r)
    }
}

/// Maps a storage error of the area's reads: a passed limit is a refusal.
fn storage(e: StorageError) -> FindError {
    match e {
        StorageError::OverBudget => FindRefusal::OverBudget.into(),
        e => FindError::Storage(e),
    }
}

/// Free plan: list the area folder by folder, then read each note.
async fn free<S: Storage, V: Visit>(
    store: &S,
    scope: &Scope<'_>,
    at: &CommitId,
    root: &[Entry],
    markers: &mut BTreeSet<String>,
    found: &mut Found,
    visitor: &mut V,
) -> Result<(), FindError> {
    let limit = if cfg!(feature = "break_find_free_limit") {
        usize::MAX
    } else {
        FREE_MAX_LOOKS
    };
    // The root was listed once already, for the commit check.
    let mut looks = 1usize;
    let chain = ancestors_and_self(scope.area);
    let mut files: Vec<String> = Vec::new();
    let mut queue: Vec<String> = Vec::new();
    for (i, folder) in chain.iter().enumerate().skip(1) {
        looks += 1;
        let entries = match store.list(at, folder).await {
            Ok(e) => e,
            Err(StorageError::NotFound) => return Err(FindRefusal::AreaNotFound.into()),
            Err(e) => return Err(storage(e)),
        };
        if entries.iter().any(|e| e.name == seal::MARKER) {
            markers.insert(folder.clone());
        }
        if i == chain.len() - 1 {
            queue.extend(sub_entries(folder, &entries, &mut files));
        }
    }
    if scope.area.is_empty() {
        queue.extend(sub_entries("", root, &mut files));
    }
    while let Some(folder) = queue.pop() {
        if !scope.folder_ok(&folder) {
            continue;
        }
        looks += 1;
        if looks + files.len() > limit {
            return Err(FindRefusal::TooLargeForFree.into());
        }
        let entries = store.list(at, &folder).await.map_err(storage)?;
        if entries.iter().any(|e| e.name == seal::MARKER) {
            markers.insert(folder.clone());
        }
        queue.extend(sub_entries(&folder, &entries, &mut files));
    }
    files.retain(|p| scope.path_ok(p));
    files.sort();
    let (sensitive, searched): (Vec<String>, Vec<String>) = files
        .into_iter()
        .partition(|p| marked(markers, folder_of(p)));
    found.skipped_sensitive += sensitive.len();
    if looks + searched.len() > limit {
        return Err(FindRefusal::TooLargeForFree.into());
    }
    let mut texts = Vec::new();
    let mut bytes = 0u64;
    for path in searched {
        match store.read(at, &path).await {
            Ok(Some(f)) => {
                bytes += f.content.len() as u64;
                if bytes > visitor.free_scan_bytes() && !cfg!(feature = "break_find_scan_budget") {
                    return Err(FindRefusal::OverBudget.into());
                }
                texts.push((path, f.content));
            }
            Ok(None) | Err(StorageError::NotAFile) => {}
            Err(StorageError::Encryption(_)) => found.skipped_sensitive += 1,
            Err(e) => return Err(storage(e)),
        }
    }
    for (path, content) in texts {
        if sealed(&content) {
            found.skipped_sensitive += 1;
            continue;
        }
        found.files_searched += 1;
        if !visitor.note(&path, &content) {
            break;
        }
    }
    Ok(())
}

/// The files of a listing go to `files`; its folders are returned.
fn sub_entries(folder: &str, entries: &[Entry], files: &mut Vec<String>) -> Vec<String> {
    let join = |name: &str| {
        if folder.is_empty() {
            name.to_owned()
        } else {
            format!("{folder}/{name}")
        }
    };
    let mut folders = Vec::new();
    for e in entries {
        match e.kind {
            EntryKind::File => files.push(join(&e.name)),
            EntryKind::Folder => folders.push(join(&e.name)),
        }
    }
    folders
}

/// Paid plan: one archive of the commit, then the same filters.
async fn paid<S: Storage, V: Visit>(
    store: &S,
    scope: &Scope<'_>,
    at: &CommitId,
    markers: &mut BTreeSet<String>,
    found: &mut Found,
    visitor: &mut V,
) -> Result<(), FindError> {
    if !scope.area.is_empty() {
        match store.list(at, scope.area).await {
            Ok(_) => {}
            Err(StorageError::NotFound) => return Err(FindRefusal::AreaNotFound.into()),
            Err(e) => return Err(storage(e)),
        }
    }
    let chain = ancestors_and_self(scope.area);
    let keep = |p: &str| {
        if p.rsplit('/').next() == Some(seal::MARKER) {
            let folder = folder_of(p);
            return chain.iter().any(|c| c == folder) || scope.under(p);
        }
        scope.path_ok(p)
    };
    let limits = if cfg!(feature = "break_find_paid_limits") {
        ArchiveLimits {
            max_packed_bytes: u64::MAX,
            max_unpacked_bytes: u64::MAX,
            max_kept_bytes: u64::MAX,
            max_kept_files: usize::MAX,
        }
    } else {
        PAID_LIMITS
    };
    let files = match store.archive(at, &keep, &limits).await {
        Ok(f) => f,
        Err(StorageError::NotFound) => return Err(FindError::CommitNotFound),
        Err(e) => return Err(storage(e)),
    };
    for f in &files {
        if f.path.rsplit('/').next() == Some(seal::MARKER) {
            markers.insert(folder_of(&f.path).to_owned());
        }
    }
    for f in files {
        // The filter runs again here: the store's archive is not trusted
        // to have applied it.
        if !scope.path_ok(&f.path) && !cfg!(feature = "break_find_paid_recheck") {
            continue;
        }
        if marked(markers, folder_of(&f.path)) {
            found.skipped_sensitive += 1;
            continue;
        }
        let Ok(content) = String::from_utf8(f.content) else {
            continue;
        };
        if sealed(&content) {
            found.skipped_sensitive += 1;
            continue;
        }
        found.files_searched += 1;
        if !visitor.note(&f.path, &content) {
            break;
        }
    }
    Ok(())
}

/// A heading cut to [`SNIPPET_BYTES`], with `...` where it was cut.
fn cut(heading: &str) -> String {
    if heading.len() <= SNIPPET_BYTES {
        return heading.to_owned();
    }
    format!("{}...", &heading[..floor_boundary(heading, SNIPPET_BYTES)])
}
