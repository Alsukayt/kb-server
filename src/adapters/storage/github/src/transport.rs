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
}
