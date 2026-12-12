//! The HTTP transport the adapter sends its requests through.
//!
//! This crate owns the trait and never sends a request itself, so it needs
//! no HTTP library. The platform adapter implements [`Transport`] with its
//! own fetch (Workers fetch on Cloudflare). Tests implement it with a
//! simulated Git Data API.
//!
//! Neither [`Request`] nor [`Response`] prints a header value or a body in
//! its `Debug` output: the request headers hold the token and the bodies
//! hold note content.

use std::fmt;

/// The base URL every request path is joined to.
pub const API_BASE: &str = "https://api.github.com";

/// An HTTP method the adapter uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// PATCH.
    Patch,
}

impl Method {
    /// The method as it goes on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Patch => "PATCH",
        }
    }
}

/// One request to the GitHub REST API.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The path from the API root, starting with a slash, for example
    /// `/repos/<owner>/<repo>/git/ref/heads/main`. It may end in a query
    /// string. Never log it with that query string.
    pub path: String,
    /// Header names and values. The values include the token.
    pub headers: Vec<(String, String)>,
    /// A JSON body, for POST and PATCH.
    pub body: Option<String>,
}

impl Request {
    /// The full URL: [`API_BASE`] followed by the path.
    pub fn url(&self) -> String {
        format!("{API_BASE}{}", self.path)
    }

    /// The value of a header, the name compared without case.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Request");
        d.field("method", &self.method)
            .field("path", &self.path.split('?').next().unwrap_or(""));
        if cfg!(feature = "break_github_debug_redaction") {
            d.field("headers", &self.headers).field("body", &self.body);
        } else {
            let names: Vec<&str> = self.headers.iter().map(|(n, _)| n.as_str()).collect();
            d.field("headers", &names)
                .field("body_bytes", &self.body.as_ref().map(String::len));
        }
        d.finish()
    }
}

/// One answer from the GitHub REST API.
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    /// The HTTP status code.
    pub status: u16,
    /// Header names and values.
    pub headers: Vec<(String, String)>,
    /// The body as text.
    pub body: String,
}

impl Response {
    /// The value of a header, the name compared without case.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Response");
        d.field("status", &self.status);
        if cfg!(feature = "break_github_debug_redaction") {
            d.field("body", &self.body);
        } else {
            let names: Vec<&str> = self.headers.iter().map(|(n, _)| n.as_str()).collect();
            d.field("headers", &names)
                .field("body_bytes", &self.body.len());
        }
        d.finish()
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The request did not complete: no answer came back. It carries no
/// detail, so nothing from the platform's error can leak through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransportError;

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the request did not complete")
    }
}

impl std::error::Error for TransportError {}

/// The start of every archive link the adapter follows: GitHub's download
/// host. A link anywhere else is refused before it is fetched.
pub const DOWNLOAD_BASE: &str = "https://codeload.github.com/";

/// One download of a binary body from an absolute URL, the second request
/// of an archive read. It never carries the repository token: the link
/// itself grants the access, for a few minutes.
#[derive(Clone, PartialEq, Eq)]
pub struct Download {
    /// The absolute URL, as GitHub's redirect gave it. It holds a
    /// temporary token in its query string: never log it.
    pub url: String,
    /// Header names and values.
    pub headers: Vec<(String, String)>,
    /// The most bytes of body to read: the packed archive limit. A
    /// transport refuses a larger Content-Length before reading and stops
    /// reading at this many bytes ([`CappedBody`]).
    pub max_bytes: u64,
}

impl Download {
    /// The value of a header, the name compared without case.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

impl fmt::Debug for Download {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(n, _)| n.as_str()).collect();
        f.debug_struct("Download")
            .field("url", &self.url.split('?').next().unwrap_or(""))
            .field("headers", &names)
            .finish()
    }
}

/// The answer to a [`Download`]: the status and the body as bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Downloaded {
    /// The HTTP status code.
    pub status: u16,
    /// The body.
    pub body: Vec<u8>,
    /// The body passed [`Download::max_bytes`]: it was not read whole.
    pub over_cap: bool,
}

impl fmt::Debug for Downloaded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Downloaded")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// A download body read within a byte cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverCap;

/// A download body read chunk by chunk, never past its cap.
pub struct CappedBody {
    max: u64,
    bytes: Vec<u8>,
}

impl CappedBody {
    /// Starts a body of at most `max` bytes. `content_length` is the
    /// header's value, when the answer had one.
    pub fn new(max: u64, content_length: Option<&str>) -> Result<Self, OverCap> {
        let declared = content_length.and_then(|v| v.trim().parse::<u64>().ok());
        if declared.is_some_and(|n| n > max) && !cfg!(feature = "break_github_download_cap") {
            return Err(OverCap);
        }
        Ok(Self {
            max,
            bytes: Vec::new(),
        })
    }

    /// Adds a chunk. On an error, stop reading.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), OverCap> {
        let over = self.bytes.len() as u64 + chunk.len() as u64 > self.max;
        if over && !cfg!(feature = "break_github_download_cap") {
            return Err(OverCap);
        }
        self.bytes.extend_from_slice(chunk);
        Ok(())
    }

    /// The bytes read so far.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// True when nothing was read.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The bytes read.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// The headers a download is sent with: those of `headers` without any
/// Authorization header, whatever its case.
pub fn download_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(k, _)| {
            !k.eq_ignore_ascii_case("authorization") || cfg!(feature = "break_github_download_auth")
        })
        .cloned()
        .collect()
}

/// Sends one request and returns the answer, whatever its status.
///
/// The future has no `Send` bound, because futures on Cloudflare Workers
/// are not `Send`. An implementation must not follow redirects to another
/// host with the Authorization header, and must not log the request.
#[allow(async_fn_in_trait)]
pub trait Transport {
    /// Sends `request`. Any status is an answer; only a request that got no
    /// answer at all is a [`TransportError`].
    async fn send(&self, request: Request) -> Result<Response, TransportError>;

    /// Fetches `download` and returns its status and body as bytes. It
    /// never follows a redirect and never adds the Authorization header.
    /// The default has no downloads: an archive read then fails as a
    /// request that did not complete.
    async fn download(&self, download: Download) -> Result<Downloaded, TransportError> {
        let _ = download;
        Err(TransportError)
    }
}
