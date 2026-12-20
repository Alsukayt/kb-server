//! The Cloudflare Worker of the knowledge base template.
//!
//! The Workers glue only: requests in, responses out, the Durable Object,
//! outbound fetches and the MCP library. Every decision is made by
//! kb-platform-cloudflare, the crate one folder up, which is tested on the
//! host. Logs hold one line per request: method, path without query,
//! status, time and outbound request count.

mod crypto;
mod fetch;
mod login;
mod mcp;
mod search;
mod store;

use kb_platform_cloudflare::html::{PAGE_HEADERS, error_page};
use kb_platform_cloudflare::login_store::{self, OpCaller, Reply};
use kb_platform_cloudflare::logline;
use kb_platform_cloudflare::routes::{self, Open, Route};
use kb_platform_cloudflare::settings::Settings;
use oauth_provider::OAuthError;
use serde_json::Value;
use std::cell::Cell;
use worker::{
    Context, Date, Env, Request, Response, Result, ScheduleContext, ScheduledEvent, console_log,
    event,
};

pub use store::LoginStore;

/// The build marker, from build.rs.
pub const BUILD: &str = env!("KB_BUILD_MARKER");

thread_local! {
    static SUBREQUESTS: Cell<u32> = const { Cell::new(0) };
    /// The first failed call of the running search sync. Records only while
    /// scheduled runs sync_index. Stage, counts and error class only.
    static SYNC_FAIL: std::cell::RefCell<logline::SyncFail> = std::cell::RefCell::new(logline::SyncFail::default());
}

/// Counts one outbound request: a fetch or a call to the Durable Object.
pub(crate) fn count_subrequest() {
    SUBREQUESTS.with(|c| c.set(c.get() + 1));
}

/// Records where a search sync call failed, once per run: the first
/// failure is the cause, later ones follow from it. Ignored outside the
/// scheduled sync, so a request path failure never sets the field.
pub(crate) fn record_sync_fail(stage: logline::Stage, items: usize, bytes: usize, class: &str) {
    SYNC_FAIL.with(|f| f.borrow_mut().record(stage, items, bytes, class));
}

fn subrequests() -> u32 {
    SUBREQUESTS.with(Cell::get)
}

/// Reads a setting: a secret or a variable of that name.
fn setting(env: &Env, name: &str) -> Option<String> {
    env.secret(name)
        .ok()
        .map(|s| s.to_string())
        .or_else(|| env.var(name).ok().map(|v| v.to_string()))
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    SUBREQUESTS.with(|c| c.set(0));
    let started = Date::now().as_millis();
    let method = req.method().to_string();
    let target = req.path();
    let settings = Settings::load(|n| setting(&env, n));
    let loopback = settings.as_ref().is_ok_and(|s| s.loopback);
    let answer = match settings {
        Ok(s) => handle(req, &env, &s).await,
        Err(e) if cfg!(feature = "break_settings_check") => {
            let _ = e;
            Response::error("Not found", 404)
        }
        Err(e) => page(
            503,
            "Not configured",
            &format!("The server is not configured: {e}."),
        ),
    };
    let mut resp = match answer {
        Ok(r) => r,
        Err(_) => page(500, "Server error", "Something went wrong on the server.")?,
    };
    let count = subrequests();
    if loopback {
        // Local runs only: the scripted client test reads the count.
        resp.headers_mut()
            .set("X-Kb-Subrequests", &count.to_string())?;
    }
    let took = Date::now().as_millis().saturating_sub(started);
    console_log!(
        "{}",
        logline::line(&method, &target, resp.status_code(), took, count)
    );
    Ok(resp)
}

/// The cron trigger (wrangler.toml [triggers]): sweeps the login store.
/// One log line, like a request's: `CRON /sweep <status> ...`.
#[event(scheduled)]
async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    SUBREQUESTS.with(|c| c.set(0));
    let started = Date::now().as_millis();
    let status = match sweep(&env).await {
        Ok(()) => 200,
        Err(_) => 500,
    };
    let took = Date::now().as_millis().saturating_sub(started);
    console_log!(
        "{}",
        logline::line("CRON", "/sweep", status, took, subrequests())
    );
    // The search index sync runs on the same trigger, with a fresh count
    // of subrequests, so the five cron triggers of the Free plan are not
    // spent on it.
    SUBREQUESTS.with(|c| c.set(0));
    SYNC_FAIL.with(|f| f.borrow_mut().begin());
    let started = Date::now().as_millis();
    let synced = sync_index(&env).await;
    let fail = SYNC_FAIL.with(|f| f.borrow_mut().finish());
    let status = match synced {
        Ok(()) => 200,
        Err(Skip::NotConfigured) => 204,
        Err(Skip::Failed) => 500,
    };
    let took = Date::now().as_millis().saturating_sub(started);
    let mut line = logline::line("CRON", "/search-sync", status, took, subrequests());
    if status == 500
        && let Some(f) = fail
    {
        line.push(' ');
        line.push_str(&f);
    }
    console_log!("{}", line);
}

enum Skip {
    NotConfigured,
    Failed,
}

/// One scheduled run of the search index: a rebuild when the setting
/// KB_SEARCH_REBUILD asks for a new one, else a sync towards the head.
/// Reads the notes through the plain GitHub store, never the encrypting
/// one, so no encrypted note can be decrypted on this path.
async fn sync_index(env: &Env) -> std::result::Result<(), Skip> {
    use kb_core::Storage;
    use kb_platform_cloudflare::search::{REBUILD_SETTING, Rebuild, rebuild_request, sync_looks};
    let s = Settings::load(|n| setting(env, n)).map_err(|_| Skip::NotConfigured)?;
    let search = search::Search::from_env(env).ok_or(Skip::NotConfigured)?;
    let store = login::notes(&s).ok_or(Skip::Failed)?;
    let b = search.backend();
    let max = sync_looks(s.find_plan);
    let asked = setting(env, REBUILD_SETTING);
    let result = match rebuild_request(asked.as_deref()).map_err(|_| Skip::Failed)? {
        None => kb_core::search::sync(&store, &b, max).await,
        Some(r) => {
            let at = match r {
                Rebuild::Head => store.head().await.map_err(|_| Skip::Failed)?,
                Rebuild::At(c) => kb_core::CommitId::new(c),
            };
            let token = asked.unwrap_or_default();
            kb_core::search::rebuild(&store, &b, &at, token.trim(), max).await
        }
    };
    result.map(|_| ()).map_err(|e| {
        if let kb_core::search::SearchError::Storage(e) = e {
            // A fixed label and status only: the error text may hold a path.
            let class = logline::storage_class(&e);
            record_sync_fail(logline::Stage::Read, 0, 0, &class);
        }
        Skip::Failed
    })
}

async fn sweep(env: &Env) -> std::result::Result<(), String> {
    if cfg!(feature = "break_sweep_cron") {
        return Ok(());
    }
    let caller = store::DoCaller::new(env).map_err(|e| e.to_string())?;
    let now = chrono::Utc::now();
    match caller.call(login_store::scheduled_sweep(now)).await? {
        Reply::Swept { .. } => Ok(()),
        _ => Err("the login store sent an unexpected reply".to_owned()),
    }
}

async fn handle(req: Request, env: &Env, s: &Settings) -> Result<Response> {
    let open = Open {
        registration: s.dynamic_registration,
        revoke_command: s.revoke_key_sha256.is_some(),
        local_login_store: s.local.login_store_proxy,
    };
    let method = req.method().to_string();
    let route = routes::route(&method, &req.path(), open);
    match route {
        Route::ServerMetadata => login::server_metadata(env, s),
        Route::ResourceMetadata => login::resource_metadata(env, s),
        Route::Register => login::register(req, env, s).await,
        Route::Authorize => login::authorize(req, env, s).await,
        Route::Decide => login::decide(req, env, s).await,
        Route::Callback => login::callback(req, env, s).await,
        Route::Token => login::token(req, env, s).await,
        Route::Revoke => login::revoke(req, env, s).await,
        Route::Mcp => mcp::serve(req, env, s).await,
        Route::AdminConnections => login::admin(req, env, s, false).await,
        Route::AdminRevoke => login::admin(req, env, s, true).await,
        Route::LocalLoginStore => store::local_proxy(req, env).await,
        Route::LocalEmbedCheck => search::local_embed_check(req).await,
        Route::MethodNotAllowed => Response::error("Method not allowed", 405),
        Route::NotFound if cfg!(feature = "break_unknown_path") => Response::ok("ok"),
        Route::NotFound => Response::error("Not found", 404),
    }
}

/// A JSON answer that is never cached.
pub(crate) fn json(v: &Value, status: u16) -> Result<Response> {
    let mut r = Response::from_json(v)?.with_status(status);
    r.headers_mut().set("Cache-Control", "no-store")?;
    Ok(r)
}

/// An OAuth error answer, with its challenge when it has one.
pub(crate) fn oauth_error(e: &OAuthError) -> Result<Response> {
    let mut r = json(&e.body(), e.status)?;
    if let Some(c) = &e.challenge {
        r.headers_mut().set("WWW-Authenticate", c)?;
    }
    Ok(r)
}

/// An HTML answer with the page headers.
pub(crate) fn html(status: u16, body: String) -> Result<Response> {
    let mut r = Response::from_html(body)?.with_status(status);
    for (k, v) in PAGE_HEADERS {
        r.headers_mut().set(k, v)?;
    }
    Ok(r)
}

/// The error page.
pub(crate) fn page(status: u16, title: &str, message: &str) -> Result<Response> {
    html(status, error_page(title, message))
}

/// A redirect that is never cached.
pub(crate) fn redirect(to: &str) -> Result<Response> {
    let mut r = Response::empty()?.with_status(302);
    r.headers_mut().set("Location", to)?;
    r.headers_mut().set("Cache-Control", "no-store")?;
    Ok(r)
}
