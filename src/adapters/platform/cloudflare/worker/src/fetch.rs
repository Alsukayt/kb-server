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
use kb_platform_cloudflare::limits::{CIMD_FETCH_TIMEOUT_MS, GITHUB_FETCH_TIMEOUT_MS};
use kb_storage_github::{
    CappedBody, DOWNLOAD_BASE, Download, Downloaded, Method as GMethod, Request as GRequest,
    Response as GResponse, Transport, TransportError, download_headers,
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
    /// How much of the body to read.
    pub cap: Cap,
    pub follow_redirects: bool,
}

/// How much of a body [`send`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    /// All of it (GitHub API answers, bounded by the adapter's own checks).
    None,
    /// The metadata document cap.
    Document,
    /// At most this many bytes: refused early on a larger Content-Length,
    /// and the stream stops at the cap.
    Bytes(u64),
}

async fn read_body(
    resp: &mut worker::Response,
    headers: &[(String, String)],
    cap: Cap,
) -> Result<Vec<u8>, FetchError> {
    match cap {
        Cap::None => resp.bytes().await.map_err(|_| FetchError::Network),
        Cap::Document => {
            let mut stream = resp.stream().map_err(|_| FetchError::Network)?;
            let mut body = DocumentBody::default();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| FetchError::Network)?;
                body.push(&chunk).map_err(|_| FetchError::TooLarge)?;
            }
            Ok(body.into_bytes())
        }
        Cap::Bytes(max) => {
            let length = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map(|(_, v)| v.as_str());
            let mut body = CappedBody::new(max, length).map_err(|_| FetchError::TooLarge)?;
            let mut stream = resp.stream().map_err(|_| FetchError::Network)?;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| FetchError::Network)?;
                body.push(&chunk).map_err(|_| FetchError::TooLarge)?;
            }
            Ok(body.into_bytes())
        }
    }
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
    let cap = o.cap;
    let work = async move {
        let mut resp = Fetch::Request(req)
            .send_with_signal(&signal)
            .await
            .map_err(|_| FetchError::Network)?;
        let status = resp.status_code();
        let headers: Vec<(String, String)> = resp.headers().entries().collect();
        let body = read_body(&mut resp, &headers, cap).await?;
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
    /// What GitHub's download host maps to: set on a local run only
    /// (`kb_platform_cloudflare::github::download_map`).
    pub download_map: Option<String>,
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
            cap: Cap::None,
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

    /// The second request of an archive read: the link GitHub's redirect
    /// gave, fetched without the Authorization header (dropped here even
    /// if a caller set it) and without following a redirect. The body is
    /// read within `max_bytes`: a larger Content-Length is refused before
    /// reading, and the stream stops at the cap. On a local run only, the
    /// download host maps to the simulator.
    async fn download(&self, d: Download) -> Result<Downloaded, TransportError> {
        let url = match &self.download_map {
            Some(to) => d.url.replacen(DOWNLOAD_BASE, to, 1),
            None => d.url.clone(),
        };
        let kept = download_headers(&d.headers);
        let headers: Vec<(&str, String)> =
            kept.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        let got = send(Outbound {
            url: &url,
            method: Method::Get,
            headers,
            body: None,
            timeout_ms: GITHUB_FETCH_TIMEOUT_MS,
            cap: Cap::Bytes(d.max_bytes),
            follow_redirects: false,
        })
        .await;
        match got {
            Ok(got) => Ok(Downloaded {
                status: got.status,
                body: got.body,
                over_cap: false,
            }),
            Err(FetchError::TooLarge) => Ok(Downloaded {
                status: 200,
                body: Vec::new(),
                over_cap: true,
            }),
            Err(_) => Err(TransportError),
        }
    }
}

/// Fetches metadata documents within the limits of `kb_platform_cloudflare::cimd`,
/// and remembers failures in the login store (`cimd::fetch_remembered`).
pub struct CimdFetcher {
    pub map: Option<(String, String)>,
    pub store: DoCaller,
}

/// Fetches the document of `url` from `target`, the URL `cimd::target`
/// gave for it.
async fn fetch_document(url: &str, target: &str) -> Result<Vec<u8>, String> {
    let timeout_ms = if cfg!(feature = "break_cimd_timeout") {
        600_000
    } else {
        CIMD_FETCH_TIMEOUT_MS
    };
    let got = send(Outbound {
        url: target,
        method: Method::Get,
        headers: vec![("Accept", "application/json".to_owned())],
        body: None,
        timeout_ms,
        cap: Cap::Document,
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
        let owned = url.to_owned();
        let fetch = move |target: String| {
            SendFuture::new(async move { fetch_document(&owned, &target).await })
        };
        cimd::fetch_remembered(&self.store, url, self.map.as_ref(), Utc::now(), fetch).await
    }
}
