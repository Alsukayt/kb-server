//! A simulated GitHub Git Data API for the tests.
//!
//! It holds a small git model (blobs, trees, commits and one branch) with
//! real git object shas, and answers the request paths and JSON shapes of
//! GitHub's REST documentation (version 2026-03-10, read on 3 December
//! 2026): get a reference, update a reference, get a commit, create a
//! commit, get a tree (with `recursive`), create a tree (with `base_tree`,
//! inline `content`, and `sha: null` to delete), get a blob.
//!
//! Where the documentation is silent, the simulator picks a behaviour and
//! the adapter's own checks decide, so the result never depends on it:
//!
//! - a tree entry that puts a file where the base tree has a folder
//!   replaces the folder, and one that puts a file under a path that is a
//!   file replaces that file with a folder;
//! - deleting a path that does not exist is a 422 (the documentation says
//!   only that it returns an error);
//! - a folder emptied by deletes disappears, as in git;
//! - a `base_tree` that is not a tree is a 422.
//!
//! Every value in it is invented.

use crate::base64;
use crate::transport::{
    CappedBody, DOWNLOAD_BASE, Download, Downloaded, Method, Request, Response, Transport,
    TransportError,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;

pub const OWNER: &str = "test-owner";
pub const REPO: &str = "test-repo";
pub const BRANCH: &str = "main";
pub const TOKEN: &str = "test-token-value-9d3e1b";
/// The download host of archive links.
pub const DOWNLOAD_HOST: &str = DOWNLOAD_BASE;
/// The temporary token in an archive link's query string.
pub const DOWNLOAD_TOKEN: &str = "sim-download-token-41c";

fn sha1_hex(kind: &str, data: &[u8]) -> String {
    let mut h = sha1_smol::Sha1::new();
    h.update(format!("{kind} {}\0", data.len()).as_bytes());
    h.update(data);
    h.digest().to_string()
}

fn raw_sha(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
        .collect()
}

#[derive(Clone, Debug)]
pub struct SimEntry {
    pub name: String,
    pub mode: String,
    pub kind: &'static str,
    pub sha: String,
}

#[derive(Clone, Debug)]
pub struct SimCommit {
    pub tree: String,
    pub parents: Vec<String>,
    pub message: String,
    /// The author sent in the create commit request, if any.
    pub author: Option<(String, String)>,
    /// When the commit was made, `YYYY-MM-DDTHH:MM:SSZ`.
    pub date: String,
}

/// A folder being edited while a tree is created.
#[derive(Clone, Debug)]
enum Node {
    Dir(BTreeMap<String, Node>),
    Leaf {
        mode: String,
        kind: &'static str,
        sha: String,
    },
}

/// Runs on the model before a hooked request is handled.
pub type Before = Box<dyn FnOnce(&mut State)>;

/// A one time change to how the simulator answers one request.
pub struct Hook {
    /// The method to match.
    pub method: Method,
    /// Text the path (without its query) must contain.
    pub path: &'static str,
    /// How many matching requests pass untouched before this one.
    pub skip: usize,
    /// Runs on the model before the request is handled.
    pub before: Option<Before>,
    /// False: the request is not handled at all.
    pub handle: bool,
    /// Replaces or changes the answer.
    pub rewrite: Option<Box<dyn FnOnce(Response) -> Response>>,
    /// The request gets no answer at all.
    pub no_answer: bool,
}

impl Hook {
    pub fn on(method: Method, path: &'static str) -> Self {
        Self {
            method,
            path,
            skip: 0,
            before: None,
            handle: true,
            rewrite: None,
            no_answer: false,
        }
    }

    pub fn skip(mut self, n: usize) -> Self {
        self.skip = n;
        self
    }

    pub fn before(mut self, f: impl FnOnce(&mut State) + 'static) -> Self {
        self.before = Some(Box::new(f));
        self
    }

    /// Answers with `status` and `body`, without handling the request.
    pub fn answer(mut self, status: u16, body: &str) -> Self {
        let body = body.to_owned();
        self.handle = false;
        self.rewrite = Some(Box::new(move |_| Response {
            status,
            headers: Vec::new(),
            body,
        }));
        self
    }

    /// Handles the request, then answers with `status` instead.
    pub fn handle_then_answer(mut self, status: u16) -> Self {
        self.rewrite = Some(Box::new(move |_| Response {
            status,
            headers: Vec::new(),
            body: "{\"message\":\"Server Error\"}".to_owned(),
        }));
        self
    }

    pub fn rewrite(mut self, f: impl FnOnce(Response) -> Response + 'static) -> Self {
        self.rewrite = Some(Box::new(f));
        self
    }

    pub fn no_answer(mut self) -> Self {
        self.handle = false;
        self.no_answer = true;
        self
    }
}

pub struct State {
    pub blobs: HashMap<String, Vec<u8>>,
    /// Content served for a blob instead of its real content.
    pub tampered: HashMap<String, Vec<u8>>,
    pub trees: HashMap<String, Vec<SimEntry>>,
    pub commits: HashMap<String, SimCommit>,
    pub head: Option<String>,
    pub truncated: bool,
    /// Tree entries are sent without a size, as a later API version
    /// might, so only the check after the blob read can refuse a file.
    pub sizeless: bool,
    pub log: Vec<Request>,
    /// Every archive download, in order.
    pub downloads: Vec<Download>,
    /// Answers the next download instead of the archive.
    pub download_answer: Option<(u16, Vec<u8>)>,
    /// Every archive entry gets a pax header naming its path.
    pub pax_all: bool,
    /// Downloads send a Content-Length header.
    pub send_length: bool,
    /// The bytes of download body read, through [`CappedBody`].
    pub download_read: usize,
    /// Commit listings send a `Link` header with `rel="next"` while more
    /// commits follow, as GitHub does. Off, they send no `Link` header.
    pub link: bool,
    /// A commit listing page holds at most this many commits, even when
    /// `per_page` is larger: a short page that is not the last one.
    pub page_cap: Option<usize>,
    hooks: Vec<Hook>,
    clock: u64,
    /// The Unix time the next commit gets, when a test set one. Each
    /// commit after it is one second later.
    next_time: Option<i64>,
}

/// The simulated API. Clones share one model.
#[derive(Clone)]
pub struct Sim(pub Rc<RefCell<State>>);

fn error(status: u16, message: &str) -> Response {
    let body = json!({
        "message": message,
        "documentation_url": "https://docs.github.com/rest",
        "status": status.to_string(),
    });
    Response {
        status,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: body.to_string(),
    }
}

fn ok(status: u16, body: &Value) -> Response {
    Response {
        status,
        headers: vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-ratelimit-remaining".to_owned(), "4999".to_owned()),
        ],
        body: body.to_string(),
    }
}

/// Decodes `%XX` escapes. Anything else is kept.
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn api(rest: &str) -> String {
    format!("https://api.github.com/repos/{OWNER}/{REPO}/{rest}")
}

impl State {
    fn write_blob(&mut self, data: &[u8]) -> String {
        let sha = sha1_hex("blob", data);
        self.blobs.insert(sha.clone(), data.to_vec());
        sha
    }

    fn write_tree(&mut self, entries: Vec<SimEntry>) -> String {
        let mut entries = entries;
        // Git order: a folder sorts as if its name ended in a slash.
        let key = |e: &SimEntry| {
            let mut k = e.name.clone().into_bytes();
            if e.kind == "tree" {
                k.push(b'/');
            }
            k
        };
        entries.sort_by_key(key);
        let mut data = Vec::new();
        for e in &entries {
            let mode = if e.kind == "tree" { "40000" } else { &e.mode };
            data.extend_from_slice(format!("{mode} {}\0", e.name).as_bytes());
            data.extend_from_slice(&raw_sha(&e.sha));
        }
        let sha = sha1_hex("tree", &data);
        self.trees.insert(sha.clone(), entries);
        sha
    }

    fn write_commit(
        &mut self,
        tree: &str,
        parents: &[String],
        message: &str,
        author: Option<(String, String)>,
    ) -> String {
        self.clock += 1;
        let made = match self.next_time {
            Some(t) => {
                self.next_time = Some(t + 1);
                t
            }
            None => 1_800_000_000 + self.clock as i64,
        };
        let mut text = format!("tree {tree}\n");
        for p in parents {
            text.push_str(&format!("parent {p}\n"));
        }
        let (name, email) = author
            .clone()
            .unwrap_or(("Sim Writer".to_owned(), "sim@example.invalid".to_owned()));
        let who = format!("{name} <{email}> {} +0000", 1_800_000_000 + self.clock);
        text.push_str(&format!("author {who}\ncommitter {who}\n\n{message}"));
        let sha = sha1_hex("commit", text.as_bytes());
        self.commits.insert(
            sha.clone(),
            SimCommit {
                tree: tree.to_owned(),
                parents: parents.to_vec(),
                message: message.to_owned(),
                author,
                date: kb_core::dates::iso_from_unix(made),
            },
        );
        sha
    }

    fn load(&self, tree: &str) -> Node {
        let mut map = BTreeMap::new();
        for e in &self.trees[tree] {
            let node = if e.kind == "tree" {
                self.load(&e.sha)
            } else {
                Node::Leaf {
                    mode: e.mode.clone(),
                    kind: e.kind,
                    sha: e.sha.clone(),
                }
            };
            map.insert(e.name.clone(), node);
        }
        Node::Dir(map)
    }

    fn store(&mut self, node: &Node) -> String {
        let Node::Dir(map) = node else {
            unreachable!("only folders are stored as trees")
        };
        let mut entries = Vec::new();
        for (name, child) in map {
            match child {
                Node::Dir(m) if m.is_empty() => {}
                Node::Dir(_) => {
                    let sha = self.store(child);
                    entries.push(SimEntry {
                        name: name.clone(),
                        mode: "040000".to_owned(),
                        kind: "tree",
                        sha,
                    });
                }
                Node::Leaf { mode, kind, sha } => entries.push(SimEntry {
                    name: name.clone(),
                    mode: mode.clone(),
                    kind,
                    sha: sha.clone(),
                }),
            }
        }
        self.write_tree(entries)
    }

    fn flatten(&self, tree: &str, prefix: &str, out: &mut Vec<Value>) {
        for e in &self.trees[tree] {
            let path = format!("{prefix}{}", e.name);
            out.push(self.entry_json(e, &path));
            if e.kind == "tree" {
                self.flatten(&e.sha, &format!("{path}/"), out);
            }
        }
    }

    fn entry_json(&self, e: &SimEntry, path: &str) -> Value {
        let mut v = json!({
            "path": path,
            "mode": e.mode,
            "type": e.kind,
            "sha": e.sha,
        });
        if e.kind == "blob" {
            if !self.sizeless {
                v["size"] = json!(self.blobs[&e.sha].len());
            }
            v["url"] = json!(api(&format!("git/blobs/{}", e.sha)));
        } else if e.kind == "tree" {
            v["url"] = json!(api(&format!("git/trees/{}", e.sha)));
        }
        v
    }

    fn is_ancestor(&self, old: &str, new: &str) -> bool {
        let mut queue = VecDeque::from([new.to_owned()]);
        let mut seen = HashSet::new();
        while let Some(c) = queue.pop_front() {
            if c == old {
                return true;
            }
            if seen.insert(c.clone())
                && let Some(commit) = self.commits.get(&c)
            {
                queue.extend(commit.parents.iter().cloned());
            }
        }
        false
    }

    fn ref_json(&self, sha: &str) -> Value {
        json!({
            "ref": format!("refs/heads/{BRANCH}"),
            "node_id": "REF_sim0001",
            "url": api(&format!("git/refs/heads/{BRANCH}")),
            "object": {"type": "commit", "sha": sha, "url": api(&format!("git/commits/{sha}"))},
        })
    }

    fn commit_json(&self, sha: &str) -> Value {
        let c = &self.commits[sha];
        let (name, email) = c
            .author
            .clone()
            .unwrap_or(("Sim Writer".to_owned(), "sim@example.invalid".to_owned()));
        let person = json!({"name": name, "email": email, "date": c.date});
        json!({
            "sha": sha,
            "node_id": "C_sim0001",
            "url": api(&format!("git/commits/{sha}")),
            "html_url": format!("https://github.com/{OWNER}/{REPO}/commit/{sha}"),
            "message": c.message,
            "tree": {"sha": c.tree, "url": api(&format!("git/trees/{}", c.tree))},
            "parents": c.parents.iter().map(|p| json!({
                "sha": p,
                "url": api(&format!("git/commits/{p}")),
                "html_url": format!("https://github.com/{OWNER}/{REPO}/commit/{p}"),
            })).collect::<Vec<_>>(),
            "author": person,
            "committer": person,
            "verification": {"verified": false, "reason": "unsigned", "signature": null, "payload": null, "verified_at": null},
        })
    }

    /// Every file of a commit, path to mode and blob sha.
    fn flat_shas(&self, commit: &str) -> BTreeMap<String, (String, String)> {
        let mut flat = Vec::new();
        self.flatten(&self.commits[commit].tree, "", &mut flat);
        flat.iter()
            .filter(|e| e["type"] != "tree")
            .map(|e| {
                let get = |k: &str| e[k].as_str().unwrap_or_default().to_owned();
                (get("path"), (get("mode"), get("sha")))
            })
            .collect()
    }

    /// `GET commits`: the first parent chain from `sha`, newest first,
    /// the commits that changed `path` within `since` and `until`, one
    /// page. Each item has the fields GitHub documents, some of them
    /// the adapter does not use.
    fn commit_list(&self, query: &str) -> Response {
        let q: Vec<(String, String)> = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (k.to_owned(), pct_decode(v))
            })
            .collect();
        let get = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        let start = match get("sha") {
            Some(s) => s,
            None => self.head.clone().unwrap_or_default(),
        };
        if !self.commits.contains_key(&start) {
            return error(404, "No commit found for SHA");
        }
        let number = |k: &str, default: usize| {
            get(k)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(default)
        };
        let per_page = number("per_page", 30).clamp(1, 100);
        let per_page = self.page_cap.map_or(per_page, |c| per_page.min(c.max(1)));
        let page = number("page", 1).max(1);
        let path = get("path").unwrap_or_default();
        let (since, until) = (get("since"), get("until"));
        let under = |p: &str| {
            path.is_empty()
                || p == path
                || p.strip_prefix(path.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        };
        let mut found = Vec::new();
        let mut next = Some(start);
        while let Some(sha) = next {
            let c = &self.commits[&sha];
            let parent = c.parents.first().cloned();
            let changed = path.is_empty() || {
                let here = self.flat_shas(&sha);
                let before = parent
                    .as_deref()
                    .map(|p| self.flat_shas(p))
                    .unwrap_or_default();
                let cut = |m: &BTreeMap<String, (String, String)>| {
                    m.iter()
                        .filter(|(p, _)| under(p))
                        .map(|(p, v)| (p.clone(), v.clone()))
                        .collect::<Vec<_>>()
                };
                cut(&here) != cut(&before)
            };
            let late = since.as_deref().is_none_or(|s| c.date.as_str() >= s);
            let early = until.as_deref().is_none_or(|u| c.date.as_str() <= u);
            if changed && late && early {
                found.push(sha.clone());
            }
            next = parent;
        }
        let items: Vec<Value> = found
            .iter()
            .skip((page - 1) * per_page)
            .take(per_page)
            .map(|sha| {
                let mut v = self.commit_json(sha);
                let commit = v.clone();
                v["commit"] = json!({
                    "author": commit["author"],
                    "committer": commit["committer"],
                    "message": commit["message"],
                    "tree": commit["tree"],
                    "url": commit["url"],
                    "comment_count": 0,
                    "verification": commit["verification"],
                });
                v["author"] = json!({"login": "sim-user", "id": 1, "type": "User"});
                v["committer"] = json!({"login": "sim-user", "id": 1, "type": "User"});
                v["comments_url"] = json!(api(&format!("commits/{sha}/comments")));
                for k in ["message", "tree", "verification", "node_id"] {
                    if let Some(m) = v.as_object_mut() {
                        m.remove(k);
                    }
                }
                v["node_id"] = json!("C_sim0001");
                v
            })
            .collect();
        let mut r = ok(200, &Value::Array(items));
        // As GitHub does: a next entry while more follow, a prev entry
        // after the first page, and no header for a single page.
        let at = |p: usize| api(&format!("commits?per_page={per_page}&page={p}"));
        let mut entries = Vec::new();
        if self.link && found.len() > page * per_page {
            entries.push(format!("<{}>; rel=\"next\"", at(page + 1)));
        }
        if self.link && page > 1 {
            entries.push(format!("<{}>; rel=\"prev\"", at(page - 1)));
        }
        if self.link && !entries.is_empty() {
            r.headers.push(("link".to_owned(), entries.join(", ")));
        }
        r
    }

    /// Applies the entries of a create tree request to `root`. A text
    /// error means a 422.
    fn apply(&mut self, root: &mut Node, entries: &[Value]) -> Result<(), &'static str> {
        for e in entries {
            let path = e["path"].as_str().ok_or("path is missing")?;
            let mode = e["mode"].as_str().ok_or("mode is missing")?;
            let kind = match e["type"].as_str() {
                Some("blob") => "blob",
                Some("tree") => "tree",
                Some("commit") => "commit",
                _ => return Err("type is invalid"),
            };
            if !["100644", "100755", "040000", "160000", "120000"].contains(&mode) {
                return Err("mode is invalid");
            }
            let segments: Vec<&str> = path.split('/').collect();
            if segments.iter().any(|s| s.is_empty()) {
                return Err("path is invalid");
            }
            let has_sha = e.get("sha").is_some();
            let content = e.get("content").and_then(Value::as_str);
            let sha = match (e.get("sha"), content) {
                (Some(s), Some(_)) if !s.is_null() => return Err("sha and content both given"),
                (Some(Value::String(s)), None) => {
                    let known = match kind {
                        "blob" => self.blobs.contains_key(s),
                        "tree" => self.trees.contains_key(s),
                        _ => true,
                    };
                    if !known {
                        return Err("sha does not exist");
                    }
                    Some(s.clone())
                }
                (_, Some(c)) => Some(self.write_blob(c.as_bytes())),
                (Some(Value::Null), None) => None,
                _ if !has_sha => return Err("sha or content is required"),
                _ => return Err("sha is invalid"),
            };
            let (dirs, name) = segments.split_at(segments.len() - 1);
            let mut node = &mut *root;
            for d in dirs {
                let Node::Dir(map) = node else { unreachable!() };
                let child = map
                    .entry((*d).to_owned())
                    .or_insert_with(|| Node::Dir(BTreeMap::new()));
                if matches!(child, Node::Leaf { .. }) {
                    if sha.is_none() {
                        return Err("the path to delete does not exist");
                    }
                    *child = Node::Dir(BTreeMap::new());
                }
                node = child;
            }
            let Node::Dir(map) = node else { unreachable!() };
            match sha {
                Some(sha) => {
                    let leaf = if kind == "tree" {
                        self.load(&sha)
                    } else {
                        Node::Leaf {
                            mode: mode.to_owned(),
                            kind,
                            sha,
                        }
                    };
                    map.insert(name[0].to_owned(), leaf);
                }
                None => match map.get(name[0]) {
                    Some(Node::Leaf { .. }) => {
                        map.remove(name[0]);
                    }
                    _ => return Err("the path to delete does not exist"),
                },
            }
        }
        Ok(())
    }

    fn handle(&mut self, req: &Request) -> Response {
        match req.header("authorization") {
            Some(a) if a == format!("Bearer {TOKEN}") => {}
            _ => return error(401, "Bad credentials"),
        }
        if req.header("user-agent").is_none_or(str::is_empty) {
            return error(
                403,
                "Request forbidden by administrative rules. Please make sure your request has a User-Agent header",
            );
        }
        let prefix = format!("/repos/{OWNER}/{REPO}/");
        let Some(rest) = req.path.strip_prefix(&prefix) else {
            return error(404, "Not Found");
        };
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let body: Value = match &req.body {
            Some(b) => match serde_json::from_str(b) {
                Ok(v) => v,
                Err(_) => return error(400, "Problems parsing JSON"),
            },
            None => Value::Null,
        };
        let parts: Vec<&str> = rest.split('/').collect();
        match (req.method, parts.as_slice()) {
            (Method::Get, ["git", "ref", "heads", branch @ ..]) => {
                let Some(head) = self.head.clone() else {
                    return error(409, "Git Repository is empty.");
                };
                if branch.join("/") != BRANCH {
                    return error(404, "Not Found");
                }
                ok(200, &self.ref_json(&head))
            }
            (Method::Get, ["commits"]) => self.commit_list(query),
            (Method::Get, ["git", "commits", sha]) => {
                if !self.commits.contains_key(*sha) {
                    return error(404, "Not Found");
                }
                ok(200, &self.commit_json(sha))
            }
            (Method::Get, ["git", "trees", sha]) => {
                // A commit sha names its tree, as git resolves a tree-ish.
                let resolved: String = match self.commits.get(*sha) {
                    Some(c) => c.tree.clone(),
                    None if self.trees.contains_key(*sha) => (*sha).to_owned(),
                    None => return error(404, "Not Found"),
                };
                let sha = resolved.as_str();
                let mut entries = Vec::new();
                if query.split('&').any(|q| q.starts_with("recursive=")) {
                    self.flatten(sha, "", &mut entries);
                } else {
                    for e in &self.trees[sha] {
                        entries.push(self.entry_json(e, &e.name));
                    }
                }
                let v = json!({
                    "sha": sha,
                    "url": api(&format!("git/trees/{sha}")),
                    "tree": entries,
                    "truncated": self.truncated,
                });
                ok(200, &v)
            }
            (Method::Get, ["tarball", sha]) => {
                if !self.commits.contains_key(*sha) {
                    return error(404, "Not Found");
                }
                Response {
                    status: 302,
                    headers: vec![(
                        "location".to_owned(),
                        format!(
                            "{DOWNLOAD_HOST}{OWNER}/{REPO}/legacy.tar.gz/{sha}?token={DOWNLOAD_TOKEN}"
                        ),
                    )],
                    body: String::new(),
                }
            }
            (Method::Get, ["git", "blobs", sha]) => {
                let Some(data) = self.blobs.get(*sha) else {
                    return error(404, "Not Found");
                };
                let data = self.tampered.get(*sha).unwrap_or(data);
                // GitHub breaks base64 content into lines.
                let encoded = base64::encode(data);
                let wrapped: Vec<&str> = encoded
                    .as_bytes()
                    .chunks(60)
                    .map(|c| std::str::from_utf8(c).expect("ascii"))
                    .collect();
                let v = json!({
                    "sha": sha,
                    "node_id": "B_sim0001",
                    "size": data.len(),
                    "url": api(&format!("git/blobs/{sha}")),
                    "content": format!("{}\n", wrapped.join("\n")),
                    "encoding": "base64",
                });
                ok(200, &v)
            }
            (Method::Post, ["git", "trees"]) => {
                let Some(entries) = body["tree"].as_array() else {
                    return error(422, "Invalid request.");
                };
                let mut root = match body.get("base_tree") {
                    None | Some(Value::Null) => Node::Dir(BTreeMap::new()),
                    Some(Value::String(b)) if self.trees.contains_key(b) => self.load(b),
                    Some(_) => return error(422, "base_tree is not a valid tree"),
                };
                let entries = entries.clone();
                if let Err(what) = self.apply(&mut root, &entries) {
                    return error(422, what);
                }
                let sha = self.store(&root);
                let top: Vec<Value> = self.trees[&sha]
                    .iter()
                    .map(|e| self.entry_json(e, &e.name))
                    .collect();
                let v = json!({"sha": sha, "url": api(&format!("git/trees/{sha}")), "tree": top, "truncated": false});
                ok(201, &v)
            }
            (Method::Post, ["git", "commits"]) => {
                let Some(message) = body["message"].as_str() else {
                    return error(422, "message is missing");
                };
                let Some(tree) = body["tree"].as_str() else {
                    return error(422, "tree is missing");
                };
                if !self.trees.contains_key(tree) {
                    return error(422, "Tree SHA does not exist");
                }
                let parents: Vec<String> = match body.get("parents") {
                    None => Vec::new(),
                    Some(Value::Array(a)) => a
                        .iter()
                        .filter_map(|p| p.as_str().map(str::to_owned))
                        .collect(),
                    Some(_) => return error(422, "parents is invalid"),
                };
                if parents.iter().any(|p| !self.commits.contains_key(p)) {
                    return error(422, "Parent SHA does not exist or is not a commit object");
                }
                let author = match body.get("author") {
                    None => None,
                    Some(a) => match (a["name"].as_str(), a["email"].as_str()) {
                        (Some(n), Some(e)) => Some((n.to_owned(), e.to_owned())),
                        _ => return error(422, "author needs name and email"),
                    },
                };
                let sha = self.write_commit(tree, &parents, message, author);
                ok(201, &self.commit_json(&sha))
            }
            (Method::Patch, ["git", "refs", "heads", branch @ ..]) => {
                if branch.join("/") != BRANCH || self.head.is_none() {
                    return error(422, "Reference does not exist");
                }
                let Some(sha) = body["sha"].as_str().map(str::to_owned) else {
                    return error(422, "sha is missing");
                };
                if !self.commits.contains_key(&sha) {
                    return error(422, "Object does not exist");
                }
                let force = body["force"].as_bool().unwrap_or(false);
                let current = self.head.clone().unwrap_or_default();
                if !force && !self.is_ancestor(&current, &sha) {
                    return error(422, "Update is not a fast forward");
                }
                self.head = Some(sha.clone());
                ok(200, &self.ref_json(&sha))
            }
            _ => error(404, "Not Found"),
        }
    }

    /// Commits files straight into the model on top of the branch, as a
    /// writer outside the adapter would. Each file is (path, mode, content).
    pub fn commit_files(&mut self, files: &[(&str, &str, &str)], message: &str) -> String {
        let entries: Vec<Value> = files
            .iter()
            .map(|(p, m, c)| json!({"path": p, "mode": m, "type": "blob", "content": c}))
            .collect();
        self.commit_entries(&entries, message)
    }

    /// Commits raw create tree entries straight into the model on top of
    /// the branch, for example a submodule entry.
    pub fn commit_entries(&mut self, entries: &[Value], message: &str) -> String {
        let parent = self.head.clone().expect("a branch");
        let base = self.commits[&parent].tree.clone();
        let mut root = self.load(&base);
        self.apply(&mut root, entries).expect("seed entries");
        let tree = self.store(&root);
        let sha = self.write_commit(&tree, &[parent], message, None);
        self.head = Some(sha.clone());
        sha
    }

    /// Every file of a commit, path to content.
    pub fn files_at(&self, commit: &str) -> BTreeMap<String, String> {
        let mut flat = Vec::new();
        self.flatten(&self.commits[commit].tree, "", &mut flat);
        flat.iter()
            .filter(|e| e["type"] == "blob")
            .map(|e| {
                let sha = e["sha"].as_str().unwrap_or_default();
                let text = String::from_utf8_lossy(&self.blobs[sha]).into_owned();
                (e["path"].as_str().unwrap_or_default().to_owned(), text)
            })
            .collect()
    }
}

impl Sim {
    /// A repository whose branch holds one commit with an empty tree.
    pub fn new() -> Self {
        let mut s = State {
            blobs: HashMap::new(),
            tampered: HashMap::new(),
            trees: HashMap::new(),
            commits: HashMap::new(),
            head: None,
            truncated: false,
            sizeless: false,
            log: Vec::new(),
            downloads: Vec::new(),
            download_answer: None,
            pax_all: false,
            send_length: false,
            download_read: 0,
            link: false,
            page_cap: None,
            hooks: Vec::new(),
            clock: 0,
            next_time: None,
        };
        let empty = s.write_tree(Vec::new());
        assert_eq!(empty, "4b825dc642cb6eb9a060e54bf8d69288fbee4904");
        let first = s.write_commit(&empty, &[], "initial commit", None);
        s.head = Some(first);
        Sim(Rc::new(RefCell::new(s)))
    }

    /// A repository already holding `files` (path, content).
    pub fn with_files(files: &[(&str, &str)]) -> Self {
        let sim = Self::new();
        let files: Vec<(&str, &str, &str)> =
            files.iter().map(|(p, c)| (*p, "100644", *c)).collect();
        sim.0.borrow_mut().commit_files(&files, "existing notes");
        sim
    }

    /// Sets the time the next commit gets, `YYYY-MM-DDTHH:MM:SSZ`. Each
    /// commit after it is one second later.
    pub fn set_time(&self, iso: &str) {
        let t = kb_core::dates::unix_from_iso(iso).expect("a time as YYYY-MM-DDTHH:MM:SSZ");
        self.0.borrow_mut().next_time = Some(t);
    }

    pub fn hook(&self, hook: Hook) {
        self.0.borrow_mut().hooks.push(hook);
    }

    pub fn head(&self) -> String {
        self.0.borrow().head.clone().expect("a branch")
    }

    /// Method and path of every request so far.
    pub fn calls(&self) -> Vec<(Method, String)> {
        self.0
            .borrow()
            .log
            .iter()
            .map(|r| (r.method, r.path.clone()))
            .collect()
    }

    /// Forgets the requests logged so far.
    pub fn clear_log(&self) {
        self.0.borrow_mut().log.clear();
    }

    /// True when any request since the log was cleared wrote something.
    pub fn wrote(&self) -> bool {
        self.calls().iter().any(|(m, _)| *m != Method::Get)
    }
}

impl Sim {
    fn send_api(&self, request: Request) -> Result<Response, TransportError> {
        let mut s = self.0.borrow_mut();
        s.log.push(request.clone());
        let bare = request.path.split('?').next().unwrap_or("").to_owned();
        let mut chosen = None;
        for (i, h) in s.hooks.iter_mut().enumerate() {
            if h.method == request.method && bare.contains(h.path) {
                if h.skip == 0 {
                    chosen = Some(i);
                    break;
                }
                h.skip -= 1;
            }
        }
        let Some(i) = chosen else {
            return Ok(s.handle(&request));
        };
        let hook = s.hooks.remove(i);
        if let Some(f) = hook.before {
            f(&mut s);
        }
        if hook.no_answer {
            return Err(TransportError);
        }
        let answer = if hook.handle {
            s.handle(&request)
        } else {
            error(500, "not handled")
        };
        Ok(match hook.rewrite {
            Some(f) => f(answer),
            None => answer,
        })
    }
}

/// One entry of a built archive: path, tar type flag, content, link target.
pub type TarEntry = (String, u8, Vec<u8>, String);

fn put_field(h: &mut [u8; 512], at: usize, bytes: &[u8]) {
    h[at..at + bytes.len()].copy_from_slice(bytes);
}

pub fn tar_header(name: &str, prefix: &str, size: usize, kind: u8, link: &str) -> [u8; 512] {
    let mut h = [0u8; 512];
    put_field(&mut h, 0, &name.as_bytes()[..name.len().min(100)]);
    put_field(&mut h, 100, b"0000644\0");
    put_field(&mut h, 108, b"0000000\0");
    put_field(&mut h, 116, b"0000000\0");
    put_field(&mut h, 124, format!("{size:011o}\0").as_bytes());
    put_field(&mut h, 136, b"14712345670\0");
    put_field(&mut h, 148, b"        ");
    h[156] = kind;
    put_field(&mut h, 157, &link.as_bytes()[..link.len().min(100)]);
    put_field(&mut h, 257, b"ustar\0");
    put_field(&mut h, 263, b"00");
    put_field(&mut h, 345, prefix.as_bytes());
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    put_field(&mut h, 148, format!("{sum:06o}\0 ").as_bytes());
    h
}

pub fn tar_body(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(data);
    let pad = (512 - data.len() % 512) % 512;
    out.extend(std::iter::repeat_n(0u8, pad));
}

/// One pax record, its length counting itself.
pub fn pax_record(key: &str, value: &str) -> String {
    let rest = format!(" {key}={value}\n");
    let mut len = rest.len() + 1;
    while format!("{len}{rest}").len() != len {
        len += 1;
    }
    format!("{len}{rest}")
}

/// A tar file as `git archive` writes it: a pax global header naming the
/// commit, then every entry under `top/`, then two zero blocks. A path too
/// long for the name field goes into the ustar prefix when it fits, into a
/// pax header otherwise (or always, with `pax_all`).
pub fn build_tar(top: &str, commit: &str, entries: &[TarEntry], pax_all: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let global = pax_record("comment", commit);
    out.extend_from_slice(&tar_header("pax_global_header", "", global.len(), b'g', ""));
    tar_body(&mut out, global.as_bytes());
    out.extend_from_slice(&tar_header(&format!("{top}/"), "", 0, b'5', ""));
    for (path, kind, content, link) in entries {
        let full = format!("{top}/{path}");
        let split = full
            .char_indices()
            .filter(|(_, c)| *c == '/')
            .map(|(i, _)| i)
            .find(|&i| i <= 155 && full.len() - i - 1 <= 100);
        let (name, prefix) = if pax_all || (full.len() > 100 && split.is_none()) {
            let rec = pax_record("path", &full);
            out.extend_from_slice(&tar_header("pax-header", "", rec.len(), b'x', ""));
            tar_body(&mut out, rec.as_bytes());
            ("truncated-name".to_owned(), String::new())
        } else if full.len() > 100 {
            let i = split.unwrap_or(0);
            (full[i + 1..].to_owned(), full[..i].to_owned())
        } else {
            (full.clone(), String::new())
        };
        out.extend_from_slice(&tar_header(&name, &prefix, content.len(), *kind, link));
        tar_body(&mut out, content);
    }
    out.extend(std::iter::repeat_n(0u8, 1024));
    out
}

/// A gzip stream of `data`, one member, with its CRC-32 and length.
pub fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
    out.extend(miniz_oxide::deflate::compress_to_vec(data, 6));
    out.extend_from_slice(&crate::archive::crc32(0, data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

impl State {
    /// The archive of a commit, as GitHub's tarball endpoint sends it.
    pub fn tarball(&self, commit: &str) -> Vec<u8> {
        let mut flat = Vec::new();
        self.flatten(&self.commits[commit].tree, "", &mut flat);
        let mut entries: Vec<TarEntry> = Vec::new();
        for e in &flat {
            let path = e["path"].as_str().unwrap_or_default().to_owned();
            let sha = e["sha"].as_str().unwrap_or_default();
            match (e["type"].as_str(), e["mode"].as_str()) {
                (Some("blob"), Some("120000")) => {
                    let target = String::from_utf8_lossy(&self.blobs[sha]).into_owned();
                    entries.push((path, b'2', Vec::new(), target));
                }
                (Some("blob"), _) => {
                    entries.push((path, b'0', self.blobs[sha].clone(), String::new()))
                }
                (Some("tree"), _) => {
                    entries.push((format!("{path}/"), b'5', Vec::new(), String::new()))
                }
                _ => {}
            }
        }
        let top = format!("{OWNER}-{REPO}-{}", &commit[..7]);
        gzip(&build_tar(&top, commit, &entries, self.pax_all))
    }
}

impl Sim {
    /// Every archive download so far.
    pub fn downloads(&self) -> Vec<Download> {
        self.0.borrow().downloads.clone()
    }
}

impl Transport for Sim {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        self.send_api(request)
    }

    /// The download host: the archive of the commit the link names, when
    /// the link holds the temporary token and the request holds no
    /// Authorization header (refused with 400 here, so a test notices).
    async fn download(&self, d: Download) -> Result<Downloaded, TransportError> {
        let mut s = self.0.borrow_mut();
        s.downloads.push(d.clone());
        if let Some((status, body)) = s.download_answer.take() {
            return Ok(Downloaded {
                status,
                body,
                over_cap: false,
            });
        }
        if d.header("authorization").is_some() {
            return Ok(Downloaded {
                status: 400,
                body: b"an archive link takes no credential".to_vec(),
                over_cap: false,
            });
        }
        let start = format!("{DOWNLOAD_HOST}{OWNER}/{REPO}/legacy.tar.gz/");
        let query = format!("?token={DOWNLOAD_TOKEN}");
        let Some(sha) = d
            .url
            .strip_prefix(&start)
            .and_then(|r| r.strip_suffix(&query))
        else {
            return Ok(Downloaded {
                status: 404,
                body: Vec::new(),
                over_cap: false,
            });
        };
        if !s.commits.contains_key(sha) {
            return Ok(Downloaded {
                status: 404,
                body: Vec::new(),
                over_cap: false,
            });
        }
        let full = s.tarball(sha);
        // Read as a transport does: refused on its length, or chunk by
        // chunk up to the cap.
        let length = s.send_length.then(|| full.len().to_string());
        let Ok(mut body) = CappedBody::new(d.max_bytes, length.as_deref()) else {
            return Ok(Downloaded {
                status: 200,
                body: Vec::new(),
                over_cap: true,
            });
        };
        let mut over_cap = false;
        for chunk in full.chunks(1024) {
            if body.push(chunk).is_err() {
                over_cap = true;
                break;
            }
        }
        s.download_read = body.len();
        Ok(Downloaded {
            status: 200,
            body: body.into_bytes(),
            over_cap,
        })
    }
}
