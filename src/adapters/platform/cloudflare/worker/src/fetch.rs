//! Outbound requests: one helper with a timeout and an optional streamed
//! size cap, the GitHub transport of kb-storage-github, and the fetcher of
//! Client ID Metadata Documents. No redirect is ever followed. Nothing here
//! logs.

use crate::count_subrequest;
use crate::store::DoCaller;
use async_trait::async_trait;
use chrono::Utc;
use futures::StreamExt;
use futures::future::{Either, select};
use kb_platform_cloudflare::cimd::{self, DocumentBody};
use kb_platform_cloudflare::limits::{
    CIMD_FAILURE_TTL_SECONDS, CIMD_FETCH_TIMEOUT_MS, GITHUB_FETCH_TIMEOUT_MS,
};
use kb_platform_cloudflare::login_store::{Op, OpCaller, Reply};
use kb_storage_github::{
    Method as GMethod, Request as GRequest, Response as GResponse, Transport, TransportError,
};
use oauth_provider::Documents;
use oauth_provider::clients::parse_document;
use std::pin::pin;
use std::time::Duration;
use worker::send::SendFuture;
use worker::{
    AbortController, Delay, Fetch, Headers, Method, Request, RequestInit, RequestRedirect,
};

/// One answer.
pub struct Fetched {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Why a fetch gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    /// No answer, or a body that could not be read.
    Network,
    /// The time ran out.
    Timeout,
    /// The body passed the cap.
    TooLarge,
}

/// What to send.
pub struct Outbound<'a> {
    pub url: &'a str,
    pub method: Method,
    pub headers: Vec<(&'a str, String)>,
    pub body: Option<String>,
    pub timeout_ms: u32,
    /// Stop reading the body past this many bytes (the metadata document cap).
    pub capped: bool,
    pub follow_redirects: bool,
}

async fn read_body(resp: &mut worker::Response, capped: bool) -> Result<Vec<u8>, FetchError> {
    if !capped {
        return resp.bytes().await.map_err(|_| FetchError::Network);
    }
    let mut stream = resp.stream().map_err(|_| FetchError::Network)?;
    let mut body = DocumentBody::default();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| FetchError::Network)?;
        body.push(&chunk).map_err(|_| FetchError::TooLarge)?;
    }
    Ok(body.into_bytes())
}

/// Sends one request and reads its answer, within the timeout.
pub async fn send(o: Outbound<'_>) -> Result<Fetched, FetchError> {
    count_subrequest();
    let headers = Headers::new();
    for (k, v) in &o.headers {
        headers.set(k, v).map_err(|_| FetchError::Network)?;
    }
    let mut init = RequestInit::new();
    let redirect = if o.follow_redirects {
        RequestRedirect::Follow
    } else {
        RequestRedirect::Manual
    };
    init.with_method(o.method.clone())
        .with_headers(headers)
        .with_redirect(redirect);
    if let Some(b) = &o.body {
        init.with_body(Some(b.as_str().into()));
    }
    let req = Request::new_with_init(o.url, &init).map_err(|_| FetchError::Network)?;
    let controller = AbortController::default();
    let signal = controller.signal();
    let capped = o.capped;
    let work = async move {
        let mut resp = Fetch::Request(req)
            .send_with_signal(&signal)
            .await
            .map_err(|_| FetchError::Network)?;
        let status = resp.status_code();
        let headers: Vec<(String, String)> = resp.headers().entries().collect();
        let body = read_body(&mut resp, capped).await?;
        Ok(Fetched {
            status,
            headers,
            body,
        })
    };
    let timer = Delay::from(Duration::from_millis(u64::from(o.timeout_ms)));
    match select(pin!(work), pin!(timer)).await {
        Either::Left((r, _)) => r,
        Either::Right(_) => {
            controller.abort();
            Err(FetchError::Timeout)
        }
    }
}

/// kb-storage-github's transport on Workers fetch. Never follows a
/// redirect, so the token never goes to another host.
pub struct GitHubTransport {
    /// https://api.github.com, or the local simulator.
    pub base: String,
}

impl Transport for GitHubTransport {
    async fn send(&self, r: GRequest) -> Result<GResponse, TransportError> {
        let method = match r.method {
            GMethod::Get => Method::Get,
            GMethod::Post => Method::Post,
            GMethod::Patch => Method::Patch,
        };
        let url = format!("{}{}", self.base, r.path);
        let headers: Vec<(&str, String)> = r
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let got = send(Outbound {
            url: &url,
            method,
            headers,
            body: r.body.clone(),
            timeout_ms: GITHUB_FETCH_TIMEOUT_MS,
            capped: false,
            follow_redirects: false,
        })
        .await
        .map_err(|_| TransportError)?;
        let body = String::from_utf8(got.body).map_err(|_| TransportError)?;
        Ok(GResponse {
            status: got.status,
            headers: got.headers,
            body,
        })
    }
}

/// Fetches metadata documents within the limits of `kb_platform_cloudflare::cimd`,
/// and remembers failures in the login store.
pub struct CimdFetcher {
    pub map: Option<(String, String)>,
    pub store: DoCaller,
}

async fn fetch_document(url: &str, map: Option<&(String, String)>) -> Result<Vec<u8>, String> {
    let target = cimd::target(url, map).map_err(|_| "the document URL is refused".to_owned())?;
    let timeout_ms = if cfg!(feature = "break_cimd_timeout") {
        600_000
    } else {
        CIMD_FETCH_TIMEOUT_MS
    };
    let got = send(Outbound {
        url: &target,
        method: Method::Get,
        headers: vec![("Accept", "application/json".to_owned())],
        body: None,
        timeout_ms,
        capped: true,
        follow_redirects: cfg!(feature = "break_cimd_redirect"),
    })
    .await
    .map_err(|e| format!("the document fetch failed: {e:?}"))?;
    if got.status != 200 {
        return Err("the document answer was not 200".to_owned());
    }
    let content_type = got
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.as_str());
    if !cimd::content_type_ok(content_type) && !cfg!(feature = "break_cimd_content_type") {
        return Err("the document is not JSON".to_owned());
    }
    parse_document(url, &got.body).map_err(|e| e.0)?;
    Ok(got.body)
}

#[async_trait]
impl Documents for CimdFetcher {
    async fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let now = Utc::now();
        let recent = Op::CimdRecentFailure {
            url: url.to_owned(),
            at: now,
            within_seconds: CIMD_FAILURE_TTL_SECONDS,
        };
        if let Reply::Flag { yes: true } = self.store.call(recent).await? {
            return Err("the document failed a few minutes ago".to_owned());
        }
        let map = self.map.clone();
        let owned = url.to_owned();
        let result =
            SendFuture::new(async move { fetch_document(&owned, map.as_ref()).await }).await;
        if result.is_err() && !cfg!(feature = "break_cimd_failure_cache") {
            self.store
                .call(Op::CimdFailed {
                    url: url.to_owned(),
                    at: now,
                })
                .await?;
        }
        result
    }
}
