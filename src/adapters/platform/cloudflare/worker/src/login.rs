//! The login routes: discovery, registration (when on), the authorization
//! request with its consent page, GitHub sign in, the token and revocation
//! endpoints, and the revoke command.

use crate::fetch::{Cap, CimdFetcher, GitHubTransport, Outbound, send};
use crate::store::{DoCaller, storage};
use crate::{html, json, oauth_error, page, redirect};
use chrono::{Duration, Utc};
use futures::StreamExt;
use kb_core::Storage as _;
use kb_platform_cloudflare::consent::{self, ConsentView};
use kb_platform_cloudflare::cookie;
use kb_platform_cloudflare::github;
use kb_platform_cloudflare::grant::{Grant, scope_str};
use kb_platform_cloudflare::identity::{self, IdentityMap};
use kb_platform_cloudflare::limits::{
    GITHUB_FETCH_TIMEOUT_MS, MAX_FORM_BYTES, PENDING_TTL_SECONDS,
};
use kb_platform_cloudflare::login_store::{Op, OpCaller, OpsStorage, Pending, Reply};
use kb_platform_cloudflare::mcp::CappedBody;
use kb_platform_cloudflare::provider::{self, SERVICE_NAME};
use kb_platform_cloudflare::revoke;
use kb_platform_cloudflare::settings::Settings;
use kb_platform_cloudflare::signin::{self, Stop};
use kb_storage_github::GitHubStore;
use oauth_provider::{AuthorizationRequest, Provider, parse_params, token};
use serde_json::json;
use worker::{Env, Method, Request, Response, Result};

type P = Provider<OpsStorage<DoCaller>>;

fn make(env: &Env, s: &Settings) -> Result<P> {
    let docs = CimdFetcher {
        map: s.local.cimd_map.clone(),
        store: DoCaller::new(env)?,
    };
    provider::provider(s, storage(env)?, docs).map_err(|e| worker::Error::RustError(e.to_string()))
}

/// Reads a request body up to `cap` bytes; `None` when it is larger.
pub(crate) async fn body_capped(req: &mut Request, cap: usize) -> Result<Option<Vec<u8>>> {
    let declared = req
        .headers()
        .get("Content-Length")?
        .and_then(|v| v.trim().parse::<usize>().ok());
    if declared.is_some_and(|n| n > cap) {
        return Ok(None);
    }
    let mut body = CappedBody::new(cap);
    let Ok(mut stream) = req.stream() else {
        return Ok(Some(Vec::new()));
    };
    while let Some(chunk) = stream.next().await {
        if body.push(&chunk?).is_err() {
            return Ok(None);
        }
    }
    Ok(Some(body.into_bytes()))
}

fn too_large() -> Result<Response> {
    Response::error("Request body too large", 413)
}

pub fn server_metadata(env: &Env, s: &Settings) -> Result<Response> {
    json(&make(env, s)?.authorization_server_metadata(), 200)
}

pub fn resource_metadata(env: &Env, s: &Settings) -> Result<Response> {
    json(
        &make(env, s)?.protected_resource_metadata(&s.mcp_resource()),
        200,
    )
}

pub async fn register(mut req: Request, env: &Env, s: &Settings) -> Result<Response> {
    let Some(body) = body_capped(&mut req, MAX_FORM_BYTES).await? else {
        return too_large();
    };
    match make(env, s)?.register(&body).await {
        Ok(v) => json(&v, 201),
        Err(e) => oauth_error(&e),
    }
}

/// Runs the crate's checks of an authorization request's parameters.
async fn checked(p: &P, raw: &str) -> Result<std::result::Result<AuthorizationRequest, Response>> {
    let Ok(params) = parse_params(raw) else {
        return Ok(Err(page(
            400,
            "Cannot connect",
            "A parameter was sent more than once.",
        )?));
    };
    match p.authorization(&params).await {
        Ok(a) => Ok(Ok(a)),
        Err(e) => Ok(Err(page(e.status, "Cannot connect", &e.message)?)),
    }
}

fn params_of(a: &AuthorizationRequest) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in &a.params {
        q.append_pair(k, v);
    }
    q.finish()
}

/// GET /authorize: check the request, keep it as a pending sign in bound
/// to this browser, and show the consent page.
pub async fn authorize(req: Request, env: &Env, s: &Settings) -> Result<Response> {
    let raw = req.url()?.query().unwrap_or_default().to_owned();
    let p = make(env, s)?;
    let a = match checked(&p, &raw).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    let id = token::random_alnum(32);
    let bind = token::random_alnum(32);
    let pending = Pending {
        params: params_of(&a),
        bind_digest: token::digest(&bind),
        scope: None,
        expires_at: Utc::now() + Duration::seconds(PENDING_TTL_SECONDS),
    };
    p.storage()
        .call(Op::PutPending {
            id: id.clone(),
            pending,
        })
        .await
        .map_err(worker::Error::RustError)?;
    let set_cookie = cookie::set(&id, &bind, s);
    if cfg!(feature = "break_consent_step") {
        // Breakage: no consent step; the scope is set to write and the
        // browser goes straight on to GitHub.
        p.storage()
            .call(Op::SetPendingScope {
                id: id.clone(),
                scope: "write".into(),
                at: Utc::now(),
            })
            .await
            .map_err(worker::Error::RustError)?;
        let mut r = redirect(&github::authorize_url(s, &id))?;
        r.headers_mut().set("Set-Cookie", &set_cookie)?;
        return Ok(r);
    }
    let screen = p.consent(&a);
    let about = screen.about(SERVICE_NAME);
    let warning = screen.warning();
    let page_html = consent::render(&ConsentView {
        service_name: SERVICE_NAME,
        client_name: &a.client.name,
        about: &about,
        warning: warning.as_deref(),
        redirect_uri: &a.redirect_uri,
        pending_id: &id,
    });
    let mut r = html(200, page_html)?;
    r.headers_mut().set("Set-Cookie", &set_cookie)?;
    Ok(r)
}

fn same_origin(req: &Request, s: &Settings) -> Result<bool> {
    if cfg!(feature = "break_consent_origin") {
        return Ok(true);
    }
    Ok(match req.headers().get("Origin")? {
        None => true,
        Some(o) => o.trim_end_matches('/') == s.base_url,
    })
}

fn not_this_browser() -> Result<Response> {
    page(
        400,
        "Cannot connect",
        "This sign in did not start in this browser. Start connecting from the app again.",
    )
}

fn expired() -> Result<Response> {
    page(
        400,
        "Cannot connect",
        "This sign in is unknown or has expired. Start connecting from the app again.",
    )
}

/// POST /authorize: the consent form's answer.
pub async fn decide(mut req: Request, env: &Env, s: &Settings) -> Result<Response> {
    if !same_origin(&req, s)? {
        return page(
            403,
            "Cannot connect",
            "The form did not come from this sign in page. Start connecting from the app again.",
        );
    }
    let cookies = req.headers().get("Cookie")?;
    let Some(body) = body_capped(&mut req, MAX_FORM_BYTES).await? else {
        return too_large();
    };
    let Ok(d) = consent::parse_decision(&String::from_utf8_lossy(&body)) else {
        return page(
            400,
            "Cannot connect",
            "The answer of the consent form could not be read.",
        );
    };
    let p = make(env, s)?;
    let now = Utc::now();
    let got = if cfg!(feature = "break_decide_cookie") {
        // Breakage: the consent answer is taken without the cookie check.
        signin::read(p.storage(), &d.pending_id, now).await
    } else {
        signin::answer_pending(p.storage(), s, cookies.as_deref(), &d.pending_id, now).await
    };
    let pending = match got {
        Ok(pending) => pending,
        Err(Stop::NotThisBrowser) => return not_this_browser(),
        // A store failure answers as expired here (a known limit, NOTES.md).
        Err(Stop::Expired | Stop::Unavailable) => return expired(),
    };
    if !d.approve {
        let _ = p
            .storage()
            .call(Op::TakePending {
                id: d.pending_id.clone(),
                at: now,
            })
            .await;
        let a = match checked(&p, &pending.params).await? {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };
        let mut r = redirect(&p.deny(&a))?;
        r.headers_mut()
            .set("Set-Cookie", &cookie::clear(&d.pending_id, s))?;
        return Ok(r);
    }
    let op = Op::SetPendingScope {
        id: d.pending_id.clone(),
        scope: scope_str(d.scope).to_owned(),
        at: now,
    };
    match p.storage().call(op).await {
        Ok(Reply::Flag { yes: true }) => redirect(&github::authorize_url(s, &d.pending_id)),
        _ => expired(),
    }
}

async fn github_user(s: &Settings, code: &str) -> Option<github::GitHubUser> {
    let (url, form) = github::token_request(s, code);
    let got = send(Outbound {
        url: &url,
        method: Method::Post,
        headers: vec![
            ("Accept", "application/json".to_owned()),
            (
                "Content-Type",
                "application/x-www-form-urlencoded".to_owned(),
            ),
            ("User-Agent", kb_storage_github::USER_AGENT.to_owned()),
        ],
        body: Some(form),
        timeout_ms: GITHUB_FETCH_TIMEOUT_MS,
        cap: Cap::None,
        follow_redirects: false,
    })
    .await
    .ok()?;
    let user_token = github::token_from_answer(got.status, &String::from_utf8_lossy(&got.body))?;
    let got = send(Outbound {
        url: &github::user_url(s),
        method: Method::Get,
        headers: vec![
            ("Authorization", format!("Bearer {user_token}")),
            ("Accept", "application/vnd.github+json".to_owned()),
            (
                "X-GitHub-Api-Version",
                kb_storage_github::API_VERSION.to_owned(),
            ),
            ("User-Agent", kb_storage_github::USER_AGENT.to_owned()),
        ],
        body: None,
        timeout_ms: GITHUB_FETCH_TIMEOUT_MS,
        cap: Cap::None,
        follow_redirects: false,
    })
    .await
    .ok()?;
    github::user_from_answer(got.status, &String::from_utf8_lossy(&got.body))
}

/// The notes store for one request.
pub(crate) fn notes(s: &Settings) -> Option<GitHubStore<GitHubTransport>> {
    let base = github::api_base(s).to_owned();
    let download_map = github::download_map(s);
    let store = GitHubStore::new(
        GitHubTransport { base, download_map },
        &s.notes_owner,
        &s.notes_repo,
        &s.notes_branch,
        s.notes_token.clone(),
    )
    .ok()?;
    match &s.author {
        Some((n, e)) => store.with_author(n, e).ok(),
        None => Some(store),
    }
}

/// The person's folder from the identity map, read at the head.
async fn folder_of(
    s: &Settings,
    account: &str,
) -> std::result::Result<Option<String>, &'static str> {
    if cfg!(feature = "break_identity_map") {
        return Ok(Some("sample-user".to_owned()));
    }
    let store = notes(s).ok_or("the notes repository settings are not usable")?;
    let head = store
        .head()
        .await
        .map_err(|_| "the notes repository could not be read")?;
    let file = store
        .read(&head, identity::PATH)
        .await
        .map_err(|_| "the identity map could not be read")?
        .ok_or("the notes repository has no identity map")?;
    let map = IdentityMap::parse(&file.content).map_err(|_| "the identity map is not usable")?;
    Ok(map.folder_of(account).map(str::to_owned))
}

/// Takes the pending sign in `id` out of the store: it works once.
async fn take_pending(p: &P, id: &str, at: chrono::DateTime<Utc>) -> Option<Pending> {
    match p
        .storage()
        .call(Op::TakePending {
            id: id.to_owned(),
            at,
        })
        .await
    {
        Ok(Reply::Pending { pending }) => pending,
        _ => None,
    }
}

/// GET /callback: GitHub sends the browser back here. HEAD and other
/// methods answer 405 (see routes), so a link preview never reaches it.
///
/// The pending sign in is read first and taken only once the request has
/// shown the binding cookie and the consent form was answered. A request
/// without the cookie (a prefetch, a link preview, another browser) is
/// refused and leaves the sign in for the browser that started it.
pub async fn callback(req: Request, env: &Env, s: &Settings) -> Result<Response> {
    let url = req.url()?;
    let get = |k: &str| {
        url.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    let Some(id) =
        get("state").filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_alphanumeric()))
    else {
        return expired();
    };
    let cookies = req.headers().get("Cookie")?;
    let p = make(env, s)?;
    let now = Utc::now();
    let got = if cfg!(feature = "break_callback_take_first") {
        // Breakage: the sign in is taken (deleted) before the cookie
        // check, which stays, so a request without the cookie spends it.
        match take_pending(&p, &id, now).await {
            Some(pending) if cookie::bound(cookies.as_deref(), &id, &pending.bind_digest, s) => {
                Ok(pending)
            }
            Some(_) => Err(Stop::NotThisBrowser),
            None => Err(Stop::Expired),
        }
    } else if cfg!(feature = "break_callback_cookie") {
        // Breakage: the callback reads the sign in without the cookie check.
        signin::read(p.storage(), &id, now).await
    } else {
        signin::callback_pending(p.storage(), s, cookies.as_deref(), &id, now).await
    };
    let pending = match got {
        Ok(pending) => pending,
        Err(Stop::Expired) => return expired(),
        Err(Stop::NotThisBrowser) => return not_this_browser(),
        Err(Stop::Unavailable) => {
            return page(
                503,
                "Cannot connect",
                "The sign in could not be read. Try again.",
            );
        }
    };
    let scope = match pending.scope.clone() {
        Some(scope) => scope,
        None if cfg!(feature = "break_callback_needs_consent") => "write".to_owned(),
        None => return expired(),
    };
    // Spent now, so a state works once whatever happens next.
    if take_pending(&p, &id, now).await.is_none() && !cfg!(feature = "break_callback_take_first") {
        return expired();
    }
    let Some(code) = get("code").filter(|c| !c.is_empty() && c.len() <= 255) else {
        return page(400, "Cannot connect", "GitHub did not sign you in.");
    };
    let Some(user) = github_user(s, &code).await else {
        return page(502, "Cannot connect", "GitHub sign in failed. Try again.");
    };
    let account = user.account();
    if !github::allowed(s, &user) && !cfg!(feature = "break_allowlist") {
        return page(
            403,
            "Not allowed",
            "This account is not on the allowed list of this server.",
        );
    }
    let folder = match folder_of(s, &account).await {
        Ok(Some(f)) => f,
        Ok(None) => {
            return page(
                403,
                "Not allowed",
                "The identity map gives this account no folder.",
            );
        }
        Err(why) => return page(503, "Cannot connect", &format!("Sign in stopped: {why}.")),
    };
    let a = match checked(&p, &pending.params).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    let scope = match scope.as_str() {
        "read" => kb_core::Scope::Read,
        "write" => kb_core::Scope::Write,
        _ => return expired(),
    };
    let grant = Grant {
        account,
        folder,
        scope,
    };
    let to = p
        .approve(&a, &grant.subject(), &[scope_str(grant.scope).to_owned()])
        .await
        .map_err(|e| worker::Error::RustError(e.to_string()))?;
    let mut r = redirect(&to)?;
    r.headers_mut().set("Set-Cookie", &cookie::clear(&id, s))?;
    Ok(r)
}

pub async fn token(mut req: Request, env: &Env, s: &Settings) -> Result<Response> {
    let ct = req.headers().get("Content-Type")?;
    let auth = req.headers().get("Authorization")?;
    let Some(body) = body_capped(&mut req, MAX_FORM_BYTES).await? else {
        return too_large();
    };
    match make(env, s)?
        .token(&body, ct.as_deref(), auth.as_deref())
        .await
    {
        Ok(issued) => json(&issued.body(), 200),
        Err(e) => oauth_error(&e),
    }
}

pub async fn revoke(mut req: Request, env: &Env, s: &Settings) -> Result<Response> {
    let ct = req.headers().get("Content-Type")?;
    let auth = req.headers().get("Authorization")?;
    let Some(body) = body_capped(&mut req, MAX_FORM_BYTES).await? else {
        return too_large();
    };
    match make(env, s)?
        .revoke(&body, ct.as_deref(), auth.as_deref())
        .await
    {
        Ok(()) => json(&json!({}), 200),
        Err(e) => oauth_error(&e),
    }
}

/// The revoke command: list (`revoke` false) or delete an account's grants.
pub async fn admin(mut req: Request, env: &Env, s: &Settings, delete: bool) -> Result<Response> {
    let auth = req.headers().get("Authorization")?;
    let ok = revoke::authorized(auth.as_deref(), s.revoke_key_sha256.as_deref());
    if !ok && !cfg!(feature = "break_revoke_command") {
        return json(&json!({"error": "unauthorized"}), 401);
    }
    let Some(body) = body_capped(&mut req, MAX_FORM_BYTES).await? else {
        return too_large();
    };
    let Some(r) = revoke::parse_request(&body) else {
        return json(
            &json!({"error": "send {\"account\": \"github:<id>\"} and optionally a client_id"}),
            400,
        );
    };
    let prefix = Grant::subject_prefix(&r.account);
    let at = Utc::now();
    let caller = DoCaller::new(env)?;
    let op = if delete {
        Op::RevokeAccount {
            prefix,
            client_id: r.client_id,
            at,
        }
    } else {
        Op::AccountConnections { prefix, at }
    };
    match caller.call(op).await.map_err(worker::Error::RustError)? {
        Reply::Count { n } => json(&json!({"revoked_tokens": n}), 200),
        Reply::Connections { connections } => json(&json!({"connections": connections}), 200),
        _ => json(&json!({"error": "unexpected reply"}), 500),
    }
}
