// Local stand-ins for the outside world of the scripted client test.
//
// 1. A simulated GitHub on one port, standing in for https://github.com and
//    https://api.github.com (the Worker reaches it through the local only
//    switch LOCAL_GITHUB):
//    - the OAuth app: /login/oauth/authorize answers at once with a code for
//      the user the test chose (sim.nextUser), /login/oauth/access_token
//      exchanges it, /user says who it is;
//    - the Git Data API for one repository and one branch: ref, commits,
//      trees (with recursive), blobs, create tree, create commit, move the
//      branch with force false; the tarball endpoint (a redirect to the
//      download host, served here under /codeload/, which refuses a
//      credential). Blob shas are real git blob shas; tree and
//      commit shas are sha1 of their content, which is all the adapter
//      checks.
// 2. A server of Client ID Metadata Documents (LOCAL_CIMD_MAP sends the
//    https origin of the test client here): one good document and several
//    bad ones.
//
// Every value here is invented for the test.

import http from "node:http";
import crypto from "node:crypto";
import zlib from "node:zlib";

export const GITHUB_PORT = 8793;
export const CIMD_PORT = 8790;
export const CLIENT_ID_VALUE = "Iv1.localtestclient";
export const CLIENT_SECRET_VALUE = "local-test-client-secret";
export const NOTES_TOKEN_VALUE = "local-test-notes-token";
export const OWNER = "example-owner";
export const REPO = "example-notes";
export const BRANCH = "main";
export const CIMD_ORIGIN = "https://client.kb-local.test";
export const REDIRECT = "http://127.0.0.1:8791/callback";
export const CLIENT_NAME = "kb local test client";
// The crate's cap (oauth_provider::clients::MAX_DOCUMENT_BYTES).
export const DOC_CAP = 5 * 1024;

const sha1 = (data) => crypto.createHash("sha1").update(data).digest("hex");

// ---------------------------------------------------------------- git

export class Repo {
  constructor(files) {
    this.blobs = new Map();
    this.trees = new Map();
    this.commits = new Map();
    this.n = 0;
    const root = this.buildTree(files);
    const first = this.makeCommit(root, [], "seed", null);
    this.head = first;
  }

  putBlob(content) {
    const buf = Buffer.from(content, "utf8");
    const sha = sha1(Buffer.concat([Buffer.from(`blob ${buf.length}\0`), buf]));
    this.blobs.set(sha, buf);
    return sha;
  }

  // files: { "a/b.md": "text" } or { path: { mode, sha } } entries.
  buildTree(flat) {
    const here = new Map();
    const sub = new Map();
    for (const [path, v] of Object.entries(flat)) {
      const i = path.indexOf("/");
      if (i < 0) {
        const entry = typeof v === "string" ? { mode: "100644", sha: this.putBlob(v) } : v;
        here.set(path, { ...entry, type: "blob" });
      } else {
        const dir = path.slice(0, i);
        if (!sub.has(dir)) sub.set(dir, {});
        sub.get(dir)[path.slice(i + 1)] = v;
      }
    }
    for (const [dir, inner] of sub) {
      here.set(dir, { mode: "040000", type: "tree", sha: this.buildTree(inner) });
    }
    const entries = [...here.entries()]
      .map(([name, e]) => ({ name, mode: e.mode, type: e.type, sha: e.sha }))
      .sort((a, b) => (a.name < b.name ? -1 : 1));
    const sha = sha1("tree " + JSON.stringify(entries));
    this.trees.set(sha, entries);
    return sha;
  }

  makeCommit(tree, parents, message, author) {
    const sha = sha1("commit " + JSON.stringify({ tree, parents, message, author, n: this.n++ }));
    // Each commit is one second after the one before, from 15 January 2027.
    const date = new Date((1_800_000_000 + this.n) * 1000).toISOString().replace(".000Z", "Z");
    this.commits.set(sha, { tree, parents, message, author, date });
    return sha;
  }

  // Every entry under a tree, files as { mode, sha } by full path.
  flatFiles(treeSha, prefix = "", out = {}) {
    for (const e of this.trees.get(treeSha)) {
      const p = prefix + e.name;
      if (e.type === "tree") this.flatFiles(e.sha, p + "/", out);
      else out[p] = { mode: e.mode, sha: e.sha };
    }
    return out;
  }

  listing(treeSha, recursive, prefix = "", out = []) {
    for (const e of this.trees.get(treeSha)) {
      const item = { path: prefix + e.name, mode: e.mode, type: e.type, sha: e.sha };
      if (e.type === "blob") item.size = this.blobs.get(e.sha).length;
      out.push(item);
      if (recursive && e.type === "tree") this.listing(e.sha, true, prefix + e.name + "/", out);
    }
    return out;
  }

  isAncestor(maybe, of) {
    const seen = new Set();
    const stack = [of];
    while (stack.length) {
      const c = stack.pop();
      if (c === maybe) return true;
      if (seen.has(c)) continue;
      seen.add(c);
      stack.push(...(this.commits.get(c)?.parents ?? []));
    }
    return false;
  }

  fileAtHead(path) {
    const files = this.flatFiles(this.commits.get(this.head).tree);
    const f = files[path];
    return f ? this.blobs.get(f.sha).toString("utf8") : null;
  }
}

// ---------------------------------------------------------------- GitHub

export const sim = {
  nextUser: { id: 1000001, login: "sample-login" },
  codes: new Map(),
  userTokens: new Map(),
  repo: null,
  hits: [],
  downloads: [],
  // The query strings of every GET commits request (the commit listing).
  commitLists: [],
};

function send(res, status, body, headers = {}) {
  res.writeHead(status, { "Content-Type": "application/json", ...headers });
  res.end(body === undefined ? "" : JSON.stringify(body));
}

function readBody(req) {
  return new Promise((resolve) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
  });
}

async function github(req, res) {
  const url = new URL(req.url, `http://127.0.0.1:${GITHUB_PORT}`);
  const path = url.pathname;
  sim.hits.push(`${req.method} ${path}`);
  if (req.method === "GET" && path === "/login/oauth/authorize") {
    const redirect = url.searchParams.get("redirect_uri");
    if (url.searchParams.get("client_id") !== CLIENT_ID_VALUE || !redirect) return send(res, 400, { error: "bad request" });
    const code = "simcode_" + crypto.randomBytes(12).toString("hex");
    sim.codes.set(code, { ...sim.nextUser, redirect });
    const to = new URL(redirect);
    to.searchParams.set("code", code);
    to.searchParams.set("state", url.searchParams.get("state") ?? "");
    res.writeHead(302, { Location: to.toString() });
    return res.end();
  }
  if (req.method === "POST" && path === "/login/oauth/access_token") {
    const f = new URLSearchParams(await readBody(req));
    const c = sim.codes.get(f.get("code"));
    const ok = c && f.get("client_id") === CLIENT_ID_VALUE && f.get("client_secret") === CLIENT_SECRET_VALUE && f.get("redirect_uri") === c.redirect;
    if (!ok) return send(res, 200, { error: "bad_verification_code" });
    sim.codes.delete(f.get("code"));
    const t = "gho_sim_" + crypto.randomBytes(12).toString("hex");
    sim.userTokens.set(t, c);
    return send(res, 200, { access_token: t, token_type: "bearer", scope: "" });
  }
  if (req.method === "GET" && path === "/user") {
    const t = (req.headers.authorization ?? "").replace(/^Bearer /, "");
    const u = sim.userTokens.get(t);
    if (!u) return send(res, 401, { message: "Bad credentials" });
    return send(res, 200, { login: u.login, id: u.id, type: "User" });
  }
  // The archive read: the tarball endpoint answers with a redirect to the
  // download host, which the Worker maps to /codeload/ here. The download
  // must come without the token.
  let am;
  if (req.method === "GET" && (am = new RegExp(`^/repos/${OWNER}/${REPO}/tarball/([0-9a-f]{40})$`).exec(path))) {
    if (req.headers.authorization !== `Bearer ${NOTES_TOKEN_VALUE}`) return send(res, 401, { message: "Bad credentials" });
    if (!sim.repo.commits.has(am[1])) return send(res, 404, { message: "Not Found" });
    res.writeHead(302, { Location: `https://codeload.github.com/${OWNER}/${REPO}/legacy.tar.gz/${am[1]}?token=${DOWNLOAD_TOKEN}` });
    return res.end();
  }
  if (req.method === "GET" && (am = new RegExp(`^/codeload/${OWNER}/${REPO}/legacy\\.tar\\.gz/([0-9a-f]{40})$`).exec(path))) {
    sim.downloads.push({ authorization: req.headers.authorization ?? null });
    if (req.headers.authorization) return send(res, 400, { message: "an archive link takes no credential" });
    if (url.searchParams.get("token") !== DOWNLOAD_TOKEN || !sim.repo.commits.has(am[1])) return send(res, 404, { message: "Not Found" });
    const body = tarball(sim.repo, am[1]);
    res.writeHead(200, { "Content-Type": "application/x-gzip", "Content-Length": body.length });
    return res.end(body);
  }
  // The commit listing of kb_history: the first parent chain from sha,
  // newest first, the commits that changed path within since and until.
  if (req.method === "GET" && path === `/repos/${OWNER}/${REPO}/commits`) {
    if (req.headers.authorization !== `Bearer ${NOTES_TOKEN_VALUE}`) return send(res, 401, { message: "Bad credentials" });
    sim.commitLists.push(url.search);
    const r = sim.repo;
    const q = url.searchParams;
    const start = q.get("sha") ?? r.head;
    if (!r.commits.has(start)) return send(res, 404, { message: "Not Found" });
    const want = q.get("path") ?? "";
    const since = q.get("since");
    const until = q.get("until");
    const perPage = Math.min(100, Math.max(1, Number(q.get("per_page") ?? 30)));
    const page = Math.max(1, Number(q.get("page") ?? 1));
    const under = (p) => want === "" || p === want || p.startsWith(`${want}/`);
    const slice = (commit) => JSON.stringify(Object.entries(r.flatFiles(r.commits.get(commit).tree)).filter(([p]) => under(p)).sort());
    const found = [];
    for (let c = start; c; c = r.commits.get(c).parents[0]) {
      const info = r.commits.get(c);
      const parent = info.parents[0];
      const changed = want === "" || slice(c) !== (parent ? slice(parent) : "[]");
      if (changed && (!since || info.date >= since) && (!until || info.date <= until)) found.push(c);
    }
    const items = found.slice((page - 1) * perPage, page * perPage).map((sha) => {
      const info = r.commits.get(sha);
      const who = { name: "Example Author", email: "author@example.invalid", date: info.date };
      return { sha, commit: { author: who, committer: who, message: info.message }, author: { login: "sim-user" }, parents: info.parents.map((p) => ({ sha: p })) };
    });
    return send(res, 200, items);
  }
  const prefix = `/repos/${OWNER}/${REPO}/git/`;
  if (!path.startsWith(prefix)) return send(res, 404, { message: "Not Found" });
  if (req.headers.authorization !== `Bearer ${NOTES_TOKEN_VALUE}`) return send(res, 401, { message: "Bad credentials" });
  const rest = path.slice(prefix.length);
  const r = sim.repo;
  const ref = () => ({ ref: `refs/heads/${BRANCH}`, object: { sha: r.head, type: "commit" } });
  if (req.method === "GET" && rest === `ref/heads/${BRANCH}`) return send(res, 200, ref());
  let m;
  if (req.method === "GET" && (m = /^commits\/([0-9a-f]{40})$/.exec(rest))) {
    const c = r.commits.get(m[1]);
    if (!c) return send(res, 404, { message: "Not Found" });
    return send(res, 200, { sha: m[1], tree: { sha: c.tree }, parents: c.parents.map((sha) => ({ sha })), message: c.message });
  }
  if (req.method === "GET" && (m = /^trees\/([0-9a-f]{40})$/.exec(rest))) {
    if (!r.trees.has(m[1])) return send(res, 404, { message: "Not Found" });
    const recursive = url.searchParams.get("recursive") === "1";
    return send(res, 200, { sha: m[1], tree: r.listing(m[1], recursive), truncated: false });
  }
  if (req.method === "GET" && (m = /^blobs\/([0-9a-f]{40})$/.exec(rest))) {
    const b = r.blobs.get(m[1]);
    if (!b) return send(res, 404, { message: "Not Found" });
    return send(res, 200, { sha: m[1], size: b.length, encoding: "base64", content: b.toString("base64") });
  }
  if (req.method === "POST" && rest === "trees") {
    const body = JSON.parse(await readBody(req));
    if (!r.trees.has(body.base_tree)) return send(res, 422, { message: "base tree" });
    const flat = r.flatFiles(body.base_tree);
    for (const e of body.tree) {
      if (e.content !== undefined) flat[e.path] = { mode: e.mode, sha: r.putBlob(e.content) };
      else if (e.sha === null) delete flat[e.path];
      else flat[e.path] = { mode: e.mode, sha: e.sha };
    }
    const sha = r.buildTree(flat);
    return send(res, 201, { sha, tree: r.listing(sha, false) });
  }
  if (req.method === "POST" && rest === "commits") {
    const body = JSON.parse(await readBody(req));
    if (!r.trees.has(body.tree) || !body.parents.every((p) => r.commits.has(p))) return send(res, 422, { message: "bad commit" });
    const sha = r.makeCommit(body.tree, body.parents, body.message, body.author ?? null);
    return send(res, 201, { sha, tree: { sha: body.tree }, parents: body.parents.map((p) => ({ sha: p })), message: body.message });
  }
  if (req.method === "PATCH" && rest === `refs/heads/${BRANCH}`) {
    const body = JSON.parse(await readBody(req));
    if (!r.commits.has(body.sha)) return send(res, 422, { message: "unknown sha" });
    if (body.force !== false || !r.isAncestor(r.head, body.sha)) return send(res, 422, { message: "Update is not a fast forward" });
    r.head = body.sha;
    return send(res, 200, ref());
  }
  return send(res, 404, { message: "Not Found" });
}


// ---------------------------------------------------------------- archive

const DOWNLOAD_TOKEN = "sim-download-token-77d";

function tarHeader(name, size, type, prefix = "") {
  const h = Buffer.alloc(512);
  h.write(name.slice(0, 100), 0, "utf8");
  h.write("0000644\0", 100);
  h.write("0000000\0", 108);
  h.write("0000000\0", 116);
  h.write(size.toString(8).padStart(11, "0") + "\0", 124);
  h.write("14712345670\0", 136);
  h.write("        ", 148);
  h.write(type, 156);
  h.write("ustar\0", 257);
  h.write("00", 263);
  h.write(prefix, 345);
  let sum = 0;
  for (const b of h) sum += b;
  h.write(sum.toString(8).padStart(6, "0") + "\0 ", 148);
  return h;
}

function tarBody(data) {
  const pad = (512 - (data.length % 512)) % 512;
  return Buffer.concat([data, Buffer.alloc(pad)]);
}

function paxRecord(key, value) {
  const rest = ` ${key}=${value}\n`;
  let len = Buffer.byteLength(rest) + 1;
  while (String(len).length + Buffer.byteLength(rest) !== len) len++;
  return Buffer.from(`${len}${rest}`);
}

// The archive of a commit as git archive writes it: a pax global header,
// the top folder, every file (long paths in a pax header), two zero blocks.
export function tarball(repo, commit) {
  const top = `${OWNER}-${REPO}-${commit.slice(0, 7)}`;
  const parts = [];
  const g = paxRecord("comment", commit);
  parts.push(tarHeader("pax_global_header", g.length, "g"), tarBody(g));
  parts.push(tarHeader(`${top}/`, 0, "5"));
  const files = repo.flatFiles(repo.commits.get(commit).tree);
  for (const [path, f] of Object.entries(files).sort()) {
    const full = `${top}/${path}`;
    const data = repo.blobs.get(f.sha);
    let name = full;
    if (Buffer.byteLength(full) > 100) {
      const rec = paxRecord("path", full);
      parts.push(tarHeader("pax-header", rec.length, "x"), tarBody(rec));
      name = "long-name";
    }
    if (f.mode === "120000") parts.push(tarHeader(name, 0, "2"));
    else parts.push(tarHeader(name, data.length, "0"), tarBody(data));
  }
  parts.push(Buffer.alloc(1024));
  return zlib.gzipSync(Buffer.concat(parts));
}
// ---------------------------------------------------------------- CIMD

export const cimdHits = {};
export const cimdId = (name) => `${CIMD_ORIGIN}/oauth/${name}.json`;

function docFor(clientId, extra = {}) {
  return JSON.stringify({
    client_id: clientId,
    client_name: CLIENT_NAME,
    redirect_uris: [REDIRECT],
    grant_types: ["authorization_code", "refresh_token"],
    response_types: ["code"],
    token_endpoint_auth_method: "none",
    ...extra,
  });
}

const held = [];

function cimd(req, res) {
  cimdHits[req.url] = (cimdHits[req.url] ?? 0) + 1;
  const json = { "Content-Type": "application/json" };
  switch (req.url) {
    case "/oauth/client.json":
      res.writeHead(200, json);
      return res.end(docFor(cimdId("client")));
    case "/oauth/mismatch.json":
      res.writeHead(200, json);
      return res.end(docFor(cimdId("client")));
    case "/oauth/redirected.json":
      res.writeHead(302, { Location: "/oauth/redirect-target.json" });
      return res.end();
    case "/oauth/redirect-target.json":
      res.writeHead(200, json);
      return res.end(docFor(cimdId("redirected")));
    case "/oauth/large.json": {
      // No Content-Length: sent in chunks, so only a streamed cap stops it.
      res.writeHead(200, { ...json, "Transfer-Encoding": "chunked" });
      const doc = docFor(cimdId("large"), { padding: "x".repeat(DOC_CAP * 4) });
      for (let i = 0; i < doc.length; i += 1024) res.write(doc.slice(i, i + 1024));
      return res.end();
    }
    case "/oauth/html.json":
      res.writeHead(200, { "Content-Type": "text/html" });
      return res.end(docFor(cimdId("html")));
    case "/oauth/slow.json":
      // Never answers; the Worker must give up on its own.
      held.push(res);
      return undefined;
    case "/oauth/failing.json":
      res.writeHead(500, json);
      return res.end("{}");
    default:
      res.writeHead(404);
      return res.end();
  }
}

// ---------------------------------------------------------------- start

function listen(handler, port) {
  const server = http.createServer((req, res) => {
    Promise.resolve(handler(req, res)).catch((e) => {
      res.writeHead(500);
      res.end(String(e));
    });
  });
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", () => resolve(server));
  });
}

export async function startSims(files) {
  sim.repo = new Repo(files);
  const servers = [await listen(github, GITHUB_PORT), await listen(cimd, CIMD_PORT)];
  return () => {
    for (const r of held) r.destroy();
    for (const s of servers) {
      s.closeAllConnections?.();
      s.close();
    }
  };
}
