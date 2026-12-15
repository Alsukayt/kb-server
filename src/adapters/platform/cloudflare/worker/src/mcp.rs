//! The MCP endpoint: the bearer check, the body cap, the caller, and the
//! core's tools served through turbomcp-wasm (stateless Streamable HTTP).

use crate::crypto::{self, WebCipher};
use crate::fetch::GitHubTransport;
use crate::json;
use crate::login::{body_capped, notes};
use crate::search::Search;
use crate::store::storage;
use kb_core::encrypted::backup_digest;
use kb_core::tools::TOOLS;
use kb_core::{Caller, Scope, ServerInfo, dispatch_with, dispatch_with_plain, tool_definitions};
use kb_core::{EncryptingStore, KeyState};
use kb_platform_cloudflare::grant::Grant;
use kb_platform_cloudflare::limits::MAX_BODY_BYTES;
use kb_platform_cloudflare::mcp::{self, SESSION_RANDOM_CHARS};
use kb_platform_cloudflare::provider;
use kb_platform_cloudflare::settings::Settings;
use kb_storage_github::GitHubStore;
use oauth_provider::{NoDocuments, token};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::rc::Rc;
use turbomcp_wasm::wasm_server::{EndpointConfig, McpServer, ToolResult, WasmHandlerExt};
use worker::{Env, Method, Request, RequestInit, Response, Result};

/// The arguments of the tool at index N of the core's tool list: any JSON,
/// checked by the core, with the core's input schema.
#[derive(Deserialize)]
#[serde(transparent)]
struct ToolArgs<const N: usize>(Value);

impl<const N: usize> JsonSchema for ToolArgs<N> {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed(TOOLS.get(N).map_or("arguments", |t| t.name))
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let schema = TOOLS
            .get(N)
            .map_or(json!({"type": "object"}), |t| t.input_schema());
        Schema::try_from(schema).unwrap_or_default()
    }
}

struct ToolCtx {
    store: EncryptingStore<GitHubStore<GitHubTransport>, WebCipher>,
    info: ServerInfo,
    caller: Caller,
    search: Option<Search>,
}

impl ToolCtx {
    async fn run(&self, name: &str, args: Value) -> ToolResult {
        let backend = self.search.as_ref().map(Search::backend);
        let b = backend.as_ref();
        let answer = if cfg!(feature = "break_encrypting_store") {
            dispatch_with(self.store.inner(), &self.info, &self.caller, name, &args, b).await
        } else {
            dispatch_with_plain(
                &self.store,
                self.store.inner(),
                &self.info,
                &self.caller,
                name,
                &args,
                b,
            )
            .await
        };
        match answer {
            Ok(v) => ToolResult::text(v.to_string()),
            Err(f) => ToolResult::error(f.to_json().to_string()),
        }
    }
}

/// True when `indices` is exactly 0, 1, 2 and on, one per entry of TOOLS.
const fn indices_are_every_tool(indices: &[usize]) -> bool {
    if indices.len() != TOOLS.len() {
        return false;
    }
    let mut i = 0;
    while i < indices.len() {
        if indices[i] != i {
            return false;
        }
        i += 1;
    }
    true
}

macro_rules! register {
    ($b:ident, $listed:ident, $ctx:ident, $($n:literal),*) => {
        // The list must name every tool of the core: a tool left out would
        // be dropped without a sound, so the build fails instead.
        const _: () = assert!(
            [$($n),*].len() == TOOLS.len(),
            "the register! list does not name every tool of the core"
        );
        // The build fails unless the indices are exactly 0, 1, 2 and on to
        // the last tool, so a new tool cannot be left unregistered.
        const _: () = assert!(
            indices_are_every_tool(&[$($n),*]),
            "register! must list every index of TOOLS once, in order"
        );
        $(
            if let Some(spec) = TOOLS.get($n)
                && $listed.contains(&spec.name)
            {
                let ctx = Rc::clone(&$ctx);
                $b = $b.tool::<ToolArgs<$n>, _, _>(spec.name, spec.description, move |a: ToolArgs<$n>| {
                    let ctx = Rc::clone(&ctx);
                    async move { ctx.run(spec.name, a.0).await }
                });
            }
        )*
    };
}

fn server(ctx: Rc<ToolCtx>, scope: Scope) -> McpServer {
    let shown = if cfg!(feature = "break_read_scope_tools") {
        Scope::Write
    } else {
        scope
    };
    let listed: Vec<&str> = tool_definitions(shown).iter().map(|d| d.name).collect();
    let mut b = McpServer::builder(provider::SERVICE_NAME, env!("CARGO_PKG_VERSION"));
    register!(b, listed, ctx, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13);
    b.build()
}

fn config() -> EndpointConfig {
    let cap = if cfg!(feature = "break_body_cap") {
        usize::MAX / 2
    } else {
        MAX_BODY_BYTES
    };
    EndpointConfig::default().max_body_size(cap)
}

/// POST /mcp.
pub async fn serve(mut req: Request, env: &Env, s: &Settings) -> Result<Response> {
    if req.method() == Method::Options {
        return McpServer::builder(provider::SERVICE_NAME, "0")
            .build()
            .handle_worker_request_with_config(req, &config())
            .await;
    }
    let resource = s.mcp_resource();
    let p = provider::provider(s, storage(env)?, NoDocuments)
        .map_err(|e| worker::Error::RustError(e.to_string()))?;
    let header = req.headers().get("Authorization")?;
    // A login store failure is a 503 (Refusal::Unavailable), so a client
    // keeps a good token; only a token found bad is a 401.
    let checked = provider::bearer_grant(&p, header.as_deref(), &resource).await;
    let grant = match (checked, cfg!(feature = "break_mcp_token")) {
        (Ok(g), _) => g,
        (Err(_), true) => Grant {
            account: "github:0".into(),
            folder: "sample-user".into(),
            scope: Scope::Write,
        },
        (Err(refusal), false) => {
            let (status, challenge) = provider::unauthorized(&p, &resource, &refusal);
            let mut r = json(&json!({"error": "unauthorized"}), status)?;
            if let Some(c) = challenge.filter(|_| !cfg!(feature = "break_mcp_401_header")) {
                r.headers_mut().set("WWW-Authenticate", &c)?;
            }
            return Ok(r);
        }
    };

    let cap = if cfg!(feature = "break_body_cap") {
        usize::MAX / 2
    } else {
        MAX_BODY_BYTES
    };
    let Some(body) = body_capped(&mut req, cap).await? else {
        return Response::error("Request body too large", 413);
    };
    let Ok(text) = String::from_utf8(body) else {
        return Response::error("The body is not UTF-8", 400);
    };
    let peek: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let initialize = peek.get("method").and_then(Value::as_str) == Some("initialize");
    let session_header = req.headers().get("Mcp-Session-Id")?;
    let (session, client, new_session) = if initialize {
        let name = peek
            .pointer("/params/clientInfo/name")
            .and_then(Value::as_str);
        let client = mcp::client_name(name);
        let random = token::random_alnum(SESSION_RANDOM_CHARS);
        let id = mcp::new_session_id(&random, &client);
        (random, client, Some(id))
    } else {
        let (session, client) = mcp::session_from_header(session_header.as_deref());
        (session, client, None)
    };
    let Ok(caller) = mcp::caller(&grant, &session, &client) else {
        return Response::error("The grant's folder is not usable", 403);
    };
    let Some(store) = notes(s) else {
        return Response::error("The notes repository settings are not usable", 503);
    };
    let info = ServerInfo {
        build: crate::BUILD.to_owned(),
        credential: Some(s.notes_token.clone()),
        find_plan: s.find_plan,
        today: Some(chrono::Utc::now().format("%Y-%m-%d").to_string()),
    };
    // Every tool goes through the encrypting store: reads of encrypted
    // folders decrypt, writes into them encrypt. Web Crypto must first pass
    // the published vectors in this isolate.
    if !crypto::self_test(s.local.break_self_test).await && !cfg!(feature = "break_selftest_gate") {
        return Response::error("Encryption is not available on this server", 503);
    }
    let backup = match &s.master_key {
        Some(k) if cfg!(feature = "break_backup_setting") => {
            backup_digest(&WebCipher, k).await.ok()
        }
        _ => s.master_key_backup_sha256.clone(),
    };
    let Ok(keys) = KeyState::new(&WebCipher, s.master_key.clone(), backup.as_deref()).await else {
        return Response::error("Encryption is not available on this server", 503);
    };
    let store = EncryptingStore::new(store, WebCipher, keys, s.encrypted_folders.clone());
    let ctx = Rc::new(ToolCtx {
        store,
        info,
        caller,
        search: Search::from_env(env),
    });

    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(req.headers().clone())
        .with_body(Some(text.into()));
    let inner = Request::new_with_init(req.url()?.as_ref(), &init)?;
    let mut resp = server(ctx, grant.scope)
        .handle_worker_request_with_config(inner, &config())
        .await?;
    if let Some(id) = new_session
        && resp.status_code() == 200
    {
        resp.headers_mut().set("Mcp-Session-Id", &id)?;
    }
    Ok(resp)
}
