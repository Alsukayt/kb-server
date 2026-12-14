//! The login store: one Durable Object with SQLite storage, and the caller
//! that sends it ops.
//!
//! The object keeps one table of keys and values and answers each request
//! with `login_store::apply_json`, which is synchronous. A Durable Object
//! handles one request at a time, and its SQLite calls are synchronous, so
//! each op is atomic.

use crate::count_subrequest;
use async_trait::async_trait;
use kb_platform_cloudflare::login_store::{
    Op, OpCaller, OpsStorage, Reply, Tables, apply_json, reply_from_json,
};
use serde::Deserialize;
use worker::send::{SendFuture, SendWrapper};
use worker::{
    DurableObject, Env, Method, Request, RequestInit, Response, Result, SqlStorage,
    SqlStorageValue, State, Stub, durable_object,
};

/// The binding name of the login store in wrangler.toml.
pub const BINDING: &str = "LOGIN_STORE";

/// The one object every request talks to.
const OBJECT_NAME: &str = "login";

/// The login store Durable Object.
#[durable_object]
pub struct LoginStore {
    state: State,
    env: Env,
}

impl DurableObject for LoginStore {
    fn new(state: State, env: Env) -> Self {
        let _ = state.storage().sql().exec(
            "CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL)",
            None,
        );
        Self { state, env }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        if req.path() == SEARCH_STATE_PATH {
            if !self.is_search_state_object() {
                return Response::error("Not found", 404);
            }
            return search_state(&self.state, req).await;
        }
        let body = req.bytes().await?;
        let tables = SqlTables(self.state.storage().sql());
        match apply_json(&tables, &body) {
            Ok(text) => {
                let mut r = Response::ok(text)?;
                r.headers_mut().set("Content-Type", "application/json")?;
                Ok(r)
            }
            Err(e) => Response::error(e, 500),
        }
    }
}

impl LoginStore {
    /// True only on the instance named for the search state. Any failure
    /// to tell answers false.
    fn is_search_state_object(&self) -> bool {
        let Ok(ns) = self.env.durable_object(BINDING) else {
            return false;
        };
        let Ok(want) = ns.id_from_name(kb_platform_cloudflare::search::STATE_OBJECT) else {
            return false;
        };
        self.state.id() == want
    }
}

/// The path of the search index state, answered only by the instance
/// named kb_platform_cloudflare::search::STATE_OBJECT. It holds paths,
/// blob shas and commits, never note text.
pub const SEARCH_STATE_PATH: &str = "/search-state";

const SEARCH_STATE_KEY: &str = "search/state";

async fn search_state(state: &State, mut req: Request) -> Result<Response> {
    let t = SqlTables(state.storage().sql());
    match req.method() {
        Method::Get => match t.get(SEARCH_STATE_KEY) {
            Ok(Some(v)) => Response::ok(v),
            Ok(None) => Response::error("Not found", 404),
            Err(e) => Response::error(e, 500),
        },
        Method::Put => {
            let body = req.text().await?;
            match t.put(SEARCH_STATE_KEY, &body) {
                Ok(()) => Response::ok("ok"),
                Err(e) => Response::error(e, 500),
            }
        }
        _ => Response::error("Method not allowed", 405),
    }
}

struct SqlTables(SqlStorage);

#[derive(Deserialize)]
struct Value {
    v: String,
}

#[derive(Deserialize)]
struct Key {
    k: String,
}

fn text<E: std::fmt::Display>(e: E) -> String {
    let _ = e.to_string();
    "the login store table failed".to_owned()
}

impl Tables for SqlTables {
    fn get(&self, key: &str) -> std::result::Result<Option<String>, String> {
        let rows: Vec<Value> = self
            .0
            .exec(
                "SELECT v FROM kv WHERE k = ?",
                vec![SqlStorageValue::from(key)],
            )
            .map_err(text)?
            .to_array()
            .map_err(text)?;
        Ok(rows.into_iter().next().map(|r| r.v))
    }

    fn put(&self, key: &str, value: &str) -> std::result::Result<(), String> {
        self.0
            .exec(
                "INSERT INTO kv (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                vec![SqlStorageValue::from(key), SqlStorageValue::from(value)],
            )
            .map_err(text)?;
        Ok(())
    }

    fn delete(&self, key: &str) -> std::result::Result<(), String> {
        self.0
            .exec(
                "DELETE FROM kv WHERE k = ?",
                vec![SqlStorageValue::from(key)],
            )
            .map_err(text)?;
        Ok(())
    }

    fn list(&self, prefix: &str) -> std::result::Result<Vec<String>, String> {
        let len = i64::try_from(prefix.chars().count()).map_err(text)?;
        let rows: Vec<Key> = self
            .0
            .exec(
                "SELECT k FROM kv WHERE substr(k, 1, ?) = ? ORDER BY k",
                vec![SqlStorageValue::from(len), SqlStorageValue::from(prefix)],
            )
            .map_err(text)?
            .to_array()
            .map_err(text)?;
        Ok(rows.into_iter().map(|r| r.k).collect())
    }
}

/// Sends ops to the login store object.
pub struct DoCaller(SendWrapper<Stub>);

impl DoCaller {
    /// The caller for this Worker's login store.
    pub fn new(env: &Env) -> Result<Self> {
        let stub = env
            .durable_object(BINDING)?
            .id_from_name(OBJECT_NAME)?
            .get_stub()?;
        Ok(Self(SendWrapper(stub)))
    }
}

async fn send_op(stub: &Stub, body: String) -> std::result::Result<String, String> {
    count_subrequest();
    let mut init = RequestInit::new();
    init.with_method(Method::Post).with_body(Some(body.into()));
    let req = Request::new_with_init("https://login-store.internal/op", &init).map_err(text)?;
    let mut resp = stub.fetch_with_request(req).await.map_err(text)?;
    let status = resp.status_code();
    let answer = resp.text().await.map_err(text)?;
    if status != 200 {
        return Err("the login store refused an op".to_owned());
    }
    Ok(answer)
}

#[async_trait]
impl OpCaller for DoCaller {
    async fn call(&self, op: Op) -> std::result::Result<Reply, String> {
        if cfg!(feature = "break_cimd_failure_cache") && matches!(op, Op::CimdFailed { .. }) {
            // Breakage: a failed metadata document fetch is not remembered.
            return Ok(Reply::Done);
        }
        let body = serde_json::to_string(&op).map_err(text)?;
        let stub = &self.0.0;
        let answer = SendFuture::new(send_op(stub, body)).await?;
        reply_from_json(&answer)
    }
}

/// The login store of this Worker, as the crate's `Storage`.
pub fn storage(env: &Env) -> Result<OpsStorage<DoCaller>> {
    Ok(OpsStorage::new(DoCaller::new(env)?))
}

/// Local only: passes one op from the native conformance run to the
/// object. Routed only when the switch is on, which the settings allow on
/// a loopback address only; the request must come to a loopback host too.
/// The query `object=<name>` picks a separate object, so each conformance
/// test starts from an empty store.
pub async fn local_proxy(mut req: Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if !local {
        return Response::error("Not found", 404);
    }
    let name = url
        .query_pairs()
        .find(|(k, _)| k == "object")
        .map(|(_, v)| v.into_owned())
        .filter(|v| {
            (1..=64).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .unwrap_or_else(|| "conformance".to_owned());
    let body = req.text().await?;
    let stub = env
        .durable_object(BINDING)?
        .id_from_name(&format!("local-{name}"))?
        .get_stub()?;
    match send_op(&stub, body).await {
        Ok(text) => {
            let mut r = Response::ok(text)?;
            r.headers_mut().set("Content-Type", "application/json")?;
            Ok(r)
        }
        Err(e) => Response::error(e, 500),
    }
}
