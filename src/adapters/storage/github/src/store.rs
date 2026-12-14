//! The GitHub store: kb-core's [`Storage`] for one branch of one repository,
//! through the Git Data API.
//!
//! Reads walk the Git Data API: the commit gives its tree, each folder is
//! one tree, and a file is one blob. The contents API would answer a read
//! in one request, but it follows a symbolic link to the file it points at
//! (so a link could show a file outside the path asked for), it answers 404
//! both for a missing file and for a missing commit, and it lists at most
//! 1,000 entries of a folder. Trees and blobs have none of these problems,
//! and they are the same API the commit uses. Trees and the tree of each
//! commit are cached by sha inside one store, which is always correct
//! because git objects never change. The platform makes one store per
//! incoming request, so a cache lives for one request only.
//!
//! Links and submodules are refused, never followed: reading one is
//! `StorageError::NotAFile`, a read or a listing never descends into a submodule, and
//! a commit that would replace, delete or write under one is refused
//! before anything is written.
//!
//! Commits carry the author set with [`GitHubStore::with_author`], or no
//! author at all, and then GitHub uses the token's account.
//!
//! The commit, in this order. Nothing is written before every check passed.
//!
//! 1. Refuse an empty change list.
//! 2. `GET git/ref/heads/<branch>`: refuse with `BranchMoved` unless the
//!    branch points at the expected parent.
//! 3. `GET git/commits/<parent>`: the parent's tree.
//! 4. `GET git/trees/<tree>?recursive=1`: every path of the parent. Check
//!    every change against it: a Delete names a regular file, no change
//!    touches a link or a submodule, no path is a file in the parent or the
//!    result and a folder in either (so no path changes kind in one
//!    commit), and no new path equals another path of the parent ignoring
//!    ASCII case. A truncated answer is refused.
//! 5. `POST git/trees` with `base_tree` and the content inline.
//! 6. `POST git/commits` with the message and the one parent. The answer
//!    must name the tree and the parent that were sent.
//! 7. `GET git/ref/heads/<branch>` again: refuse with `BranchMoved` unless
//!    the branch still points at the parent.
//! 8. `PATCH git/refs/heads/<branch>` with `force: false`. On a 422 the
//!    branch is read once more: if it moved, `BranchMoved`; if it is still
//!    at the parent, GitHub refused the move (a branch rule, for example),
//!    an adapter error a retry would only meet again. When the answer is
//!    unclear (no answer, a 5xx, or a 2xx the adapter cannot read or that
//!    names another commit), the branch is read once more: if it points at
//!    the new commit, the commit landed.
//!
//! Known limit, as `Storage::commit` asks each adapter to state: steps 7
//! and 8 are two requests. A reset of the branch to an ancestor of the
//! parent landing between them is not caught, because the move is then a
//! fast forward. A writer that adds commits in that gap is caught by
//! `force: false`.
//!
//! The commit listing ([`Storage::history`]) is `GET commits?sha=<commit>`
//! with `path`, `since`, `until`, `per_page` and `page`, one request per
//! page and at most the pages the caller allows. Only the id, the committer
//! date and the message of each commit are read; a file or a diff is never
//! requested. The `Link` header says whether a next page exists; without
//! one, a full page does. When more commits follow the last page the caller
//! allows, the listing is refused (`OverBudget`) rather than cut.
//!
//! Errors carry a fixed text and a status code only: never a response
//! body, a URL, a query string, the token or note content. The adapter does
//! not log.

use crate::base64;
use crate::transport::{DOWNLOAD_BASE, Download, Method, Request, Response, Transport};
use kb_core::{
    ArchiveLimits, ArchivedFile, BlobSha, Change, CommitId, CommitInfo, Entry, EntryKind,
    FileAtCommit, HistoryQuery, Secret, Storage, StorageError,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

/// The REST API version sent with every request. The current version in
/// GitHub's documentation on 3 December 2026.
pub const API_VERSION: &str = "2026-03-10";

/// The User-Agent sent with every request. A product name, never a person.
pub const USER_AGENT: &str = "kb-server";

/// The largest file the adapter reads, in bytes. A larger file is refused.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// Entries kept in each cache before it is emptied.
const CACHE_LIMIT: usize = 512;

/// A setting the store refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// The owner is empty, too long or holds a character GitHub does not
    /// allow in an account name.
    Owner,
    /// The repository name is empty, too long or holds another character.
    Repository,
    /// The branch name is empty, too long, or not a plain branch name.
    Branch,
    /// The token is empty, too long, or holds a character that is not
    /// visible ASCII.
    Token,
    /// The commit author's name or email is empty, too long, or holds a
    /// control character, a format character or an angle bracket.
    Author,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ConfigError::Owner => "the repository owner is not a valid GitHub account name",
            ConfigError::Repository => "the repository name is not a valid GitHub repository name",
            ConfigError::Branch => "the branch name is not a plain branch name",
            ConfigError::Token => "the repository token is empty or malformed",
            ConfigError::Author => "the commit author name or email is empty or malformed",
        })
    }
}

impl std::error::Error for ConfigError {}

fn valid_owner(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
}

fn valid_repo(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && s != "."
        && s != ".."
}

fn valid_branch(s: &str) -> bool {
    (1..=255).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
        && !s.starts_with('-')
        && !s.ends_with(".lock")
        && s.split('/')
            .all(|seg| !seg.is_empty() && !seg.starts_with('.') && !seg.ends_with('.'))
        && !s.contains("..")
}

/// The Unicode format characters a name must not hide: soft hyphen, bidi
/// marks, overrides and isolates, zero width characters, the byte order
/// mark, interlinear annotation and tag characters.
fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e007f}')
}

/// A name git can hold in a commit header: 1 to 100 characters, no space
/// around it, no control, separator or format character, no angle bracket.
fn valid_author_name(s: &str) -> bool {
    s.trim() == s
        && (1..=100).contains(&s.chars().count())
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | '\u{2028}' | '\u{2029}') || is_format_char(c)
        })
}

/// An email git can hold: 3 to 254 bytes of visible ASCII, exactly one @
/// with text on both sides, no angle bracket.
fn valid_author_email(s: &str) -> bool {
    (3..=254).contains(&s.len())
        && s.bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && b != b'<' && b != b'>')
        && s.split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
}

fn valid_token(t: &Secret) -> bool {
    (1..=1024).contains(&t.len()) && t.expose().bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// The kind of a tree entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Blob,
    Tree,
    Commit,
}

#[derive(Clone, Debug)]
struct TreeEntry {
    path: String,
    mode: String,
    kind: Kind,
    sha: String,
    size: Option<u64>,
}

impl TreeEntry {
    /// A regular file: a blob with a file mode, not a link.
    fn regular(&self) -> bool {
        self.kind == Kind::Blob && (self.mode == "100644" || self.mode == "100755")
    }
}

/// The request a status code answered, so each code is mapped on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    ReadRef,
    ReadCommit,
    ReadTree,
    ReadBlob,
    ReadArchive,
    ReadHistory,
    CreateTree,
    CreateCommit,
    UpdateRef,
}

fn adapter(what: &'static str, status: Option<u16>) -> StorageError {
    StorageError::Adapter { what, status }
}

/// True when a tree entry's name is exactly `name`, byte for byte, as the
/// Storage contract asks of reads and listings.
fn same_name(entry: &str, name: &str) -> bool {
    if cfg!(feature = "break_github_read_exact") {
        return entry.trim().eq_ignore_ascii_case(name.trim());
    }
    entry == name
}

fn unreadable(status: u16) -> StorageError {
    adapter(
        "GitHub sent an answer the adapter could not read",
        Some(status),
    )
}

/// True when the answer says a rate limit was reached.
fn rate_limited(r: &Response) -> bool {
    r.status == 429
        || (r.status == 403
            && (r.header("x-ratelimit-remaining") == Some("0")
                || r.header("retry-after").is_some()))
}

/// Maps a status that is not a success to a storage error. The body is
/// never read.
fn status_error(step: Step, r: &Response) -> StorageError {
    let s = r.status;
    let reading = matches!(
        step,
        Step::ReadCommit | Step::ReadTree | Step::ReadBlob | Step::ReadArchive | Step::ReadHistory
    );
    match s {
        401 => adapter("GitHub refused the repository credential", Some(s)),
        403 | 429 if rate_limited(r) => adapter("the GitHub rate limit was reached", Some(s)),
        403 => adapter("GitHub refused access to the repository", Some(s)),
        404 if reading => StorageError::NotFound,
        404 if step == Step::ReadRef => adapter(
            "the repository or branch was not found, or the credential cannot see it",
            Some(s),
        ),
        404 => adapter(
            "GitHub did not find the repository or an object the commit needs",
            Some(s),
        ),
        409 => adapter(
            "GitHub reported a conflict, for example an empty repository",
            Some(s),
        ),
        422 if step == Step::UpdateRef => adapter("GitHub refused to move the branch", Some(s)),
        422 if reading => StorageError::NotFound,
        422 if step == Step::CreateTree => adapter("GitHub refused the new tree", Some(s)),
        422 if step == Step::CreateCommit => adapter("GitHub refused the new commit", Some(s)),
        422 => adapter("GitHub refused the request as invalid", Some(s)),
        500..=599 => adapter("GitHub failed with a server error", Some(s)),
        _ => adapter("GitHub answered with an unexpected status", Some(s)),
    }
}

/// Percent-encodes everything but the unreserved characters of RFC 3986,
/// for one value of a query string. A slash is encoded too.
fn encode_query(s: &str) -> String {
    if cfg!(feature = "break_github_history_encode") {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A full git object id: 40 or 64 lowercase hex digits.
/// True when a `Link` header holds an entry whose `rel` names `next`.
fn has_next(link: &str) -> bool {
    link.split(',').any(|entry| {
        entry.split(';').skip(1).any(|param| {
            param.trim().strip_prefix("rel=").is_some_and(|v| {
                v.trim_matches('"')
                    .split_whitespace()
                    .any(|t| t.eq_ignore_ascii_case("next"))
            })
        })
    })
}

fn is_sha(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn sha_field(v: &Value, status: u16) -> Result<String, StorageError> {
    match v.as_str() {
        Some(s) if is_sha(s) => Ok(s.to_owned()),
        _ => Err(unreadable(status)),
    }
}

/// A path a change may name: segments that are not empty, not `.` or
/// `..`, not `.git`, without control characters.
fn valid_change_path(p: &str) -> bool {
    (1..=4096).contains(&p.len())
        && !p.chars().any(char::is_control)
        && p.split('/').all(|seg| {
            !seg.is_empty() && seg != "." && seg != ".." && !seg.eq_ignore_ascii_case(".git")
        })
}

/// The folders a path lies in, outermost first: `a/b/c.md` gives `a` and
/// `a/b`.
fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(move |(i, _)| &path[..i])
}

/// The typed refusal when a path would be a file in the parent or the
/// result and a folder in the parent or the result, as point 3 of the
/// Storage contract asks. Each Put is checked in change order: a Put whose
/// path is a folder is PathIsFolder; otherwise a Put with a file on its way
/// is ParentIsFile. Checking the parent and the result together also
/// refuses a path that changes kind in one commit (a file deleted and a
/// folder put at its path, or the reverse).
fn kind_clash(
    parent: &[TreeEntry],
    result: &BTreeMap<String, TreeEntry>,
    changes: &[Change],
) -> Option<StorageError> {
    let mut folders: HashSet<&str> = parent
        .iter()
        .filter(|e| e.kind == Kind::Tree)
        .map(|e| e.path.as_str())
        .collect();
    let files: HashSet<&str> = parent
        .iter()
        .filter(|e| e.kind != Kind::Tree)
        .map(|e| e.path.as_str())
        .chain(result.keys().map(String::as_str))
        .collect();
    for f in &files {
        folders.extend(folders_of(f));
    }
    let typed = |e: StorageError| {
        if cfg!(feature = "break_github_conflict_typed") {
            adapter("a path would be both a file and a folder", None)
        } else {
            e
        }
    };
    for change in changes {
        let Change::Put { path, .. } = change else {
            continue;
        };
        if folders.contains(path.as_str()) {
            return Some(typed(StorageError::PathIsFolder));
        }
        if folders_of(path).any(|p| files.contains(p)) {
            if cfg!(feature = "break_github_conflict_kind") {
                return Some(typed(StorageError::PathIsFolder));
            }
            return Some(typed(StorageError::ParentIsFile));
        }
    }
    None
}

/// The kb-core storage adapter for one branch of one GitHub repository.
pub struct GitHubStore<T> {
    transport: T,
    owner: String,
    repo: String,
    branch: String,
    token: Secret,
    author: Option<(String, String)>,
    commit_trees: RefCell<HashMap<String, String>>,
    trees: RefCell<HashMap<String, Rc<Vec<TreeEntry>>>>,
}

impl<T> fmt::Debug for GitHubStore<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("GitHubStore");
        d.field("owner", &self.owner)
            .field("repo", &self.repo)
            .field("branch", &self.branch);
        if cfg!(feature = "break_github_debug_redaction") {
            d.field("token", &self.token.expose());
        } else {
            d.field("token", &self.token);
        }
        if cfg!(feature = "break_github_debug_redaction") {
            d.field("author", &self.author);
        } else {
            d.field("author_set", &self.author.is_some());
        }
        d.finish()
    }
}

impl<T: Transport> GitHubStore<T> {
    /// A store for `branch` of `owner/repo`, sending its requests through
    /// `transport` with `token`. Refuses names GitHub would not accept and
    /// a token that is empty or holds anything but visible ASCII, so no
    /// setting can change a request's path or headers.
    pub fn new(
        transport: T,
        owner: &str,
        repo: &str,
        branch: &str,
        token: Secret,
    ) -> Result<Self, ConfigError> {
        if !cfg!(feature = "break_github_config_check") {
            if !valid_owner(owner) {
                return Err(ConfigError::Owner);
            }
            if !valid_repo(repo) {
                return Err(ConfigError::Repository);
            }
            if !valid_branch(branch) {
                return Err(ConfigError::Branch);
            }
            if !valid_token(&token) {
                return Err(ConfigError::Token);
            }
        }
        Ok(Self {
            transport,
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            branch: branch.to_owned(),
            token,
            author: None,
            commit_trees: RefCell::new(HashMap::new()),
            trees: RefCell::new(HashMap::new()),
        })
    }

    /// Sets the author of every commit this store makes. Without it no
    /// author is sent, and GitHub uses the token's account. The name and
    /// email are checked, and they never appear in an error or in `Debug`
    /// output.
    pub fn with_author(mut self, name: &str, email: &str) -> Result<Self, ConfigError> {
        let check = !cfg!(feature = "break_github_author_check");
        if check && (!valid_author_name(name) || !valid_author_email(email)) {
            return Err(ConfigError::Author);
        }
        self.author = Some((name.to_owned(), email.to_owned()));
        Ok(self)
    }

    fn repo_path(&self, rest: &str) -> String {
        format!("/repos/{}/{}/{rest}", self.owner, self.repo)
    }

    /// The headers of every API request: the token among them.
    fn api_headers(&self) -> Vec<(String, String)> {
        vec![
            (
                "Authorization".to_owned(),
                format!("Bearer {}", self.token.expose()),
            ),
            (
                "Accept".to_owned(),
                "application/vnd.github+json".to_owned(),
            ),
            ("X-GitHub-Api-Version".to_owned(), API_VERSION.to_owned()),
            ("User-Agent".to_owned(), USER_AGENT.to_owned()),
        ]
    }

    /// Sends one request and returns its JSON body on a 2xx answer.
    async fn call(
        &self,
        step: Step,
        method: Method,
        path: String,
        body: Option<Value>,
    ) -> Result<(u16, Value), StorageError> {
        let (status, v, _) = self.call_with_headers(step, method, path, body).await?;
        Ok((status, v))
    }

    /// Like [`Self::call`], and also gives the headers of the answer.
    async fn call_with_headers(
        &self,
        step: Step,
        method: Method,
        path: String,
        body: Option<Value>,
    ) -> Result<(u16, Value, Vec<(String, String)>), StorageError> {
        let mut headers = self.api_headers();
        if body.is_some() {
            headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
        }
        let request = Request {
            method,
            path,
            headers,
            body: body.map(|b| b.to_string()),
        };
        let r = self
            .transport
            .send(request)
            .await
            .map_err(|_| adapter("the request to GitHub did not complete", None))?;
        if !(200..300).contains(&r.status) {
            return Err(status_error(step, &r));
        }
        let v: Value = serde_json::from_str(&r.body).map_err(|_| unreadable(r.status))?;
        Ok((r.status, v, r.headers))
    }

    /// The commit the branch points at.
    async fn read_ref(&self) -> Result<String, StorageError> {
        let path = self.repo_path(&format!("git/ref/heads/{}", self.branch));
        let (status, v) = self.call(Step::ReadRef, Method::Get, path, None).await?;
        if v["object"]["type"] != "commit" {
            return Err(adapter(
                "the branch does not point at a commit",
                Some(status),
            ));
        }
        sha_field(&v["object"]["sha"], status)
    }

    /// The tree of a commit. `NotFound` when the commit does not exist.
    async fn commit_tree(&self, commit: &str) -> Result<String, StorageError> {
        if !is_sha(commit) {
            return Err(StorageError::NotFound);
        }
        if let Some(t) = self.commit_trees.borrow().get(commit) {
            return Ok(t.clone());
        }
        let path = self.repo_path(&format!("git/commits/{commit}"));
        let (status, v) = self.call(Step::ReadCommit, Method::Get, path, None).await?;
        if v["sha"] != commit {
            return Err(unreadable(status));
        }
        let tree = sha_field(&v["tree"]["sha"], status)?;
        let mut cache = self.commit_trees.borrow_mut();
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(commit.to_owned(), tree.clone());
        Ok(tree)
    }

    fn entries(v: &Value, status: u16) -> Result<Vec<TreeEntry>, StorageError> {
        if v["truncated"] == true && !cfg!(feature = "break_github_truncated") {
            return Err(adapter(
                "a folder holds more entries than GitHub returns in one answer",
                Some(status),
            ));
        }
        let list = v["tree"].as_array().ok_or(unreadable(status))?;
        list.iter()
            .map(|e| {
                let kind = match e["type"].as_str() {
                    Some("blob") => Kind::Blob,
                    Some("tree") => Kind::Tree,
                    Some("commit") => Kind::Commit,
                    _ => return Err(unreadable(status)),
                };
                Ok(TreeEntry {
                    path: e["path"].as_str().ok_or(unreadable(status))?.to_owned(),
                    mode: e["mode"].as_str().ok_or(unreadable(status))?.to_owned(),
                    kind,
                    sha: sha_field(&e["sha"], status)?,
                    size: e["size"].as_u64(),
                })
            })
            .collect()
    }

    /// One item of a commit listing: the id, the committer date and the
    /// message. The date must be `YYYY-MM-DDTHH:MM:SSZ`.
    fn commit_info(item: &Value, status: u16) -> Result<CommitInfo, StorageError> {
        let id = sha_field(&item["sha"], status)?;
        let who = if cfg!(feature = "break_github_history_author") {
            "author"
        } else {
            "committer"
        };
        let date = match item["commit"][who]["date"].as_str() {
            Some(d)
                if kb_core::dates::unix_from_iso(d).is_some()
                    || cfg!(feature = "break_github_history_date") =>
            {
                d
            }
            _ => return Err(unreadable(status)),
        };
        let message = match item["commit"]["message"].as_str() {
            Some(m) => m,
            None if cfg!(feature = "break_github_history_message") => "",
            None => return Err(unreadable(status)),
        };
        Ok(CommitInfo {
            id: CommitId::new(id),
            date: date.to_owned(),
            message: message.to_owned(),
        })
    }

    /// The direct entries of one tree.
    async fn tree(&self, sha: &str) -> Result<Rc<Vec<TreeEntry>>, StorageError> {
        if let Some(t) = self.trees.borrow().get(sha) {
            return Ok(Rc::clone(t));
        }
        let path = self.repo_path(&format!("git/trees/{sha}"));
        let (status, v) = self.call(Step::ReadTree, Method::Get, path, None).await?;
        Self::check_tree_sha(&v, sha, status)?;
        let entries = Rc::new(Self::entries(&v, status)?);
        let mut cache = self.trees.borrow_mut();
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(sha.to_owned(), Rc::clone(&entries));
        Ok(entries)
    }

    /// Every entry under a tree, with full paths.
    async fn recursive_tree(&self, sha: &str) -> Result<Vec<TreeEntry>, StorageError> {
        let path = self.repo_path(&format!("git/trees/{sha}?recursive=1"));
        let (status, v) = self.call(Step::ReadTree, Method::Get, path, None).await?;
        Self::check_tree_sha(&v, sha, status)?;
        Self::entries(&v, status)
    }

    /// A tree answer must name the tree asked for, as a commit answer must.
    fn check_tree_sha(v: &Value, sha: &str, status: u16) -> Result<(), StorageError> {
        if v["sha"] != sha && !cfg!(feature = "break_github_tree_sha") {
            return Err(unreadable(status));
        }
        Ok(())
    }

    /// The tree of a folder at a commit, or `None` when there is no folder
    /// at that path.
    async fn folder(
        &self,
        at: &CommitId,
        segments: &[&str],
    ) -> Result<Option<Rc<Vec<TreeEntry>>>, StorageError> {
        let root = self.commit_tree(at.as_str()).await?;
        let mut tree = self.tree(&root).await?;
        for seg in segments {
            let next = match tree.iter().find(|e| same_name(&e.path, seg)) {
                Some(e) if e.kind == Kind::Tree => e.sha.clone(),
                // Never into a submodule: its commit belongs to another
                // repository.
                Some(e)
                    if e.kind == Kind::Commit
                        && cfg!(feature = "break_github_submodule_descend") =>
                {
                    e.sha.clone()
                }
                _ => return Ok(None),
            };
            tree = self.tree(&next).await?;
        }
        Ok(Some(tree))
    }

    async fn blob(&self, entry: &TreeEntry) -> Result<FileAtCommit, StorageError> {
        let cap = !cfg!(feature = "break_github_size_cap_tree");
        if cap && entry.size.is_some_and(|s| s > MAX_FILE_BYTES) {
            return Err(adapter("the file is larger than the adapter reads", None));
        }
        let path = self.repo_path(&format!("git/blobs/{}", entry.sha));
        let (status, v) = self.call(Step::ReadBlob, Method::Get, path, None).await?;
        if v["encoding"] != "base64" {
            return Err(unreadable(status));
        }
        let text = v["content"].as_str().ok_or(unreadable(status))?;
        let bytes = base64::decode(text).ok_or(unreadable(status))?;
        let cap = !cfg!(feature = "break_github_size_cap_blob");
        if cap && bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(adapter("the file is larger than the adapter reads", None));
        }
        let content =
            String::from_utf8(bytes).map_err(|_| adapter("the file is not UTF-8 text", None))?;
        let sha = BlobSha::of(&content);
        if sha.as_str() != entry.sha && !cfg!(feature = "break_github_blob_check") {
            return Err(adapter(
                "GitHub sent a blob that does not match its sha",
                Some(status),
            ));
        }
        Ok(FileAtCommit { content, sha })
    }

    /// Checks every change against the parent's full tree and returns the
    /// tree entries to send. Nothing is sent before this passes.
    fn plan(parent: &[TreeEntry], changes: &[Change]) -> Result<Vec<Value>, StorageError> {
        let before: BTreeMap<String, TreeEntry> = parent
            .iter()
            .filter(|e| e.kind != Kind::Tree)
            .map(|e| (e.path.clone(), e.clone()))
            .collect();
        let mut files = before.clone();
        let mut last: BTreeMap<&str, Option<&str>> = BTreeMap::new();
        // Every path of the parent, files and folders, exactly and without
        // ASCII case. A new path is added once it passed.
        let mut exact: HashSet<String> = parent.iter().map(|e| e.path.clone()).collect();
        let mut folded: HashSet<String> = exact.iter().map(|p| p.to_ascii_lowercase()).collect();
        for change in changes {
            if !valid_change_path(change.path()) {
                return Err(adapter(
                    "a change names a path the repository cannot hold",
                    None,
                ));
            }
            let path = change.path();
            let under_link = path
                .match_indices('/')
                .any(|(i, _)| before.get(&path[..i]).is_some_and(|e| !e.regular()));
            if under_link && !cfg!(feature = "break_github_link_under") {
                return Err(adapter(
                    "a change would write under a link or a submodule",
                    None,
                ));
            }
            match change {
                Change::Put { path, content } => {
                    let creates = !files.contains_key(path);
                    let case = !cfg!(feature = "break_github_case_check");
                    if creates && case {
                        for p in folders_of(path).chain([path.as_str()]) {
                            if !exact.contains(p) && folded.contains(&p.to_ascii_lowercase()) {
                                return Err(adapter(
                                    "a new path differs only in case from a path in the repository",
                                    None,
                                ));
                            }
                        }
                        for p in folders_of(path).chain([path.as_str()]) {
                            exact.insert(p.to_owned());
                            folded.insert(p.to_ascii_lowercase());
                        }
                    }
                    let mode = match files.get(path) {
                        Some(e) if !e.regular() && !cfg!(feature = "break_github_link_put") => {
                            return Err(adapter(
                                "a change would replace a link or a submodule",
                                None,
                            ));
                        }
                        Some(e) => e.mode.clone(),
                        None => "100644".to_owned(),
                    };
                    files.insert(
                        path.clone(),
                        TreeEntry {
                            path: path.clone(),
                            mode,
                            kind: Kind::Blob,
                            sha: String::new(),
                            size: None,
                        },
                    );
                    last.insert(path, Some(content));
                }
                Change::Delete { path } => {
                    match files.get(path) {
                        None if !cfg!(feature = "break_github_delete_check") => {
                            return Err(StorageError::NotFound);
                        }
                        Some(e) if !e.regular() && !cfg!(feature = "break_github_link_delete") => {
                            return Err(adapter("a deleted path is not a regular file", None));
                        }
                        _ => {}
                    }
                    files.remove(path);
                    last.insert(path, None);
                }
            }
        }
        let refused = if cfg!(feature = "break_github_file_folder") {
            None
        } else {
            kind_clash(parent, &files, changes)
        };
        if let Some(e) = refused {
            return Err(e);
        }
        let mut entries = Vec::new();
        for (path, content) in last {
            match content {
                Some(c) => {
                    let mode = files.get(path).map_or("100644", |e| e.mode.as_str());
                    entries.push(json!({"path": path, "mode": mode, "type": "blob", "content": c}));
                }
                None => {
                    if let Some(e) = before.get(path) {
                        entries.push(
                            json!({"path": path, "mode": e.mode, "type": "blob", "sha": null}),
                        );
                    }
                }
            }
        }
        Ok(entries)
    }

    /// True when a PATCH error leaves open whether the branch moved: no
    /// answer, a 5xx, or a 2xx the adapter could not read or that named
    /// another commit.
    fn unclear(e: &StorageError) -> bool {
        matches!(
            e,
            StorageError::Adapter {
                status: None | Some(200..=299 | 500..=599),
                ..
            }
        )
    }

    /// True when GitHub refused the PATCH with a 422.
    fn refused(e: &StorageError) -> bool {
        matches!(
            e,
            StorageError::Adapter {
                status: Some(422),
                ..
            }
        )
    }
}

impl<T: Transport> Storage for GitHubStore<T> {
    async fn head(&self) -> Result<CommitId, StorageError> {
        Ok(CommitId::new(self.read_ref().await?))
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
        let segments: Vec<&str> = if dirs.is_empty() && !path.starts_with('/') {
            Vec::new()
        } else {
            dirs.split('/').collect()
        };
        let Some(tree) = self.folder(at, &segments).await? else {
            return Ok(None);
        };
        let entry = match tree.iter().find(|e| same_name(&e.path, name)) {
            None => return Ok(None),
            Some(e) if e.kind == Kind::Tree => return Ok(None),
            Some(e) => e.clone(),
        };
        if !entry.regular() && !cfg!(feature = "break_github_regular_file") {
            if cfg!(feature = "break_github_link_read") {
                return Err(adapter(
                    "the path is a link or a submodule, not a regular file",
                    None,
                ));
            }
            return Err(StorageError::NotAFile);
        }
        self.blob(&entry).await.map(Some)
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        let segments: Vec<&str> = if folder.is_empty() {
            Vec::new()
        } else {
            folder.split('/').collect()
        };
        let found = self.folder(at, &segments).await;
        if cfg!(feature = "break_github_list_commit")
            && matches!(found, Err(StorageError::NotFound))
        {
            return Ok(Vec::new());
        }
        let tree = found?.ok_or(StorageError::NotFound)?;
        let mut out: Vec<Entry> = tree
            .iter()
            .map(|e| Entry {
                name: e.path.clone(),
                kind: if e.kind == Kind::Tree {
                    EntryKind::Folder
                } else {
                    EntryKind::File
                },
            })
            .collect();
        out.sort();
        Ok(out)
    }

    /// Two requests. `GET tarball/<sha>` with the token, redirect manual:
    /// GitHub answers 302 with a temporary link on its download host. The
    /// link is fetched WITHOUT the token (it grants access by itself), and
    /// only when it starts with [`DOWNLOAD_BASE`]. The body is a gzip tar,
    /// unpacked in [`crate::archive`] within `limits`.
    async fn archive(
        &self,
        at: &CommitId,
        keep: &dyn Fn(&str) -> bool,
        limits: &ArchiveLimits,
    ) -> Result<Vec<ArchivedFile>, StorageError> {
        if !is_sha(at.as_str()) {
            return Err(StorageError::NotFound);
        }
        let request = Request {
            method: Method::Get,
            path: self.repo_path(&format!("tarball/{}", at.as_str())),
            headers: self.api_headers(),
            body: None,
        };
        let r = self
            .transport
            .send(request)
            .await
            .map_err(|_| adapter("the request to GitHub did not complete", None))?;
        if !matches!(r.status, 301 | 302 | 303 | 307 | 308) {
            if (200..300).contains(&r.status) {
                return Err(adapter("GitHub sent no archive link", Some(r.status)));
            }
            return Err(status_error(Step::ReadArchive, &r));
        }
        let link = r.header("location").unwrap_or("");
        let on_host = link.starts_with(DOWNLOAD_BASE)
            && !link.chars().any(|c| c.is_control() || c.is_whitespace());
        if !on_host && !cfg!(feature = "break_github_archive_host") {
            return Err(adapter(
                "GitHub sent an archive link off its download host",
                Some(r.status),
            ));
        }
        let mut headers = vec![("User-Agent".to_owned(), USER_AGENT.to_owned())];
        if cfg!(feature = "break_github_archive_token") {
            headers = self.api_headers();
        }
        let got = self
            .transport
            .download(Download {
                url: link.to_owned(),
                headers,
                max_bytes: limits.max_packed_bytes,
            })
            .await
            .map_err(|_| adapter("the archive download did not complete", None))?;
        if got.over_cap {
            return Err(StorageError::OverBudget);
        }
        if got.status != 200 {
            return Err(adapter("the archive download failed", Some(got.status)));
        }
        let packed_ok = got.body.len() as u64 <= limits.max_packed_bytes
            || cfg!(feature = "break_github_archive_packed");
        if !packed_ok {
            return Err(StorageError::OverBudget);
        }
        crate::archive::unpack(&got.body, keep, limits)
    }

    /// One request per page: `GET commits?sha=..&path=..&since=..&until=..
    /// &per_page=..&page=..`. The answer is an array; each item gives its
    /// `sha`, `commit.committer.date` and `commit.message`, and nothing
    /// else is read. With a `Link` header, a `rel="next"` entry says more
    /// pages follow (a page may be short and not the last) and no such entry
    /// ends the listing. Without a `Link` header, a page shorter than
    /// `per_page` ends it. When the last page the caller allows has more
    /// after it, more commits may follow: `OverBudget`.
    async fn history(
        &self,
        at: &CommitId,
        query: &HistoryQuery<'_>,
    ) -> Result<Vec<CommitInfo>, StorageError> {
        if !is_sha(at.as_str()) {
            return Err(StorageError::NotFound);
        }
        let sized = (1..=100).contains(&query.per_page) && query.max_pages >= 1;
        if !sized && !cfg!(feature = "break_github_history_page_size") {
            return Err(adapter(
                "the commit listing was asked for an unusable page size",
                None,
            ));
        }
        let mut out = Vec::new();
        for page in 1..=query.max_pages {
            let mut params = Vec::new();
            if !cfg!(feature = "break_github_history_sha") {
                params.push(format!("sha={}", at.as_str()));
            }
            if !query.path.is_empty() && !cfg!(feature = "break_github_history_path") {
                params.push(format!("path={}", encode_query(query.path)));
            }
            if !cfg!(feature = "break_github_history_dates") {
                if let Some(s) = query.since {
                    params.push(format!("since={}", encode_query(s)));
                }
                if let Some(u) = query.until {
                    params.push(format!("until={}", encode_query(u)));
                }
            }
            params.push(format!("per_page={}", query.per_page));
            params.push(format!("page={page}"));
            let path = self.repo_path(&format!("commits?{}", params.join("&")));
            let (status, v, answer_headers) = self
                .call_with_headers(Step::ReadHistory, Method::Get, path, None)
                .await?;
            let Some(list) = v.as_array() else {
                if cfg!(feature = "break_github_history_array") {
                    return Ok(out);
                }
                return Err(unreadable(status));
            };
            if list.len() > query.per_page && !cfg!(feature = "break_github_history_length") {
                return Err(unreadable(status));
            }
            for item in list {
                out.push(Self::commit_info(item, status)?);
            }
            let link = answer_headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("link"))
                .map(|(_, v)| v.as_str());
            let more = match link {
                Some(l) if !cfg!(feature = "break_github_history_link") => has_next(l),
                _ => list.len() >= query.per_page,
            };
            if !more || cfg!(feature = "break_github_history_pages") {
                return Ok(out);
            }
        }
        if cfg!(feature = "break_github_history_budget") {
            return Ok(out);
        }
        Err(StorageError::OverBudget)
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        if changes.is_empty() && !cfg!(feature = "break_github_empty_changes") {
            return Err(adapter("a commit needs at least one change", None));
        }
        let parent = parent.as_str();
        let head = self.read_ref().await?;
        if head != parent && !cfg!(feature = "break_github_first_ref_check") {
            return Err(StorageError::BranchMoved);
        }
        let base_tree = self.commit_tree(parent).await?;
        let all = self.recursive_tree(&base_tree).await?;
        let entries = Self::plan(&all, changes)?;

        let new_tree = if entries.is_empty() {
            base_tree
        } else {
            let body = json!({"base_tree": base_tree, "tree": entries});
            let path = self.repo_path("git/trees");
            let (status, v) = self
                .call(Step::CreateTree, Method::Post, path, Some(body))
                .await?;
            sha_field(&v["sha"], status)?
        };

        let mut body = json!({"message": message, "tree": new_tree, "parents": [parent]});
        if let Some((name, email)) = &self.author {
            body["author"] = json!({"name": name, "email": email});
        }
        let path = self.repo_path("git/commits");
        let (status, v) = self
            .call(Step::CreateCommit, Method::Post, path, Some(body))
            .await?;
        let new_commit = sha_field(&v["sha"], status)?;
        let parents: Option<Vec<&str>> = v["parents"]
            .as_array()
            .map(|a| a.iter().filter_map(|p| p["sha"].as_str()).collect());
        let matches = v["tree"]["sha"] == new_tree.as_str() && parents == Some(vec![parent]);
        if !matches && !cfg!(feature = "break_github_commit_response") {
            return Err(adapter(
                "GitHub answered the new commit with another tree or parent",
                Some(status),
            ));
        }

        if !cfg!(feature = "break_github_ref_recheck") && self.read_ref().await? != parent {
            return Err(StorageError::BranchMoved);
        }

        let force = cfg!(feature = "break_github_patch_force");
        let body = json!({"sha": new_commit, "force": force});
        let path = self.repo_path(&format!("git/refs/heads/{}", self.branch));
        let e = match self
            .call(Step::UpdateRef, Method::Patch, path, Some(body))
            .await
        {
            Ok((_, v)) if v["object"]["sha"] == new_commit.as_str() => {
                return Ok(CommitId::new(new_commit));
            }
            Ok((status, _)) => adapter("the branch did not move to the new commit", Some(status)),
            Err(e) => e,
        };
        if Self::refused(&e) {
            if cfg!(feature = "break_github_patch_refused") {
                return Err(StorageError::BranchMoved);
            }
            if cfg!(feature = "break_github_patch_422") {
                return Err(e);
            }
            // A branch that moved is BranchMoved, so the caller rereads
            // and tries again. A branch still at the parent was refused
            // for another reason, and a retry would only meet it again.
            let now = self.read_ref().await?;
            return if now == new_commit {
                Ok(CommitId::new(new_commit))
            } else if now == parent {
                Err(e)
            } else {
                Err(StorageError::BranchMoved)
            };
        }
        if Self::unclear(&e)
            && !cfg!(feature = "break_github_patch_confirm")
            && let Ok(now) = self.read_ref().await
            && now == new_commit
        {
            return Ok(CommitId::new(new_commit));
        }
        Err(e)
    }
}
