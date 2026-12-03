//! The MCP side of a request: who the caller is, the session id, and the
//! request body cap.
//!
//! The MCP endpoint is stateless (one JSON answer per POST), so nothing is
//! stored between requests. The client's name arrives only once, in the
//! `clientInfo` of `initialize`. The server answers `initialize` with an
//! `Mcp-Session-Id` that carries a random session part and the client name
//! as hex, and the client sends it back on every later request (MCP
//! transport specification). The client could change it, but the name is
//! the client's own claim anyway, and the token decides what it may do.
//!
//! The caller of a tool call is the grant's folder and scope, the client
//! name and the session. A name or session that breaks the rules of the
//! commit message is recorded as `unknown` (inbox 006, item 17).

use crate::grant::Grant;
use crate::limits::MAX_BODY_BYTES;
use kb_core::commit::check_context;
use kb_core::{Caller, CallerRefused, ContextField};

/// What a client or session that cannot be recorded becomes.
pub const UNKNOWN: &str = "unknown";

/// The version tag at the start of every session id.
const SESSION_TAG: &str = "kb1";
/// Characters of the random session part.
pub const SESSION_RANDOM_CHARS: usize = 24;
/// The most bytes of a client name kept in a session id.
const MAX_NAME_BYTES: usize = 200;

/// True when `value` may go into a commit message as the client.
fn recordable_client(value: &str) -> bool {
    check_context(ContextField::Client, value).is_ok()
}

/// True when `value` may go into a commit message as the session.
fn recordable_session(value: &str) -> bool {
    check_context(ContextField::Session, value).is_ok()
}

/// The client name to record for a `clientInfo.name`, or `unknown`.
pub fn client_name(raw: Option<&str>) -> String {
    match raw.map(str::trim) {
        Some(n) if cfg!(feature = "break_mcp_client_name") => n.to_owned(),
        Some(n) if n.len() <= MAX_NAME_BYTES && recordable_client(n) => n.to_owned(),
        _ => UNKNOWN.to_owned(),
    }
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    if !s.len().is_multiple_of(2) || s.len() > MAX_NAME_BYTES * 2 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// A new session id for a client name. `random` is the random part, made
/// by the caller (24 letters and digits).
pub fn new_session_id(random: &str, client: &str) -> String {
    format!("{SESSION_TAG}.{random}.{}", hex(client))
}

/// The session and client name from an `Mcp-Session-Id` header.
/// `(unknown, unknown)` when it is missing or does not parse.
pub fn session_from_header(header: Option<&str>) -> (String, String) {
    let unknown = || (UNKNOWN.to_owned(), UNKNOWN.to_owned());
    let Some(h) = header else { return unknown() };
    let mut parts = h.trim().splitn(3, '.');
    let (Some(tag), Some(random), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
        return unknown();
    };
    let random_ok =
        random.len() == SESSION_RANDOM_CHARS && random.bytes().all(|b| b.is_ascii_alphanumeric());
    if tag != SESSION_TAG || (!random_ok && !cfg!(feature = "break_mcp_session")) {
        return unknown();
    }
    let client = client_name(unhex(name).as_deref());
    let session = if recordable_session(random) {
        random.to_owned()
    } else {
        UNKNOWN.to_owned()
    };
    (session, client)
}

/// The caller of a tool call.
pub fn caller(grant: &Grant, session: &str, client: &str) -> Result<Caller, CallerRefused> {
    let client = client_name(Some(client));
    let session = if recordable_session(session) {
        session
    } else {
        UNKNOWN
    };
    Caller::new(&grant.folder, grant.scope, &client, session)
}

/// Why a body was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLarge;

/// Checks a declared `Content-Length` against the cap, before reading.
pub fn check_length(content_length: Option<&str>) -> Result<(), TooLarge> {
    match content_length.and_then(|v| v.trim().parse::<u64>().ok()) {
        Some(n) if n > MAX_BODY_BYTES as u64 && !cfg!(feature = "break_body_cap") => Err(TooLarge),
        _ => Ok(()),
    }
}

/// Collects a body chunk by chunk and stops at the cap, so a body that
/// declares no length, or a wrong one, is never read past it.
#[derive(Debug, Default)]
pub struct CappedBody {
    bytes: Vec<u8>,
    cap: usize,
}

impl CappedBody {
    /// A collector with a cap in bytes.
    pub fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::new(),
            cap,
        }
    }

    /// Adds a chunk. Refused, and nothing more should be read, once the
    /// total passes the cap.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), TooLarge> {
        if self.bytes.len() + chunk.len() > self.cap && !cfg!(feature = "break_body_cap") {
            return Err(TooLarge);
        }
        self.bytes.extend_from_slice(chunk);
        Ok(())
    }

    /// The body.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::Scope;

    #[test]
    fn client_name_maps_to_unknown() {
        assert_eq!(client_name(Some("Example Client")), "Example Client");
        assert_eq!(client_name(Some("  padded  ")), "padded");
        for bad in [
            "",
            "   ",
            "two\nlines",
            "bidi\u{202e}name",
            "zero\u{200b}width",
            "tab\there",
        ] {
            assert_eq!(client_name(Some(bad)), UNKNOWN, "{bad:?}");
        }
        assert_eq!(client_name(Some(&"x".repeat(201))), UNKNOWN);
        assert_eq!(client_name(None), UNKNOWN);
    }

    #[test]
    fn session_id_round_trips() {
        let random = "abcdefghijklmnopqrstuvwx";
        let id = new_session_id(random, "Example Client");
        assert!(id.bytes().all(|b| b.is_ascii_graphic()), "{id}");
        assert_eq!(
            session_from_header(Some(&id)),
            (random.to_owned(), "Example Client".to_owned())
        );
    }

    #[test]
    fn session_header_must_parse() {
        let u = (UNKNOWN.to_owned(), UNKNOWN.to_owned());
        for bad in [
            "",
            "kb1",
            "kb1.short.00",
            "kb2.abcdefghijklmnopqrstuvwx.41",
            "kb1.abcdefghijklmnopqrstu-x.41",
        ] {
            assert_eq!(session_from_header(Some(bad)), u, "{bad}");
        }
        assert_eq!(session_from_header(None), u);
        let forged = new_session_id("abcdefghijklmnopqrstuvwx", "two\nlines");
        assert_eq!(session_from_header(Some(&forged)).1, UNKNOWN);
        let odd = "kb1.abcdefghijklmnopqrstuvwx.4";
        assert_eq!(session_from_header(Some(odd)).1, UNKNOWN);
    }

    #[test]
    fn caller_comes_from_grant_and_session() {
        let g = Grant {
            account: "github:1".into(),
            folder: "sample-user".into(),
            scope: Scope::Read,
        };
        let c = caller(&g, "abcdefghijklmnopqrstuvwx", "Example Client").unwrap();
        assert_eq!(
            (c.folder(), c.scope(), c.client()),
            ("sample-user", Scope::Read, "Example Client")
        );
        let c = caller(&g, "bad\nsession", "bad\nclient").unwrap();
        assert_eq!((c.client(), c.session()), (UNKNOWN, UNKNOWN));
    }

    #[test]
    fn body_cap_refuses_over_limit() {
        assert!(check_length(Some(&MAX_BODY_BYTES.to_string())).is_ok());
        assert_eq!(
            check_length(Some(&(MAX_BODY_BYTES + 1).to_string())),
            Err(TooLarge)
        );
        assert!(check_length(None).is_ok());
        let mut b = CappedBody::new(10);
        assert!(b.push(b"12345").is_ok());
        assert!(b.push(b"67890").is_ok());
        assert_eq!(b.push(b"x"), Err(TooLarge));
        assert_eq!(CappedBody::new(4).push(b"12345"), Err(TooLarge));
    }
}
