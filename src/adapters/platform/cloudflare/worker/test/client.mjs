// The scripted client test of the Worker under `wrangler dev`.
//
// It starts the simulated GitHub and the metadata document server
// (sim.mjs), then drives three running Workers that
// scripts/run-worker-test.ps1 started:
//   MAIN (8787): complete local settings;
//   MISSING (8788): NOTES_TOKEN missing;
//   REMOTE (8789): BASE_URL is not a loopback address but a local only
//   switch is on;
//   NOBACKUP (8794): complete local settings, no master key backup
//   confirmed, and KB_FIND_PLAN=paid (kb_find reads the archive);
//   SELFTEST (8795): complete local settings, the cipher self test made to
//   fail with the local only switch LOCAL_BREAK_SELF_TEST.
// MAIN, NOBACKUP and SELFTEST list the encrypted folders of LISTED in
// KB_ENCRYPTED_FOLDERS.
// It prints PASS or FAIL per item and per named sub check, writes a results
// file, and exits non zero on any failure. scripts/remove-worker-guards.ps1
// reads the names of the failed sub checks.
//
// Env: KB_MAIN, KB_MISSING, KB_REMOTE, KB_RESULTS_FILE, KB_TEST_WORKER_LOG,
//      KB_SUBREQUEST_BUDGET (default 33: two thirds of the free plan's 50),
//      KB_REVOKE_KEY, KB_WASM, KB_NOBACKUP, KB_SELFTEST, KB_MASTER_KEY_TEST
//      (a master key made for the run by run-worker-test.ps1).

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  startSims, sim, cimdHits, cimdId, REDIRECT, CLIENT_NAME, DOC_CAP, CIMD_ORIGIN,
  GITHUB_PORT, CLIENT_ID_VALUE,
} from "./sim.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const BASE = process.env.KB_MAIN ?? "http://127.0.0.1:8787";
const MISSING = process.env.KB_MISSING ?? "http://127.0.0.1:8788";
const REMOTE = process.env.KB_REMOTE ?? "http://127.0.0.1:8789";
const MCP = `${BASE}/mcp`;
const BUDGET = Number(process.env.KB_SUBREQUEST_BUDGET ?? 33);
const RESULTS = process.env.KB_RESULTS_FILE ?? path.join(here, "..", "..", "..", "..", "..", "logs", "worker-client-results.json");
const WORKER_LOG = process.env.KB_TEST_WORKER_LOG ?? "";
const REVOKE_KEY = process.env.KB_REVOKE_KEY ?? "";
// Slice 8: the Worker without a confirmed key backup, and the master key
// made for this run (never a real key).
const NOBACKUP = process.env.KB_NOBACKUP ?? "http://127.0.0.1:8794";
const SELFTEST = process.env.KB_SELFTEST ?? "http://127.0.0.1:8795";
// What run-worker-test.ps1 lists in KB_ENCRYPTED_FOLDERS (kept in step by
// hand). personal has an empty marker, vault a key Node made, locked no
// marker at all. old-vault holds a key but is not listed; journal has an
// empty marker and is not listed, so it is a plain folder.
// LISTED = "users/sample-user/personal,users/sample-user/vault,users/sample-user/locked"
const MASTER = process.env.KB_MASTER_KEY_TEST ?? "";
const WASM = process.env.KB_WASM ?? path.join(here, "..", "build", "worker", "index.wasm");
const CLIENT_ID = cimdId("client");

const ALLOWED = { id: 1000001, login: "sample-login" };
const NOT_ALLOWED = { id: 1000002, login: "sample-login-2" };
const NO_FOLDER = { id: 1000003, login: "sample-login-3" };

// The notes repository at the start.
const SEED = {
  "README.md": "# Notes\n\nStart with projects/README.md.\n",
  "projects/README.md": "# Projects\n\n- projects/alpha/overview.md\n",
  "projects/alpha/overview.md": "---\ntitle: Alpha\nupdated: 2026-12-01\n---\n\n# Alpha\n\nAn invented project.\n",
  "rules/org.md": "# Organization rules\n\n## Absolute rules\n\n- Never invent a fact.\n",
  "users/sample-user/README.md": "# Sample user\n\n- users/sample-user/notes.md\n",
  "users/sample-user/preferences.md": "# Preferences\n\n- Short answers.\n",
  "users/sample-user/notes.md": "# Notes\n\n## Log\n\n- first entry\n",
  "users/sample-user/to-edit.md": "# To edit\n\nThe old line.\n",
  "users/sample-user/to-move.md": "# To move\n\nMoves once.\n",
  ".kb/identities.toml": 'version = 1\n\n[[person]]\naccount = "github:1000001"\nfolder = "sample-user"\n\n[[person]]\naccount = "github:1000004"\nfolder = "other-user"\n',
};

// ---------------------------------------------------------------- encryption
//
// The formats of src/core/src/seal.rs, written again here on Node's own
// AES-GCM (OpenSSL), so the Worker's Web Crypto is checked against an
// independent implementation in both directions.

const masterBytes = () => Buffer.from(MASTER.slice("kbmk1_".length), "base64url");
const masterId = () => crypto.createHash("sha256").update(Buffer.concat([Buffer.from("kb-template master key id\0"), masterBytes()])).digest().subarray(0, 8).toString("hex");
const keyAad = (folder, id) => Buffer.from(`kb-template key 1\0${folder}\0${id}`);
const fileAad = (p, id) => Buffer.from(`kb-template file 1\0${p}\0${id}`);

function gcmSeal(key, aad, plain) {
  const iv = crypto.randomBytes(12);
  const c = crypto.createCipheriv("aes-256-gcm", key, iv);
  c.setAAD(aad);
  const body = Buffer.concat([c.update(plain), c.final()]);
  return Buffer.concat([iv, body, c.getAuthTag()]);
}

function gcmOpen(key, aad, raw) {
  const d = crypto.createDecipheriv("aes-256-gcm", key, raw.subarray(0, 12));
  d.setAAD(aad);
  d.setAuthTag(raw.subarray(raw.length - 16));
  return Buffer.concat([d.update(raw.subarray(12, raw.length - 16)), d.final()]);
}

function nodeMarker(folder, dataKey, id) {
  const wrapped = gcmSeal(masterBytes(), keyAad(folder, id), dataKey).toString("base64");
  return `version = 1\nkey = "${id}"\nmaster = "${masterId()}"\nwrapped = "${wrapped}"\n`;
}

function nodeSeal(p, dataKey, id, text) {
  const b64 = gcmSeal(dataKey, fileAad(p, id), Buffer.from(text, "utf8")).toString("base64");
  return `kb-sealed 1 ${id}\n${b64.match(/.{1,76}/g).join("\n")}\n`;
}

function nodeOpen(p, text) {
  const lines = text.split("\n");
  const id = lines[0].split(" ")[2];
  const folder = p.slice(0, p.lastIndexOf("/"));
  const fields = {};
  for (const l of (sim.repo.fileAtHead(`${folder}/.sensitive`) ?? "").split("\n")) {
    const m = /^(\w+) = "?([^"]*)"?$/.exec(l.trim());
    if (m) fields[m[1]] = m[2];
  }
  check(fields.key === id && fields.master === masterId(), "the marker does not name this key and master key");
  const dataKey = gcmOpen(masterBytes(), keyAad(folder, id), Buffer.from(fields.wrapped, "base64"));
  return gcmOpen(dataKey, fileAad(p, id), Buffer.from(lines.slice(1).join(""), "base64")).toString("utf8");
}

const NODE_TEXT = "# From the test\n\nEncrypted by Node, read by the Worker.\n";
if (MASTER) {
  const vaultKey = crypto.randomBytes(32);
  const vaultId = crypto.randomBytes(16).toString("hex");
  SEED["users/sample-user/personal/.sensitive"] = "";
  SEED["users/sample-user/vault/.sensitive"] = nodeMarker("users/sample-user/vault", vaultKey, vaultId);
  SEED["users/sample-user/vault/from-node.md"] = nodeSeal("users/sample-user/vault/from-node.md", vaultKey, vaultId, NODE_TEXT);
  const oldKey = crypto.randomBytes(32);
  const oldId = crypto.randomBytes(16).toString("hex");
  SEED["users/sample-user/old-vault/.sensitive"] = nodeMarker("users/sample-user/old-vault", oldKey, oldId);
  SEED["users/sample-user/old-vault/from-node.md"] = nodeSeal("users/sample-user/old-vault/from-node.md", oldKey, oldId, NODE_TEXT);
  SEED["users/sample-user/journal/.sensitive"] = "";
}

// ---------------------------------------------------------------- helpers

const b64url = (buf) => buf.toString("base64url");
const newVerifier = () => b64url(crypto.randomBytes(48));
const s256 = (v) => b64url(crypto.createHash("sha256").update(v).digest());
const seen = new Set(); // secrets seen in answers, for the log check

function check(cond, what) {
  if (!cond) throw new Error(what);
}

async function form(url, fields, headers = {}) {
  const r = await fetch(url, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded", ...headers },
    body: new URLSearchParams(fields).toString(),
  });
  let body = null;
  try { body = await r.json(); } catch { body = null; }
  return { status: r.status, body, headers: r.headers };
}

async function startConsent({ base = BASE, clientId = CLIENT_ID, resource = `${base}/mcp`, method = "S256", redirect = REDIRECT, verifier = newVerifier(), noChallenge = false } = {}) {
  const state = b64url(crypto.randomBytes(12));
  const q = new URLSearchParams({
    response_type: "code", client_id: clientId, redirect_uri: redirect, state,
    code_challenge: method === "S256" ? s256(verifier) : verifier,
    code_challenge_method: method, resource, scope: "mcp",
  });
  if (noChallenge) { q.delete("code_challenge"); q.delete("code_challenge_method"); }
  const r = await fetch(`${base}/authorize?${q}`, { redirect: "manual" });
  const text = await r.text();
  const setCookies = r.headers.getSetCookie?.() ?? [];
  const cookie = setCookies.map((c) => c.split(";")[0]).find((c) => c.startsWith("kb_bind_"));
  const pending = /name="pending" value="([A-Za-z0-9]+)"/.exec(text)?.[1];
  return { status: r.status, text, cookie, setCookies, pending, verifier, sentState: state, headers: r.headers, base, redirect };
}

async function decide(c, { scope = "write", decision = "approve", cookie = c.cookie, origin = c.base } = {}) {
  const headers = { "Content-Type": "application/x-www-form-urlencoded" };
  if (origin) headers.Origin = origin;
  if (cookie) headers.Cookie = cookie;
  return fetch(`${c.base}/authorize`, {
    method: "POST", redirect: "manual", headers,
    body: new URLSearchParams({ pending: c.pending ?? "", scope, decision }).toString(),
  });
}

function backAtClient(loc, c) {
  const u = new URL(loc);
  const code = u.searchParams.get("code");
  if (code) seen.add(code);
  return { refused: !code, status: 302, code, state: u.searchParams.get("state"), iss: u.searchParams.get("iss"), error: u.searchParams.get("error"), sentState: c.sentState, verifier: c.verifier };
}

// The whole sign in: consent page, the form, simulated GitHub, the callback.
async function authorize(opts = {}) {
  sim.nextUser = opts.user ?? ALLOWED;
  const c = await startConsent(opts);
  if (c.status !== 200 || !c.pending) return { refused: true, stage: "consent", status: c.status, text: c.text, location: c.headers.get("location") };
  const d = await decide(c, { scope: opts.scope ?? "write" });
  if (d.status !== 302) return { refused: true, stage: "decide", status: d.status, text: await d.text() };
  const gh = await fetch(d.headers.get("location"), { redirect: "manual" });
  const cb = gh.headers.get("location") ?? "";
  if (!cb.startsWith(BASE) && !cb.startsWith(c.base)) return { refused: true, stage: "github", status: gh.status, text: cb };
  const headers = opts.noCookieAtCallback ? {} : { Cookie: c.cookie };
  const r = await fetch(cb, { redirect: "manual", headers });
  if (r.status !== 302) return { refused: true, stage: "callback", status: r.status, text: await r.text() };
  return backAtClient(r.headers.get("location"), c);
}

// Consent answered with the cookie, the simulated GitHub passed: the
// callback URL the browser is sent to, not yet opened.
async function callbackUrl(opts = {}) {
  sim.nextUser = opts.user ?? ALLOWED;
  const c = await startConsent(opts);
  check(c.status === 200 && c.pending && c.cookie, `consent answered ${c.status}`);
  const d = await decide(c, { scope: opts.scope ?? "write" });
  check(d.status === 302, `decide answered ${d.status}`);
  const gh = await fetch(d.headers.get("location"), { redirect: "manual" });
  const cb = gh.headers.get("location") ?? "";
  check(cb.startsWith(`${BASE}/callback?`), `GitHub sent the browser to ${cb.slice(0, 80)}`);
  return { c, cb };
}

const showRefusal = (a) => (a.code ? `a code was issued` : `${a.stage ?? ""} ${a.status} ${String(a.text ?? a.error ?? "").replace(/\s+/g, " ").slice(0, 120)}`);

async function exchange(code, verifier, resource, base = BASE) {
  const f = { grant_type: "authorization_code", code, code_verifier: verifier, client_id: CLIENT_ID, redirect_uri: REDIRECT };
  if (resource) f.resource = resource;
  const r = await form(`${base}/oauth/token`, f);
  if (r.body?.access_token) { seen.add(r.body.access_token); seen.add(r.body.refresh_token); }
  return r;
}

async function refresh(token, extra = {}) {
  const r = await form(`${BASE}/oauth/token`, { grant_type: "refresh_token", refresh_token: token, client_id: CLIENT_ID, ...extra });
  if (r.body?.access_token) { seen.add(r.body.access_token); seen.add(r.body.refresh_token); }
  return r;
}

async function grant(scope = "write", base = BASE) {
  const a = await authorize({ scope, base });
  check(!a.refused, `sign in refused: ${showRefusal(a)}`);
  const t = await exchange(a.code, a.verifier, undefined, base);
  check(t.status === 200 && t.body?.access_token, `token failed (${t.status} ${JSON.stringify(t.body)})`);
  return t.body;
}

let rpcId = 0;
async function mcp(token, method, params = {}, { session, raw, base = BASE } = {}) {
  const headers = { "Content-Type": "application/json", Accept: "application/json, text/event-stream", "MCP-Protocol-Version": "2025-11-25" };
  if (token) headers.Authorization = `Bearer ${token}`;
  if (session) headers["Mcp-Session-Id"] = session;
  const body = raw ?? JSON.stringify({ jsonrpc: "2.0", id: ++rpcId, method, params });
  const r = await fetch(base === BASE ? MCP : `${base}/mcp`, { method: "POST", headers, body });
  const text = await r.text();
  let json = null;
  if ((r.headers.get("content-type") ?? "").includes("text/event-stream")) {
    const line = text.split("\n").find((l) => l.startsWith("data:"));
    json = line ? JSON.parse(line.slice(5)) : null;
  } else {
    try { json = JSON.parse(text); } catch { json = null; }
  }
  return { status: r.status, headers: r.headers, body: json, text, subrequests: Number(r.headers.get("x-kb-subrequests") ?? NaN) };
}

async function session(token, name = CLIENT_NAME, base = BASE) {
  const init = await mcp(token, "initialize", { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name, version: "0.0.0" } }, { base });
  check(init.status === 200, `initialize answered ${init.status} ${init.text.slice(0, 120)}`);
  const sid = init.headers.get("mcp-session-id");
  check(sid, "initialize gave no Mcp-Session-Id");
  return sid;
}

async function call(token, sid, name, args, base = BASE) {
  const r = await mcp(token, "tools/call", { name, arguments: args }, { session: sid, base });
  const text = r.body?.result?.content?.[0]?.text;
  let value = null;
  try { value = JSON.parse(text); } catch { value = null; }
  return { ...r, isError: r.body?.result?.isError === true || !!r.body?.error, value };
}

function headCommit() {
  const r = sim.repo;
  return { sha: r.head, ...r.commits.get(r.head) };
}

// ---------------------------------------------------------------- items

const items = [];
const item = (n, name, fn) => items.push({ n, name, fn });
const ctx = {};

item(1, "Builds, starts, refuses without login settings, 404 on unknown paths", async (sub) => {
  await sub("1.wasm_built", async () => {
    check(fs.existsSync(WASM), `${WASM} is missing`);
    check(fs.readFileSync(WASM).subarray(0, 4).equals(Buffer.from([0, 0x61, 0x73, 0x6d])), "not a wasm module");
    return "index.wasm present";
  });
  await sub("1.unknown_path_404", async () => {
    for (const p of ["/no-such-path", "/", "/mcp/extra", "/oauth/register"]) {
      const r = await fetch(`${BASE}${p}`, { redirect: "manual" });
      check(r.status === 404, `${p} answered ${r.status}`);
    }
    return "unknown paths and the closed registration route answer 404";
  });
  await sub("1.missing_setting_refuses", async () => {
    for (const p of ["/.well-known/oauth-authorization-server", "/authorize", "/mcp", "/no-such-path"]) {
      const r = await fetch(`${MISSING}${p}`, { redirect: "manual" });
      const t = await r.text();
      check(r.status === 503, `${MISSING}${p} answered ${r.status}`);
      check(t.includes("NOTES_TOKEN"), `the refusal does not name the missing setting`);
      check(!t.includes("local-test"), "the refusal shows a value");
    }
    return "a Worker without NOTES_TOKEN answers every path with 503 naming the setting";
  });
  await sub("1.local_switch_off_loopback", async () => {
    const r = await fetch(`${REMOTE}/.well-known/oauth-authorization-server`);
    const t = await r.text();
    check(r.status === 503 && /LOCAL_[A-Z_]+ is a local only switch/.test(t), `answered ${r.status} ${t.slice(0, 80)}`);
    return "a local only switch with a non loopback BASE_URL: 503";
  });
});

item(2, "Discovery: RFC 9728 and RFC 8414 metadata, registration off", async (sub) => {
  await sub("2.resource_metadata", async () => {
    const r = await fetch(`${BASE}/.well-known/oauth-protected-resource/mcp`);
    check(r.status === 200, `answered ${r.status}`);
    const m = await r.json();
    check(m.resource === MCP && m.authorization_servers?.includes(BASE), JSON.stringify(m));
    return `resource ${m.resource}`;
  });
  await sub("2.server_metadata", async () => {
    const r = await fetch(`${BASE}/.well-known/oauth-authorization-server`);
    check(r.status === 200, `answered ${r.status}`);
    const m = await r.json();
    ctx.asm = m;
    check(m.issuer === BASE && m.client_id_metadata_document_supported === true, JSON.stringify(m));
    return `issuer ${m.issuer}, CIMD supported`;
  });
  await sub("2.registration_off", async () => {
    check(ctx.asm && !("registration_endpoint" in ctx.asm), "registration_endpoint advertised");
    const r = await fetch(`${BASE}/oauth/register`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ redirect_uris: [REDIRECT] }) });
    check(r.status === 404, `POST /oauth/register answered ${r.status}`);
    return "no registration_endpoint, POST /oauth/register 404";
  });
});

item(3, "Client ID Metadata Documents and their fetch limits", async (sub) => {
  await sub("3.cimd_fetched", async () => {
    const before = cimdHits["/oauth/client.json"] ?? 0;
    const a = await authorize();
    check(!a.refused, `sign in refused: ${showRefusal(a)}`);
    check((cimdHits["/oauth/client.json"] ?? 0) > before, "the document was never fetched");
    check(a.state === a.sentState && a.iss === BASE, "state or iss missing");
    ctx.first = a;
    return "document fetched, code issued with state and iss";
  });
  const refusedAtConsent = async (clientId, path) => {
    const before = cimdHits[path] ?? 0;
    const t0 = Date.now();
    const c = await startConsent({ clientId });
    return { c, fetched: (cimdHits[path] ?? 0) - before, ms: Date.now() - t0 };
  };
  await sub("3.foreign_redirect_uri_refused", async () => {
    const c = await startConsent({ redirect: "http://127.0.0.1:8792/elsewhere" });
    check(c.status === 400 && !c.pending, `answered ${c.status}`);
    return "redirect_uri not in the document: 400, no consent";
  });
  await sub("3.doc_client_id_mismatch", async () => {
    const r = await refusedAtConsent(cimdId("mismatch"), "/oauth/mismatch.json");
    check(r.fetched > 0 && r.c.status === 400 && !r.c.pending, `fetched ${r.fetched}, answered ${r.c.status}`);
    return "client_id differs from its URL: 400";
  });
  await sub("3.doc_redirected", async () => {
    const r = await refusedAtConsent(cimdId("redirected"), "/oauth/redirected.json");
    check(r.fetched > 0, "never fetched");
    check((cimdHits["/oauth/redirect-target.json"] ?? 0) === 0, "the redirect was followed");
    check(r.c.status === 400 && !r.c.pending, `answered ${r.c.status}`);
    return "redirect not followed, 400";
  });
  await sub("3.doc_too_large", async () => {
    const r = await refusedAtConsent(cimdId("large"), "/oauth/large.json");
    check(r.fetched > 0 && r.c.status === 400, `fetched ${r.fetched}, answered ${r.c.status}`);
    return `chunked document over ${DOC_CAP} bytes: 400`;
  });
  await sub("3.doc_wrong_type", async () => {
    const r = await refusedAtConsent(cimdId("html"), "/oauth/html.json");
    check(r.fetched > 0 && r.c.status === 400, `fetched ${r.fetched}, answered ${r.c.status}`);
    return "document served as text/html: 400";
  });
  await sub("3.doc_timeout", async () => {
    const t0 = Date.now();
    const c = await Promise.race([
      startConsent({ clientId: cimdId("slow") }),
      new Promise((resolve) => setTimeout(() => resolve({ status: "no answer in 20 s" }), 20000)),
    ]);
    const ms = Date.now() - t0;
    check(c.status === 400, `answered ${c.status} after ${ms} ms`);
    check(ms < 15000, `took ${ms} ms`);
    return `a document that never answers: 400 after ${ms} ms`;
  });
  await sub("3.doc_ip_literal", async () => {
    const c = await startConsent({ clientId: "https://127.0.0.1/oauth/client.json" });
    check(c.status === 400 && !c.pending, `answered ${c.status}`);
    return "an IP literal client_id: 400";
  });
  await sub("3.doc_failure_cached", async () => {
    const first = await refusedAtConsent(cimdId("failing"), "/oauth/failing.json");
    check(first.fetched === 1 && first.c.status === 400, `first: fetched ${first.fetched}, ${first.c.status}`);
    const again = await refusedAtConsent(cimdId("failing"), "/oauth/failing.json");
    check(again.c.status === 400, `second answered ${again.c.status}`);
    check(again.fetched === 0, `fetched again ${again.fetched} time(s) within the retry window`);
    return "a failed document is not fetched again within five minutes";
  });
});

item(4, "Consent page and the browser binding", async (sub) => {
  let c;
  await sub("4.consent_page", async () => {
    sim.nextUser = ALLOWED;
    c = await startConsent();
    check(c.status === 200 && c.pending, `answered ${c.status} ${c.headers.get("location") ?? ""}`);
    check(c.text.includes(`<strong>${CLIENT_NAME}</strong>`), "client name not shown");
    check(c.text.includes("<strong>127.0.0.1:8791</strong>"), "redirect host not shown");
    check(c.text.includes('value="read" checked') && c.text.includes('value="write"'), "no read or write choice");
    check((c.headers.get("x-frame-options") ?? "") === "DENY", "the page can be framed");
    return "names the client and the redirect host, read chosen by default";
  });
  await sub("4.cookie_flags", async () => {
    check(c?.setCookies?.length, "no cookie set");
    const sc = c.setCookies.find((x) => x.startsWith("kb_bind_")) ?? "";
    const parts = sc.split(";").map((p) => p.trim());
    for (const f of ["HttpOnly", "SameSite=Lax", "Path=/"]) check(parts.includes(f), `${f} missing in ${sc}`);
    check(!parts.includes("Secure"), "Secure set on a loopback http server");
    return sc.replace(/=[A-Za-z0-9]+;/, "=<value>;");
  });
  await sub("4.state_cookie_mismatch_decide", async () => {
    const c2 = await startConsent();
    const noCookie = await decide(c2, { cookie: null });
    check(noCookie.status === 400, `no cookie: ${noCookie.status}`);
    const wrong = await decide(c2, { cookie: `${c2.cookie.split("=")[0]}=wrongvalue` });
    check(wrong.status === 400, `wrong cookie: ${wrong.status}`);
    return "the consent answer without the cookie or with a wrong one is refused";
  });
  await sub("4.decide_other_origin_refused", async () => {
    const c2 = await startConsent();
    const other = await decide(c2, { origin: "https://evil.example" });
    check(other.status === 403, `another origin: ${other.status}`);
    const after = await decide(c2);
    check(after.status === 302, `the same sign in from its own page answered ${after.status}`);
    return "the consent answer from another site, with the right cookie, is refused (403)";
  });
  await sub("4.decide_as_browser_sends", async () => {
    const c2 = await startConsent();
    check(c2.status === 200 && c2.pending, `consent page answered ${c2.status}`);
    const policy = (c2.headers.get("referrer-policy") ?? "").trim().toLowerCase();
    // The Origin a browser puts on a same origin form POST under that policy.
    const sendsOrigin = ["same-origin", "strict-origin", "strict-origin-when-cross-origin",
      "origin", "origin-when-cross-origin", "no-referrer-when-downgrade", "unsafe-url", ""];
    const origin = sendsOrigin.includes(policy) ? new URL(c2.base).origin : "null";
    const r = await decide(c2, { origin });
    check(r.status === 302, `policy "${policy}", Origin ${origin}: answered ${r.status}`);
    return `policy ${policy}: the form posted with Origin ${origin} goes on to GitHub (302)`;
  });
  await sub("4.decide_origin_null_refused", async () => {
    const c2 = await startConsent();
    const r = await decide(c2, { origin: "null" });
    const text = await r.text();
    check(r.status === 403, `Origin null: ${r.status}`);
    check(text.includes("Start connecting from the app again."), "the refusal does not say to start again from the app");
    return "a consent answer with Origin null is refused (403) and says to start again from the app";
  });
  await sub("4.state_cookie_mismatch_callback", async () => {
    const a = await authorize({ noCookieAtCallback: true });
    check(a.refused && a.stage === "callback" && a.status === 400 && !a.code, showRefusal(a));
    return "a callback without the cookie: 400, no code";
  });
  await sub("4.callback_without_cookie_keeps_sign_in", async () => {
    const { c, cb } = await callbackUrl();
    const bare = await fetch(cb, { redirect: "manual" });
    check(bare.status === 400, `without the cookie: ${bare.status}`);
    const real = await fetch(cb, { redirect: "manual", headers: { Cookie: c.cookie } });
    check(real.status === 302, `the browser after it: ${real.status}`);
    const back = backAtClient(real.headers.get("location"), c);
    check(back.code && back.state === c.sentState, "no code for the real browser");
    return "a request without the cookie (a prefetch, a preview) leaves the sign in to the real browser";
  });
  await sub("4.head_callback_does_nothing", async () => {
    const { c, cb } = await callbackUrl();
    const head = await fetch(cb, { method: "HEAD", redirect: "manual", headers: { Cookie: c.cookie } });
    check(head.status === 405, `HEAD answered ${head.status}`);
    const real = await fetch(cb, { redirect: "manual", headers: { Cookie: c.cookie } });
    check(real.status === 302 && backAtClient(real.headers.get("location"), c).code, `GET after HEAD answered ${real.status}`);
    const headAuth = await fetch(`${BASE}/authorize`, { method: "HEAD", redirect: "manual" });
    check(headAuth.status === 405, `HEAD /authorize answered ${headAuth.status}`);
    return "HEAD /callback and HEAD /authorize: 405, the sign in still works with GET";
  });
  await sub("4.callback_before_consent_refused", async () => {
    sim.nextUser = ALLOWED;
    const c = await startConsent();
    check(c.status === 200 && c.pending, `consent answered ${c.status}`);
    const gh = new URL(`http://127.0.0.1:${GITHUB_PORT}/login/oauth/authorize`);
    gh.search = new URLSearchParams({ client_id: CLIENT_ID_VALUE, redirect_uri: `${BASE}/callback`, state: c.pending, allow_signup: "false" }).toString();
    const g = await fetch(gh, { redirect: "manual" });
    const cb = g.headers.get("location") ?? "";
    check(cb.startsWith(`${BASE}/callback?`), `GitHub answered ${g.status}`);
    const r = await fetch(cb, { redirect: "manual", headers: { Cookie: c.cookie } });
    const loc = r.headers.get("location") ?? "";
    check(r.status === 400 && !loc.includes("code="), `a callback with no consent answered ${r.status} ${loc.slice(0, 60)}`);
    return "a callback for a sign in whose consent form was never answered: 400, no code";
  });
  await sub("4.cancel_returns_access_denied", async () => {
    const c3 = await startConsent();
    const d = await decide(c3, { decision: "cancel" });
    const loc = d.headers.get("location") ?? "";
    check(d.status === 302 && loc.startsWith(REDIRECT), `answered ${d.status}`);
    const u = new URL(loc);
    check(u.searchParams.get("error") === "access_denied" && !u.searchParams.get("code"), loc);
    return "cancel goes back with access_denied and no code";
  });
});

item(5, "PKCE: S256 only", async (sub) => {
  await sub("5.s256_only_advertised", async () => {
    check(JSON.stringify(ctx.asm?.code_challenge_methods_supported) === '["S256"]', JSON.stringify(ctx.asm?.code_challenge_methods_supported));
    return '["S256"]';
  });
  await sub("5.plain_refused", async () => {
    const c = await startConsent({ method: "plain" });
    check(c.status === 400 && !c.pending, `answered ${c.status}`);
    return "plain refused at /authorize";
  });
  await sub("5.no_challenge_refused", async () => {
    const c = await startConsent({ noChallenge: true });
    check(c.status === 400 && !c.pending, `answered ${c.status}`);
    return "no code_challenge at all: 400 at /authorize, no consent";
  });
  const a = await authorize();
  await sub("5.wrong_verifier_refused", async () => {
    check(!a.refused, showRefusal(a));
    const w = await exchange(a.code, newVerifier());
    check(w.status === 400 && w.body?.error === "invalid_grant", `${w.status} ${JSON.stringify(w.body)}`);
    return "invalid_grant";
  });
  await sub("5.s256_exchange", async () => {
    const t = await exchange(a.code, a.verifier);
    check(t.status === 200 && t.body?.access_token, `${t.status} ${JSON.stringify(t.body)}`);
    return "tokens issued";
  });
});

item(6, "Allowed list on the permanent id, folder from the identity map", async (sub) => {
  await sub("6.not_allowed_refused", async () => {
    const a = await authorize({ user: NOT_ALLOWED });
    check(a.refused && a.stage === "callback" && a.status === 403 && !a.code, showRefusal(a));
    check(/allowed list/.test(a.text ?? ""), "the page does not name the allowed list");
    return "an account not on the list: 403 at the callback, no code";
  });
  await sub("6.no_folder_refused", async () => {
    const a = await authorize({ user: NO_FOLDER });
    check(a.refused && a.status === 403 && !a.code, showRefusal(a));
    check(/identity map/.test(a.text ?? ""), "the page does not name the identity map");
    return "an allowed account with no folder in the map: 403, no code";
  });
  await sub("6.renamed_login_kept", async () => {
    const a = await authorize({ user: { id: ALLOWED.id, login: "renamed-login" } });
    check(!a.refused, showRefusal(a));
    return "the same id under another login still signs in";
  });
});

item(7, "Tokens, tools per scope, a tool call, a write landing as a commit", async (sub) => {
  await sub("7.token_issued", async () => {
    ctx.write = await grant("write");
    ctx.read = await grant("read");
    check(ctx.write.scope === "write" && ctx.read.scope === "read", `${ctx.write.scope} ${ctx.read.scope}`);
    return "a write grant and a read grant";
  });
  await sub("7.read_grant_tools", async () => {
    const sid = await session(ctx.read.access_token);
    const l = await mcp(ctx.read.access_token, "tools/list", {}, { session: sid });
    const names = (l.body?.result?.tools ?? []).map((t) => t.name).sort();
    check(JSON.stringify(names) === JSON.stringify(["kb_find", "kb_history", "kb_outline", "kb_read", "kb_related", "kb_router", "kb_search", "kb_status"]), names.join(","));
    return names.join(",");
  });
  await sub("7.write_grant_tools", async () => {
    const sid = await session(ctx.write.access_token);
    const l = await mcp(ctx.write.access_token, "tools/list", {}, { session: sid });
    const tools = l.body?.result?.tools ?? [];
    const names = tools.map((t) => t.name).sort();
    check(names.length === 14 && names.includes("kb_propose"), names.join(","));
    const w = tools.find((t) => t.name === "kb_write");
    check(w?.inputSchema?.additionalProperties === false && w.inputSchema.required?.includes("reason"), JSON.stringify(w?.inputSchema));
    return `${names.join(",")}, schemas from the core`;
  });
  await sub("7.tool_call", async () => {
    const sid = await session(ctx.write.access_token);
    const r = await call(ctx.write.access_token, sid, "kb_router", {});
    check(r.status === 200 && !r.isError && r.value?.commit === sim.repo.head, `${r.status} ${r.text.slice(0, 200)}`);
    check(JSON.stringify(r.value?.rules ?? "").includes("Never invent a fact"), "no rules in the answer");
    return `kb_router at ${r.value.commit.slice(0, 8)} with the rules`;
  });
  await sub("7.status_marker_and_credential", async () => {
    const sid = await session(ctx.read.access_token);
    const r = await call(ctx.read.access_token, sid, "kb_status", {});
    const v = r.value ?? {};
    check(r.status === 200 && !r.isError, r.text.slice(0, 200));
    check(typeof v.build === "string" && v.build.length > 0, `build ${JSON.stringify(v.build)}`);
    check(v.credential_set === true && v.credential_bytes === "local-test-notes-token".length, JSON.stringify(v));
    check(!r.text.includes("local-test-notes-token"), "the credential value is in the answer");
    check(v.head === sim.repo.head, `head ${v.head}`);
    return `build "${v.build}", credential ${v.credential_bytes} bytes, value not shown`;
  });
  await sub("7.write_lands_as_commit", async () => {
    const sid = await session(ctx.write.access_token);
    const before = sim.repo.head;
    const r = await call(ctx.write.access_token, sid, "kb_write", { path: "users/sample-user/written.md", content: "# Written\n\nBy the client test.\n", reason: "client test write" });
    check(r.status === 200 && !r.isError, r.text.slice(0, 300));
    const h = headCommit();
    check(h.sha !== before && h.parents[0] === before && r.value?.commit === h.sha, "the branch did not move to the new commit");
    check(sim.repo.fileAtHead("users/sample-user/written.md")?.includes("By the client test."), "file not in the commit");
    const random = sid.split(".")[1];
    for (const line of ["Reason: client test write", `Client: ${CLIENT_NAME}`, `Session: ${random}`]) check(h.message.includes(line), `commit message lacks ${line}: ${h.message}`);
    check(h.author?.name === "Example Author", `author ${JSON.stringify(h.author)}`);
    return `commit ${h.sha.slice(0, 8)} records reason, client and session`;
  });
  await sub("7.read_grant_write_refused", async () => {
    const sid = await session(ctx.read.access_token);
    const before = sim.repo.head;
    const r = await call(ctx.read.access_token, sid, "kb_write", { path: "users/sample-user/nope.md", content: "# No\n", reason: "must fail" });
    check(r.isError, `the read grant wrote: ${r.text.slice(0, 200)}`);
    check(sim.repo.head === before, "the branch moved");
    return "a read grant's kb_write is refused, nothing committed";
  });
  await sub("7.bad_client_name_unknown", async () => {
    const sid = await session(ctx.write.access_token, "bad\nname‮");
    const r = await call(ctx.write.access_token, sid, "kb_append", { path: "users/sample-user/notes.md", heading: "## Log", text: "- from a bad client name", reason: "client name test" });
    check(!r.isError, r.text.slice(0, 200));
    check(headCommit().message.includes("Client: unknown"), headCommit().message);
    return "a clientInfo name that breaks the commit rules is recorded as unknown";
  });
});

item(8, "Tokens are bound to this resource (RFC 8707)", async (sub) => {
  await sub("8.other_resource_refused_at_authorize", async () => {
    for (const resource of [`${BASE}/other`, "https://evil.example/mcp"]) {
      const c = await startConsent({ resource });
      check(c.status === 400 && !c.pending, `${resource}: ${c.status}`);
    }
    return "another resource refused at /authorize";
  });
  await sub("8.foreign_resource_token_refused", async () => {
    const a = await authorize();
    const t = await exchange(a.code, a.verifier, "https://evil.example/mcp");
    check(t.status === 400 && t.body?.error === "invalid_target", `${t.status} ${JSON.stringify(t.body)}`);
    return "invalid_target at /token";
  });
});

item(9, "Refresh rotation and reuse revocation", async (sub) => {
  const t = await grant("write");
  let a2;
  let r2;
  await sub("9.rotation", async () => {
    const n = await refresh(t.refresh_token);
    check(n.status === 200 && n.body.refresh_token !== t.refresh_token, `${n.status}`);
    a2 = n.body.access_token;
    r2 = n.body.refresh_token;
    const l = await mcp(a2, "tools/list");
    check(l.status === 200, `new token answered ${l.status}`);
    return "R1 gives A2 and R2, A2 works";
  });
  await sub("9.reuse_refused", async () => {
    const reuse = await refresh(t.refresh_token);
    check(reuse.status === 400 && reuse.body?.error === "invalid_grant", `${reuse.status}`);
    return "reusing R1: invalid_grant";
  });
  await sub("9.reuse_revokes_family", async () => {
    const after = await mcp(a2, "tools/list");
    check(after.status === 401, `A2 answered ${after.status}`);
    const r = await refresh(r2);
    check(r.status === 400, `R2 answered ${r.status}`);
    return "after the reuse, A2 401 and R2 refused";
  });
  let first;
  await sub("9.code_replay_refused", async () => {
    const a = await authorize();
    const x = await exchange(a.code, a.verifier);
    first = x.body;
    const again = await exchange(a.code, a.verifier);
    check(again.status === 400 && again.body?.error === "invalid_grant", `${again.status}`);
    return "a used code: invalid_grant";
  });
  await sub("9.code_replay_revokes_tokens", async () => {
    const after = await mcp(first.access_token, "tools/list");
    check(after.status === 401, `answered ${after.status}`);
    return "after the replay, the first token 401";
  });
  await sub("9.refresh_scope_not_widened", async () => {
    const r = await grant("read");
    const n = await refresh(r.refresh_token, { scope: "write" });
    if (n.status !== 200) {
      check(n.status === 400, `answered ${n.status}`);
      return "scope=write on a read grant's refresh: refused";
    }
    check(n.body.scope === "read", `scope ${n.body.scope}`);
    const sid = await session(n.body.access_token);
    const l = await mcp(n.body.access_token, "tools/list", {}, { session: sid });
    const names = (l.body?.result?.tools ?? []).map((t) => t.name).sort();
    check(JSON.stringify(names) === JSON.stringify(["kb_find", "kb_history", "kb_outline", "kb_read", "kb_related", "kb_router", "kb_search", "kb_status"]), names.join(","));
    return "scope=write on a read grant's refresh: still read, read tools only";
  });
  await sub("9.refresh_foreign_resource_refused", async () => {
    const r = await grant("write");
    const n = await refresh(r.refresh_token, { resource: "https://evil.example/mcp" });
    check(n.status === 400 && n.body?.error === "invalid_target", `${n.status} ${JSON.stringify(n.body)}`);
    return "a refresh for another resource: invalid_target";
  });
});

item(10, "401 with WWW-Authenticate pointing at the resource metadata", async (sub) => {
  let r;
  await sub("10.no_token_401", async () => {
    r = await mcp(null, "tools/list");
    check(r.status === 401, `answered ${r.status}`);
    return "401";
  });
  let m;
  await sub("10.www_authenticate", async () => {
    const h = r?.headers.get("www-authenticate") ?? "";
    m = /resource_metadata="([^"]+)"/.exec(h);
    check(h.startsWith("Bearer") && m && m[1] === `${BASE}/.well-known/oauth-protected-resource/mcp`, JSON.stringify(h));
    return h;
  });
  await sub("10.header_url_serves_metadata", async () => {
    const d = await fetch(m[1]);
    check(d.status === 200 && (await d.json()).resource === MCP, "no metadata there");
    return "served";
  });
  await sub("10.bad_token_401", async () => {
    const b = await mcp("kbat_" + "x".repeat(40), "tools/list");
    check(b.status === 401 && (b.headers.get("www-authenticate") ?? "").includes("invalid_token"), `${b.status}`);
    return "an unknown token: 401 invalid_token";
  });
});

item(11, "Request body cap", async (sub) => {
  await sub("11.body_cap_413", async () => {
    const t = ctx.write ?? (await grant("write"));
    const big = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "kb_status", arguments: { pad: "x".repeat(1_400_000) } } });
    const r = await mcp(t.access_token, null, null, { raw: big });
    check(r.status === 413, `a ${big.length} byte body answered ${r.status}`);
    return `${big.length} bytes: 413`;
  });
});

item(12, "Outbound requests per tool, cold, within two thirds of the free plan limit", async (sub) => {
  await sub("12.per_tool_counts", async () => {
    const t = await grant("write");
    const sid = await session(t.access_token);
    const read = await call(t.access_token, sid, "kb_read", { path: "users/sample-user/to-edit.md" });
    const sha = read.value?.sha;
    const notes = await call(t.access_token, sid, "kb_read", { path: "users/sample-user/notes.md" });
    const notesSha = notes.value?.sha;
    const calls = [
      ["kb_status", {}],
      ["kb_router", {}],
      ["kb_read", { path: "projects/alpha/overview.md" }],
      ["kb_find", { text: "invented", area: "projects" }],
      ["kb_outline", { path: "projects/alpha/overview.md" }],
      ["kb_history", { path: "users/sample-user", since: "2020-01-01" }],
      ["kb_replace_section", { path: "users/sample-user/notes.md", heading: "## Log", text: "- replaced entry", expect_sha: notesSha, reason: "count requests" }],
      ["kb_append", { path: "users/sample-user/notes.md", heading: "## Log", text: "- counted", reason: "count requests" }],
      ["kb_edit", { path: "users/sample-user/to-edit.md", expect_sha: sha, passage: "The old line.", replacement: "The new line.", reason: "count requests" }],
      ["kb_write", { path: "users/sample-user/counted.md", content: "# Counted\n", reason: "count requests" }],
      ["kb_move", { from: "users/sample-user/to-move.md", to: "users/sample-user/moved.md", reason: "count requests" }],
      ["kb_propose", { fact: "The sample tool is named Quill.", source: "count requests conversation", stated: "2026-01-01", target: "projects/alpha/decisions.md", reason: "count requests" }],
    ];
    const counts = {};
    for (const [name, args] of calls) {
      const r = await call(t.access_token, sid, name, args);
      check(r.status === 200 && !r.isError, `${name} failed: ${r.text.slice(0, 200)}`);
      check(Number.isFinite(r.subrequests), `${name}: no X-Kb-Subrequests header`);
      counts[name] = r.subrequests;
    }
    ctx.counts = counts;
    const over = Object.entries(counts).filter(([, n]) => n > BUDGET);
    check(over.length === 0, `over the budget of ${BUDGET}: ${JSON.stringify(over)}`);
    return `budget ${BUDGET}: ${JSON.stringify(counts)}`;
  });
});

item(13, "Revocation: RFC 7009 and the revoke command", async (sub) => {
  await sub("13.rfc7009_revoke", async () => {
    const t = await grant("read");
    const r = await form(`${BASE}/oauth/revoke`, { token: t.access_token, client_id: CLIENT_ID });
    check(r.status === 200, `revoke answered ${r.status}`);
    const after = await mcp(t.access_token, "tools/list");
    check(after.status === 401, `the revoked token answered ${after.status}`);
    return "a client revokes its own token";
  });
  const admin = (route, key, body) => fetch(`${BASE}/admin/${route}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...(key ? { Authorization: `Bearer ${key}` } : {}) },
    body: JSON.stringify(body),
  });
  await sub("13.revoke_needs_key", async () => {
    for (const key of [null, "a-wrong-key"]) {
      const r = await admin("revoke", key, { account: "github:1000001" });
      check(r.status === 401, `key ${key}: ${r.status}`);
    }
    const t = await grant("read");
    const still = await mcp(t.access_token, "tools/list");
    check(still.status === 200, `a token died without the key (${still.status})`);
    ctx.lastRead = t;
    return "no key or a wrong key: 401, nothing revoked";
  });
  await sub("13.revoke_works", async () => {
    check(REVOKE_KEY, "KB_REVOKE_KEY not set");
    const list = await admin("connections", REVOKE_KEY, { account: "github:1000001" });
    const lj = await list.json();
    check(list.status === 200 && lj.connections?.length > 0, `connections ${list.status} ${JSON.stringify(lj).slice(0, 120)}`);
    const r = await admin("revoke", REVOKE_KEY, { account: "github:1000001" });
    const j = await r.json();
    check(r.status === 200 && j.revoked_tokens > 0, `revoke ${r.status} ${JSON.stringify(j)}`);
    const after = await mcp(ctx.lastRead.access_token, "tools/list");
    check(after.status === 401, `a token survived the revoke command (${after.status})`);
    return `listed ${lj.connections.length}, revoked ${j.revoked_tokens} tokens; the grant no longer works`;
  });
});

item(14, "Logs: one line per request, no query string, no token or code", async (sub) => {
  await sub("14.no_query_in_logs", async () => {
    check(WORKER_LOG && fs.existsSync(WORKER_LOG), "no Worker log to read");
    const lines = fs.readFileSync(WORKER_LOG, "utf8").split(/\r?\n/);
    const ours = lines.filter((l) => / subrequests=\d+$/.test(l));
    check(ours.length > 20, `only ${ours.length} log lines of the Worker`);
    check(ours.some((l) => l.startsWith("GET /callback 302")), "no callback line");
    const withQuery = ours.filter((l) => l.split(" ")[1]?.includes("?"));
    check(withQuery.length === 0, `query strings: ${withQuery[0]}`);
    // wrangler dev's own request lines ([wrangler:info]) show the query string;
    // they are the local tool's, not the Worker's, and are left out here.
    const workerText = lines.filter((l) => !l.startsWith("[wrangler:info]")).join("\n");
    const leaked = [...seen].filter((s) => s && workerText.includes(s));
    check(leaked.length === 0, `${leaked.length} code or token value(s) in the log`);
    check(!workerText.includes("local-test-notes-token") && !workerText.includes("local-test-client-secret"), "a secret in the log");
    return `${ours.length} lines, none with a query, code, token or secret`;
  });
});

item(15, "The login store sweep runs on its schedule", async (sub) => {
  await sub("15.sweep_runs", async () => {
    check(WORKER_LOG && fs.existsSync(WORKER_LOG), "no Worker log to read");
    const done = () => fs.readFileSync(WORKER_LOG, "utf8").split(/\r?\n/).filter((l) => l.startsWith("CRON /sweep ")).length;
    const before = done();
    const r = await fetch(`${BASE}/__scheduled?cron=${encodeURIComponent("17 * * * *")}`);
    check(r.status === 200, `the scheduled event answered ${r.status}`);
    let lines = done();
    for (let i = 0; i < 50 && lines === before; i++) { await new Promise((ok) => setTimeout(ok, 100)); lines = done(); }
    const last = fs.readFileSync(WORKER_LOG, "utf8").split(/\r?\n/).filter((l) => l.startsWith("CRON /sweep ")).pop() ?? "";
    check(lines > before && last.startsWith("CRON /sweep 200 "), `no sweep line in the Worker log (${last})`);
    check(/ subrequests=1$/.test(last), `the sweep sent no op to the login store (${last})`);
    return last;
  });
});

item(16, "Encrypted folders: Web Crypto, the format, the backup refusal", async (sub) => {
  const PRIVATE = "users/sample-user/personal/diary.md";
  const TEXT = "# Diary\n\nAn invented private line 5d1c.\n";
  let t;
  let sid;
  await sub("16.status_reports_encryption", async () => {
    check(MASTER, "KB_MASTER_KEY_TEST not set");
    t = await grant("write");
    sid = await session(t.access_token);
    const r = await call(t.access_token, sid, "kb_status", {});
    const e = r.value?.encryption;
    check(e?.master_key_set === true && e?.backup_confirmed === true, JSON.stringify(e));
    check(!r.text.includes(MASTER.slice(6)), "the master key is in the answer");
    return JSON.stringify(e);
  });
  await sub("16.worker_writes_ciphertext", async () => {
    const before = sim.repo.head;
    const r = await call(t.access_token, sid, "kb_write", { path: PRIVATE, content: TEXT, reason: "encrypted write" });
    check(!r.isError, r.text.slice(0, 300));
    check(headCommit().parents[0] === before, "not one commit on the old head");
    const stored = sim.repo.fileAtHead(PRIVATE) ?? "";
    check(/^kb-sealed 1 [0-9a-f]{32}\n/.test(stored), `stored: ${JSON.stringify(stored.slice(0, 40))}`);
    check(!stored.includes("5d1c") && !stored.includes("Diary"), "plain text in the repository");
    check(/wrapped = "/.test(sim.repo.fileAtHead("users/sample-user/personal/.sensitive") ?? ""), "no key in the marker");
    const back = await call(t.access_token, sid, "kb_read", { path: PRIVATE });
    check(back.value?.content === TEXT, `kb_read: ${back.text.slice(0, 200)}`);
    return `${stored.length} bytes of ciphertext in the repository, the text through kb_read`;
  });
  await sub("16.reason_withheld", async () => {
    const msg = headCommit().message ?? "";
    check(msg.startsWith(`kb write ${PRIVATE}\n`), `first line: ${msg.split("\n")[0]}`);
    check(msg.includes("\nReason: withheld (encrypted folder)\n"), "the reason is not withheld");
    check(!msg.includes("encrypted write"), "the reason the client gave is in the commit message");
    check(/\nClient: \S/.test(msg) && /\nSession: \S/.test(msg), "client or session missing");
    const p = await call(t.access_token, sid, "kb_write", { path: "users/sample-user/plain-reason.md", content: "# Plain\n", reason: "plain reason 2c9d" });
    check(!p.isError, p.text.slice(0, 200));
    check((headCommit().message ?? "").includes("\nReason: plain reason 2c9d\n"), "a plain write lost its reason");
    return "an encrypted write records client and session, not the reason; a plain write keeps it";
  });
  await sub("16.two_writes_differ", async () => {
    const first = sim.repo.fileAtHead(PRIVATE) ?? "";
    const r0 = await call(t.access_token, sid, "kb_read", { path: PRIVATE });
    const r = await call(t.access_token, sid, "kb_write", { path: PRIVATE, content: TEXT, expect_sha: r0.value?.sha, reason: "same text again" });
    check(!r.isError, r.text.slice(0, 200));
    const second = sim.repo.fileAtHead(PRIVATE) ?? "";
    check(second !== first, "the same text gave the same file twice");
    const nonce = (f) => Buffer.from(f.split("\n").slice(1).join(""), "base64").subarray(0, 12).toString("hex");
    check(nonce(first) !== nonce(second), "the same nonce twice");
    check(nodeOpen(PRIVATE, second) === TEXT, "the second file does not open to the text");
    return "two writes of the same text: different nonces and ciphertexts";
  });
  await sub("16.unlisted_empty_marker_is_plain", async () => {
    const p = "users/sample-user/journal/day.md";
    const r = await call(t.access_token, sid, "kb_write", { path: p, content: "# Day\n\nA plain line.\n", reason: "plain folder" });
    check(!r.isError, r.text.slice(0, 200));
    check(sim.repo.fileAtHead(p) === "# Day\n\nA plain line.\n", "not stored as plain text");
    check(sim.repo.fileAtHead("users/sample-user/journal/.sensitive") === "", "the marker changed");
    return "an empty marker in a folder not listed only marks personal data: the write is plain";
  });
  await sub("16.unlisted_keyed_refused", async () => {
    const rd = await call(t.access_token, sid, "kb_read", { path: "users/sample-user/old-vault/from-node.md" });
    check(!rd.isError && rd.value?.content === NODE_TEXT, `read: ${rd.text.slice(0, 200)}`);
    const before = sim.repo.head;
    const w = await call(t.access_token, sid, "kb_write", { path: "users/sample-user/old-vault/new.md", content: "# New\n", reason: "must fail" });
    check(w.isError && w.text.includes("KB_ENCRYPTED_FOLDERS"), w.text.slice(0, 200));
    check(sim.repo.head === before, "the branch moved");
    return "a keyed folder that is not listed: reads decrypt, writes are refused";
  });
  await sub("16.listed_marker_missing_refused", async () => {
    const before = sim.repo.head;
    const w = await call(t.access_token, sid, "kb_write", { path: "users/sample-user/locked/a.md", content: "# Locked\n", reason: "must fail" });
    check(w.isError && w.text.includes("marker is missing"), w.text.slice(0, 200));
    check(sim.repo.head === before && !sim.repo.fileAtHead("users/sample-user/locked/a.md"), "something was committed");
    return "a listed folder without its marker refuses writes";
  });
  await sub("16.node_opens_worker_file", async () => {
    const plain = nodeOpen(PRIVATE, sim.repo.fileAtHead(PRIVATE) ?? "");
    check(plain === TEXT, "Node decrypted something else");
    return "Node's AES-GCM opens the Worker's file, with its path as associated data";
  });
  await sub("16.worker_opens_node_file", async () => {
    const r = await call(t.access_token, sid, "kb_read", { path: "users/sample-user/vault/from-node.md" });
    check(!r.isError && r.value?.content === NODE_TEXT, r.text.slice(0, 200));
    return "the Worker opens a file Node encrypted";
  });
  await sub("16.move_out_refused", async () => {
    const before = sim.repo.head;
    const r = await call(t.access_token, sid, "kb_move", { from: PRIVATE, to: "users/sample-user/diary-out.md", reason: "must fail" });
    check(r.isError && r.text.includes("cannot be moved"), r.text.slice(0, 200));
    check(sim.repo.head === before, "the branch moved");
    return "a move out of the encrypted folder is refused, nothing committed";
  });
  await sub("16.refused_before_backup", async () => {
    const n = await grant("write", NOBACKUP);
    const s2 = await session(n.access_token, CLIENT_NAME, NOBACKUP);
    const st = await call(n.access_token, s2, "kb_status", {}, NOBACKUP);
    check(st.value?.encryption?.backup_confirmed === false, JSON.stringify(st.value?.encryption));
    const before = sim.repo.head;
    const w = await call(n.access_token, s2, "kb_write", { path: "users/sample-user/personal/other.md", content: "# Other\n", reason: "must fail" }, NOBACKUP);
    check(w.isError && w.text.includes("KB_MASTER_KEY_BACKUP_SHA256"), w.text.slice(0, 200));
    check(sim.repo.head === before, "the branch moved");
    const rd = await call(n.access_token, s2, "kb_read", { path: PRIVATE }, NOBACKUP);
    check(!rd.isError && rd.value?.content === TEXT, `read refused: ${rd.text.slice(0, 200)}`);
    const p = await call(n.access_token, s2, "kb_write", { path: "users/sample-user/plain-ok.md", content: "# Plain\n", reason: "plain write" }, NOBACKUP);
    check(!p.isError, p.text.slice(0, 200));
    return "without the backup digest: encrypted write refused naming the setting; reads and plain writes work";
  });
  await sub("16.self_test_gate_503", async () => {
    const g = await grant("write", SELFTEST);
    const r = await mcp(g.access_token, "initialize", { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name: CLIENT_NAME, version: "0.0.0" } }, { base: SELFTEST });
    check(r.status === 503 && r.text.includes("Encryption is not available"), `answered ${r.status} ${r.text.slice(0, 120)}`);
    return "a failed cipher self test closes the MCP endpoint with 503";
  });
  await sub("16.no_key_or_text_in_logs", async () => {
    check(WORKER_LOG && fs.existsSync(WORKER_LOG), "no Worker log to read");
    const text = fs.readFileSync(WORKER_LOG, "utf8");
    check(!text.includes(MASTER.slice(6)) && !text.includes("5d1c"), "the master key or the note text is in the log");
    return "neither the master key nor the note text is in the Worker log";
  });
});

item(17, "kb_find on both plans, within the subrequest budget", async (sub) => {
  const hitsOf = (r) => (r.value?.hits ?? []).map((h) => h.path);
  await sub("17.find_free_plan", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const before = sim.downloads.length;
    const r = await call(t.access_token, sid, "kb_find", { text: "invented", area: "projects" });
    check(!r.isError && r.value?.plan === "free", r.text.slice(0, 200));
    check(hitsOf(r).includes("projects/alpha/overview.md"), JSON.stringify(hitsOf(r)));
    check(r.value?.complete === true, "not complete");
    check(sim.downloads.length === before, "the free plan downloaded an archive");
    check(r.subrequests <= BUDGET, `${r.subrequests} over ${BUDGET}`);
    const mine = await call(t.access_token, sid, "kb_find", { text: "entry", area: "users/sample-user" });
    check(!mine.isError, mine.text.slice(0, 200));
    check(!hitsOf(mine).some((p) => p.includes("/personal/") || p.includes("/vault/") || p.includes("/locked/")), JSON.stringify(hitsOf(mine)));
    ctx.findCounts = { free: r.subrequests, free_own_area: mine.subrequests };
    return `free plan: ${r.subrequests} and ${mine.subrequests} outbound requests`;
  });
  await sub("17.find_paid_plan", async () => {
    const t = await grant("read", NOBACKUP);
    const sid = await session(t.access_token, CLIENT_NAME, NOBACKUP);
    const before = sim.downloads.length;
    const r = await call(t.access_token, sid, "kb_find", { text: "invented", area: "projects" }, NOBACKUP);
    check(!r.isError && r.value?.plan === "paid", r.text.slice(0, 200));
    check(hitsOf(r).includes("projects/alpha/overview.md"), JSON.stringify(hitsOf(r)));
    check(sim.downloads.length === before + 1, `downloads ${sim.downloads.length - before}`);
    check(sim.downloads.at(-1)?.authorization === null, "the archive download carried a credential");
    check(r.subrequests <= BUDGET, `${r.subrequests} over ${BUDGET}`);
    const mine = await call(t.access_token, sid, "kb_find", { text: "entry", area: "users/sample-user" }, NOBACKUP);
    check(!mine.isError, mine.text.slice(0, 200));
    check(!hitsOf(mine).some((p) => p.includes("/personal/") || p.includes("/vault/") || p.includes("/locked/")), JSON.stringify(hitsOf(mine)));
    ctx.findCounts = { ...(ctx.findCounts ?? {}), paid: r.subrequests, paid_own_area: mine.subrequests };
    return `paid plan: ${r.subrequests} and ${mine.subrequests} outbound requests, one archive download without a credential`;
  });
  await sub("17.find_private_area_like_missing", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const a = await call(t.access_token, sid, "kb_find", { text: "x", area: "users/other-user/personal" });
    const b = await call(t.access_token, sid, "kb_find", { text: "x", area: "users/nobody-here/notes" });
    const bare = (r) => r.text.replace(/"id":\d+/, "");
    check(a.isError && b.isError && bare(a) === bare(b), `${a.text.slice(0, 120)} / ${b.text.slice(0, 120)}`);
    return "another person's personal area answers like a missing area";
  });
  await sub("17.search_not_configured", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const r = await call(t.access_token, sid, "kb_search", { query: "invented" });
    check(r.isError && r.text.includes("not configured") && r.text.includes("kb_find"), r.text.slice(0, 200));
    check(r.subrequests <= BUDGET, `${r.subrequests} over ${BUDGET}`);
    return `kb_search without the search bindings: not configured, ${r.subrequests} outbound requests`;
  });
});

item(18, "kb_history: one commit listing, reason and client, no note text, within the budget", async (sub) => {
  const listed = (r) => r.value?.commits ?? [];
  await sub("18.history_lists_commits_with_reason_and_client", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const before = sim.commitLists.length;
    const r = await call(t.access_token, sid, "kb_history", { path: "users/sample-user", since: "2020-01-01" });
    check(!r.isError, r.text.slice(0, 300));
    check(sim.commitLists.length === before + 1, `${sim.commitLists.length - before} listing requests`);
    const recorded = listed(r).filter((c) => c.reason !== null && c.client !== null);
    check(recorded.length > 0, JSON.stringify(listed(r)).slice(0, 300));
    check(recorded.every((c) => c.client === CLIENT_NAME || c.client === "unknown"), JSON.stringify(recorded.map((c) => c.client)));
    check(recorded.some((c) => c.reason === "client test write"), JSON.stringify(recorded.map((c) => c.reason)));
    check(listed(r).every((c) => /^[0-9a-f]{40}$/.test(c.sha) && /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(c.date)), "a commit without an id or a date");
    check(r.value?.commit === sim.repo.head && r.value?.rules_commit === sim.repo.head, "the commit it was read at");
    check(JSON.stringify(r.value?.absolute_rules ?? "").includes("Never invent a fact"), "no rules in the answer");
    check(r.value?.rules === undefined, "the whole rules rode on kb_history");
    check(r.subrequests <= BUDGET, `${r.subrequests} over ${BUDGET}`);
    ctx.historyCounts = { read_grant: r.subrequests };
    return `${listed(r).length} commits, ${recorded.length} with a reason and a client, ${r.subrequests} outbound requests`;
  });
  await sub("18.history_holds_no_note_text", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const r = await call(t.access_token, sid, "kb_history", { path: "users/sample-user", since: "2020-01-01" });
    check(!r.isError, r.text.slice(0, 200));
    for (const part of ["By the client test.", "- counted", "The new line.", "- replaced entry", "5d1c"]) check(!r.text.includes(part), `the answer holds ${part}`);
    return "no text of any note the test wrote";
  });
  await sub("18.history_filters_by_date", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const none = await call(t.access_token, sid, "kb_history", { path: "users/sample-user", since: "2099-01-01" });
    check(!none.isError && listed(none).length === 0, none.text.slice(0, 200));
    const old = await call(t.access_token, sid, "kb_history", { path: "users/sample-user", since: "2000-01-01", until: "2000-01-02" });
    check(!old.isError && listed(old).length === 0, old.text.slice(0, 200));
    const bad = await call(t.access_token, sid, "kb_history", { path: "users/sample-user", since: "last week" });
    check(bad.isError && bad.text.includes("YYYY-MM-DD"), bad.text.slice(0, 200));
    return "a future since and a past until list nothing, a bad date is refused";
  });
  await sub("18.history_private_area_like_missing", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const before = sim.commitLists.length;
    const a = await call(t.access_token, sid, "kb_history", { path: "users/other-user/personal", since: "2020-01-01" });
    check(sim.commitLists.length === before, "the storage was asked for another person's personal folder");
    const b = await call(t.access_token, sid, "kb_history", { path: "users/nobody-here/notes", since: "2020-01-01" });
    const bare = (r) => r.text.replace(/"id":\d+/, "").replace(/users\/[a-z/-]+/, "P");
    check(!a.isError && !b.isError && listed(a).length === 0 && listed(b).length === 0 && bare(a) === bare(b), `${a.text.slice(0, 120)} / ${b.text.slice(0, 120)}`);
    return "another person's personal folder answers like a path with no history, no listing request";
  });
  await sub("18.history_dot_path_refused", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const before = sim.commitLists.length;
    for (const p of ["../x", ".git", "users/.x"]) {
      const r = await call(t.access_token, sid, "kb_history", { path: p, since: "2020-01-01" });
      check(r.isError, `${p} was not refused`);
    }
    check(sim.commitLists.length === before, "a refused path reached the storage");
    return "dot paths and a path outside the base are refused before the storage";
  });
});

item(19, "kb_related without the search bindings: by words, said so, within the budget", async (sub) => {
  const source = { path: "projects/alpha/overview.md", section: "# Alpha" };
  const near = (r) => (r.value?.candidates ?? []).map((c) => c.path);
  await sub("19.related_by_words_on_the_paid_plan", async () => {
    const t = await grant("read", NOBACKUP);
    const sid = await session(t.access_token, CLIENT_NAME, NOBACKUP);
    const r = await call(t.access_token, sid, "kb_related", source, NOBACKUP);
    check(!r.isError, r.text.slice(0, 300));
    check(r.value?.method === "words" && r.value?.fallback?.includes("not configured"), r.text.slice(0, 300));
    check(near(r).includes("projects/README.md"), JSON.stringify(near(r)));
    check(near(r).length <= 5 && !near(r).includes(source.path), JSON.stringify(near(r)));
    check(!near(r).some((p) => /\/(personal|vault|old-vault|locked|proposals)\/|^logs\//.test(p)), JSON.stringify(near(r)));
    check(r.value?.note?.startsWith("candidates only"), "no note on what a candidate is");
    check(r.value?.rules === undefined && r.value?.absolute_rules !== undefined, "not the short rules");
    check(r.subrequests <= 50, `${r.subrequests} over 50`);
    ctx.relatedCounts = { paid_words: r.subrequests };
    return `${near(r).length} candidates by words, ${r.subrequests} outbound requests`;
  });
  await sub("19.related_refusals", async () => {
    const t = await grant("read");
    const sid = await session(t.access_token);
    const r = await call(t.access_token, sid, "kb_related", source);
    check(r.isError ? r.text.includes("not configured") && r.text.includes("too many notes to compare by words") && !r.text.includes("smaller area") : r.value?.method === "words", r.text.slice(0, 300));
    check(r.subrequests <= 50, `${r.subrequests} over 50`);
    const sealed = await call(t.access_token, sid, "kb_related", { path: "users/sample-user/vault/from-node.md", section: "# X" });
    check(sealed.isError && sealed.text.includes("marked sensitive"), sealed.text.slice(0, 200));
    const bare = (x) => x.text.replace(/"id":\d+/, "");
    const a = await call(t.access_token, sid, "kb_related", { path: "users/other-user/personal/p.md", section: "# X" });
    const b = await call(t.access_token, sid, "kb_related", { path: "projects/nothing.md", section: "# X" });
    check(a.isError && bare(a) === bare(b), `${a.text.slice(0, 120)} / ${b.text.slice(0, 120)}`);
    ctx.relatedCounts = { ...(ctx.relatedCounts ?? {}), free: r.subrequests, sensitive: sealed.subrequests };
    return `free plan ${r.isError ? "refused, too large" : "answered"}: ${r.subrequests} outbound requests`;
  });
});

item(20, "Search input: Workers AI receives a plain object with a text array, not a Map", async (sub) => {
  await sub("20.embed_input_is_a_plain_object", async () => {
    const r = await fetch(`${BASE}/__local/embed-check`, { method: "POST" });
    const body = await r.text();
    check(r.status === 200, `status ${r.status}: ${body.slice(0, 300)}`);
    const j = JSON.parse(body);
    check(j.seen && j.seen.map === false, `the input reached Workers AI as a Map: ${JSON.stringify(j)}`);
    check(j.seen.plain === true && j.seen.own === true && j.seen.array === true && j.seen.count === 2, JSON.stringify(j));
    check(j.outcome === "ok:2", JSON.stringify(j));
    return "the embedder hands Workers AI a plain Object with an own text array of two texts";
  });
  await sub("20.batch_refused_as_too_large_is_halved", async () => {
    // The stand in refuses a call of more than five texts with a JS Error
    // named AiError, and answers in the bge-m3 shape, some rows as
    // Float32Array, each row derived from its own text. Ten texts: one refused call, then two halves.
    const r = await fetch(`${BASE}/__local/embed-check?mode=batch`, { method: "POST" });
    const body = await r.text();
    check(r.status === 200, `status ${r.status}: ${body.slice(0, 300)}`);
    const j = JSON.parse(body);
    check(j.outcome === "ok:10", JSON.stringify(j));
    check(j.calls === 3, JSON.stringify(j));
    check(j.class === "AiError-3006", `the refusal lost its JS name or code: ${JSON.stringify(j)}`);
    check(
      Array.isArray(j.rows) && j.rows.length === 10 && j.rows.every((r, n) => r[0] === n + 1 && r[1] === 0.25),
      `the rows are not those of their texts, in order: ${JSON.stringify(j.rows)}`,
    );
    check(j.rows_ok === true, `typed array rows did not arrive as numbers: ${JSON.stringify(j)}`);
    return "a refused batch keeps its AiError name and code, is halved once, and every text gets a vector";
  });
});

// ---------------------------------------------------------------- run

const stop = await startSims(SEED);
const results = [];
for (const it of items) {
  const checks = [];
  const sub = async (name, fn) => {
    let pass = false;
    let detail = "";
    try { detail = (await fn()) ?? ""; pass = true; } catch (e) { detail = e?.message ?? String(e); }
    checks.push({ name, pass, detail });
    console.log(`  ${pass ? "pass" : "FAIL"} ${name} :: ${detail}`);
  };
  try { await it.fn(sub); } catch (e) {
    checks.push({ name: `${it.n}.unexpected_error`, pass: false, detail: e?.message ?? String(e) });
    console.log(`  FAIL ${it.n}.unexpected_error :: ${e?.message ?? e}`);
  }
  const failed = checks.filter((c) => !c.pass).map((c) => c.name);
  const pass = checks.length > 0 && failed.length === 0;
  results.push({ item: it.n, name: it.name, pass, failed, checks });
  console.log(`${pass ? "PASS" : "FAIL"} item ${it.n}: ${it.name} :: ${checks.length - failed.length}/${checks.length}${failed.length ? `, failed: ${failed.join(", ")}` : ""}`);
}
stop();
const passed = results.filter((r) => r.pass).length;
const subTotal = results.reduce((n, r) => n + r.checks.length, 0);
const subPassed = results.reduce((n, r) => n + r.checks.filter((c) => c.pass).length, 0);
console.log(`TOTAL ${passed}/${results.length} items, sub checks ${subPassed}/${subTotal}`);
if (ctx.counts) console.log(`COUNTS ${JSON.stringify(ctx.counts)}`);
if (ctx.findCounts) console.log(`COUNTS kb_find ${JSON.stringify(ctx.findCounts)}`);
if (ctx.relatedCounts) console.log(`COUNTS kb_related ${JSON.stringify(ctx.relatedCounts)}`);
if (ctx.historyCounts) console.log(`COUNTS kb_history ${JSON.stringify(ctx.historyCounts)}`);
fs.mkdirSync(path.dirname(RESULTS), { recursive: true });
fs.writeFileSync(RESULTS, JSON.stringify({ at: new Date().toISOString(), passed, total: results.length, subPassed, subTotal, counts: ctx.counts ?? null, results }, null, 2));
process.exit(passed === results.length ? 0 : 1);
