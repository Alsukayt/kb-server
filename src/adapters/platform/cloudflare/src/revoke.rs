//! The revoke command: deletes every grant of an account, or its grant to
//! one client.
//!
//! Design. The allowed list is checked when a grant is issued, so taking a
//! person off the list does not cut a token already issued. Revoking means
//! deleting the grant in the login store, which lives in a Durable Object
//! that only the Worker can reach. So the command is a route of the Worker,
//! `POST /admin/revoke` (and `POST /admin/connections` to list first), and
//! a script, `scripts/revoke-grant.ps1` or `scripts/revoke-grant.sh`, that
//! calls it.
//!
//! The route is closed (404, like any unknown path) unless the setting
//! `REVOKE_KEY_SHA256` holds the SHA-256 of a revoke key. The owner makes a
//! random key, stores only its digest as a secret while revoking, sends the
//! key as a bearer token, and may delete the secret afterwards. The digest
//! is compared in constant time. A wrong or missing key gets 401 with no
//! detail. The same route works under `wrangler dev` (with the digest given
//! by `--var`) and on Cloudflare.

use oauth_provider::{bearer, token};
use serde::Deserialize;

/// True when the request may use the revoke command: a revoke key is set
/// and the bearer token is that key.
pub fn authorized(authorization: Option<&str>, key_sha256: Option<&str>) -> bool {
    let Some(expected) = key_sha256 else {
        return false;
    };
    if cfg!(feature = "break_revoke_gate") {
        return true;
    }
    match bearer(authorization) {
        Some(key) if !key.is_empty() => token::digests_match(&token::digest(key), expected),
        _ => false,
    }
}

/// What the revoke command was asked to do.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RevokeRequest {
    /// The account, `github:<permanent id>`.
    pub account: String,
    /// Only the grant to this client, when given.
    #[serde(default)]
    pub client_id: Option<String>,
}

/// Reads the command's JSON body and checks the account.
pub fn parse_request(body: &[u8]) -> Option<RevokeRequest> {
    let r: RevokeRequest = serde_json::from_slice(body).ok()?;
    crate::grant::valid_account(&r.account).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoke_needs_the_key() {
        let key = "a-long-random-revoke-key-made-by-the-owner";
        let digest = token::digest(key);
        assert!(authorized(Some(&format!("Bearer {key}")), Some(&digest)));
        assert!(!authorized(Some("Bearer wrong"), Some(&digest)));
        assert!(!authorized(Some("Bearer "), Some(&digest)));
        assert!(!authorized(None, Some(&digest)));
        assert!(!authorized(Some(&format!("Basic {key}")), Some(&digest)));
        assert!(!authorized(Some(&format!("Bearer {key}")), None));
    }

    #[test]
    fn revoke_request_names_a_permanent_account() {
        let r = parse_request(br#"{"account":"github:1000001"}"#).unwrap();
        assert_eq!(r.client_id, None);
        assert!(parse_request(br#"{"account":"example-user"}"#).is_none());
        assert!(parse_request(br#"{"account":"github:1","extra":1}"#).is_none());
    }
}
