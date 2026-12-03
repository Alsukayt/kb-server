//! Limits on fetching a Client ID Metadata Document.
//!
//! Anyone can start an authorization with any URL as its client_id, so the
//! fetch is an outbound request a stranger chooses. The Worker:
//!
//! - fetches https URLs only, on port 443, with a host name that is not an
//!   IP literal and not a local or private name (localhost, *.localhost,
//!   *.local, *.internal, *.lan, *.home.arpa, a name with no dot), after
//!   one trailing dot is taken off (`localhost.` is `localhost`) and
//!   refusing a name that still ends in a dot;
//! - never follows a redirect;
//! - stops reading at the crate's cap of 5 KiB instead of reading the whole
//!   body first;
//! - gives up after a timeout;
//! - accepts only a JSON content type;
//! - remembers a failure in the login store for five minutes, so the same
//!   URL is not fetched again on every request (the crate's own memory of
//!   failures lasts one request on Workers). A URL refused by the checks
//!   above is not fetched and not remembered: refusing it costs nothing,
//!   and remembering it would let an anonymous loop write to the store.
//!
//! Known limit: a public name that resolves to a private address is not
//! caught here, since a Worker cannot resolve names itself. Cloudflare's
//! fetch does not reach private networks from a Worker.
//!
//! Under `wrangler dev`, a local only switch maps one https origin to a
//! local http server, since there is no TLS locally.

use crate::limits::CIMD_FAILURE_TTL_SECONDS;
use crate::login_store::{Op, OpCaller, Reply};
use chrono::{DateTime, Utc};
use oauth_provider::clients::MAX_DOCUMENT_BYTES;
use std::future::Future;
use url::{Host, Url};

/// Why a document URL is not fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not https, or not a URL.
    NotHttps,
    /// An IP address instead of a name.
    IpLiteral,
    /// A local or private name, or a port other than 443.
    PrivateHost,
}

/// Host suffixes that name a local or private network.
const PRIVATE_SUFFIXES: [&str; 6] = [
    ".localhost",
    ".local",
    ".internal",
    ".lan",
    ".home.arpa",
    ".intranet",
];

/// The URL to fetch for a document URL. With the local map, the mapped
/// origin is replaced by the local server's address.
pub fn target(url: &str, local_map: Option<&(String, String)>) -> Result<String, Refused> {
    let Ok(u) = Url::parse(url) else {
        return Err(Refused::NotHttps);
    };
    if u.scheme() != "https" && !cfg!(feature = "break_cimd_https") {
        return Err(Refused::NotHttps);
    }
    match u.host() {
        Some(Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            // A name with a trailing dot is the same name to DNS.
            let keep_dot = cfg!(feature = "break_cimd_trailing_dot");
            let name = if keep_dot {
                d.as_str()
            } else {
                d.strip_suffix('.').unwrap_or(&d)
            };
            let private = name == "localhost"
                || name.is_empty()
                || (name.ends_with('.') && !keep_dot)
                || !name.contains('.')
                || PRIVATE_SUFFIXES.iter().any(|s| name.ends_with(s));
            if private && !cfg!(feature = "break_cimd_private_host") {
                return Err(Refused::PrivateHost);
            }
        }
        Some(Host::Ipv4(_) | Host::Ipv6(_)) if !cfg!(feature = "break_cimd_ip_literal") => {
            return Err(Refused::IpLiteral);
        }
        Some(_) => {}
        None => return Err(Refused::NotHttps),
    }
    if u.port().is_some_and(|p| p != 443) && !cfg!(feature = "break_cimd_private_host") {
        return Err(Refused::PrivateHost);
    }
    if let Some((from, to)) = local_map {
        let same_origin = u.origin().ascii_serialization() == *from;
        let by_prefix = cfg!(feature = "break_cimd_local_map") && url.starts_with(from.as_str());
        if same_origin || by_prefix {
            let rest = &url[u.origin().ascii_serialization().len()..];
            return Ok(format!("{to}{rest}"));
        }
    }
    Ok(url.to_owned())
}

/// Gets a document within the limits above and remembers a failed fetch
/// in the login store, so the same URL is not fetched again within
/// [`CIMD_FAILURE_TTL_SECONDS`]. A URL that [`target`] refuses is refused
/// before the store is asked anything, and nothing is written for it.
/// `fetch` gets the URL to fetch (after the local map) and does the
/// request itself.
pub async fn fetch_remembered<C, F, Fut>(
    store: &C,
    url: &str,
    local_map: Option<&(String, String)>,
    at: DateTime<Utc>,
    fetch: F,
) -> Result<Vec<u8>, String>
where
    C: OpCaller,
    F: FnOnce(String) -> Fut + Send,
    Fut: Future<Output = Result<Vec<u8>, String>> + Send,
{
    let to = match target(url, local_map) {
        Ok(t) => t,
        Err(_) => {
            if cfg!(feature = "break_cimd_refused_record") {
                store
                    .call(Op::CimdFailed {
                        url: url.to_owned(),
                        at,
                    })
                    .await?;
            }
            return Err("the document URL is refused".to_owned());
        }
    };
    let recent = Op::CimdRecentFailure {
        url: url.to_owned(),
        at,
        within_seconds: CIMD_FAILURE_TTL_SECONDS,
    };
    if let Reply::Flag { yes: true } = store.call(recent).await? {
        return Err("the document failed a few minutes ago".to_owned());
    }
    let result = fetch(to).await;
    if result.is_err() {
        store
            .call(Op::CimdFailed {
                url: url.to_owned(),
                at,
            })
            .await?;
    }
    result
}

/// True when a response's content type is JSON.
pub fn content_type_ok(content_type: Option<&str>) -> bool {
    if cfg!(feature = "break_cimd_content_type") {
        return true;
    }
    content_type.is_some_and(|v| {
        let mime = v
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        mime == "application/json"
    })
}

/// A document body read chunk by chunk, refused as soon as it passes the
/// crate's cap.
#[derive(Debug, Default)]
pub struct DocumentBody(Vec<u8>);

/// The body passed the cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLarge;

impl DocumentBody {
    /// Adds a chunk; stop reading on an error.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), TooLarge> {
        if self.0.len() + chunk.len() > MAX_DOCUMENT_BYTES && !cfg!(feature = "break_cimd_size_cap")
        {
            return Err(TooLarge);
        }
        self.0.extend_from_slice(chunk);
        Ok(())
    }

    /// The bytes read.
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cimd_url_must_be_https() {
        assert_eq!(
            target("http://client.example.test/c.json", None),
            Err(Refused::NotHttps)
        );
        assert_eq!(target("not a url", None), Err(Refused::NotHttps));
        assert_eq!(
            target("https://client.example.test/c.json", None).as_deref(),
            Ok("https://client.example.test/c.json")
        );
    }

    #[test]
    fn cimd_url_refuses_ip_literals() {
        for u in [
            "https://127.0.0.1/c.json",
            "https://10.0.0.8/c.json",
            "https://[::1]/c.json",
            "https://93.184.216.34/c.json",
        ] {
            assert_eq!(target(u, None), Err(Refused::IpLiteral), "{u}");
        }
    }

    #[test]
    fn cimd_url_refuses_private_hosts() {
        for u in [
            "https://localhost/c.json",
            "https://printer.local/c.json",
            "https://db.internal/c.json",
            "https://x.localhost/c.json",
            "https://router.home.arpa/c.json",
            "https://intranet/c.json",
            "https://client.example.test:8443/c.json",
            "https://localhost./c.json",
            "https://printer.local./c.json",
            "https://intranet./c.json",
            "https://x.localhost./c.json",
            "https://localhost../c.json",
        ] {
            assert_eq!(target(u, None), Err(Refused::PrivateHost), "{u}");
        }
    }

    #[test]
    fn cimd_local_map_takes_one_origin_only() {
        let map = (
            "https://client.kb-local.test".to_owned(),
            "http://127.0.0.1:8790".to_owned(),
        );
        assert_eq!(
            target("https://client.kb-local.test/oauth/client.json", Some(&map)).as_deref(),
            Ok("http://127.0.0.1:8790/oauth/client.json")
        );
        assert_eq!(
            target(
                "https://client.kb-local.test.evil.example/c.json",
                Some(&map)
            )
            .as_deref(),
            Ok("https://client.kb-local.test.evil.example/c.json")
        );
    }

    #[test]
    fn cimd_content_type_must_be_json() {
        assert!(content_type_ok(Some("application/json")));
        assert!(content_type_ok(Some("application/json; charset=utf-8")));
        for bad in [
            Some("text/html"),
            Some("text/plain"),
            Some("application/jsonp"),
            None,
        ] {
            assert!(!content_type_ok(bad), "{bad:?}");
        }
    }

    use crate::login_store::LocalCaller;
    use std::sync::atomic::{AtomicU32, Ordering};

    async fn recently_failed(store: &LocalCaller, url: &str, at: DateTime<Utc>) -> bool {
        let op = Op::CimdRecentFailure {
            url: url.to_owned(),
            at,
            within_seconds: CIMD_FAILURE_TTL_SECONDS,
        };
        store.call(op).await.unwrap() == Reply::Flag { yes: true }
    }

    /// A URL the target check refuses is never fetched and leaves nothing
    /// in the login store: an anonymous loop of refused URLs writes nothing.
    #[tokio::test]
    async fn refused_document_url_leaves_no_failure_record() {
        let store = LocalCaller::default();
        let now = Utc::now();
        let fetched = AtomicU32::new(0);
        for url in [
            "https://intranet/c.json",
            "http://client.example.test/c.json",
            "https://127.0.0.1/c.json",
        ] {
            let got = fetch_remembered(&store, url, None, now, |_| async {
                fetched.fetch_add(1, Ordering::SeqCst);
                Ok(vec![])
            })
            .await;
            assert!(got.is_err(), "{url}");
            assert!(!recently_failed(&store, url, now).await, "{url} recorded");
        }
        assert_eq!(fetched.load(Ordering::SeqCst), 0);
    }

    /// A failed fetch of an allowed URL is remembered and not repeated
    /// within the retry window.
    #[tokio::test]
    async fn failed_document_fetch_is_remembered() {
        let store = LocalCaller::default();
        let now = Utc::now();
        let url = "https://client.example.test/c.json";
        let fetched = AtomicU32::new(0);
        let fail = |_t: String| async {
            fetched.fetch_add(1, Ordering::SeqCst);
            Err::<Vec<u8>, String>("down".to_owned())
        };
        assert!(
            fetch_remembered(&store, url, None, now, fail)
                .await
                .is_err()
        );
        assert!(recently_failed(&store, url, now).await);
        let again = fetch_remembered(&store, url, None, now, |_t: String| async {
            fetched.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        })
        .await;
        assert!(again.is_err());
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cimd_body_stops_at_the_cap() {
        let mut b = DocumentBody::default();
        assert!(b.push(&vec![b'x'; MAX_DOCUMENT_BYTES]).is_ok());
        assert_eq!(b.push(b"y"), Err(TooLarge));
        let mut b = DocumentBody::default();
        assert_eq!(b.push(&vec![b'x'; MAX_DOCUMENT_BYTES + 1]), Err(TooLarge));
    }
}
