//! The oauth-provider setup, built from the settings.
//!
//! - One resource: `<BASE_URL>/mcp`. A token for anything else is refused
//!   at /authorize, at /token and at the MCP endpoint (RFC 8707).
//! - PKCE S256 only: the crate advertises and accepts nothing else.
//! - Client ID Metadata Documents on; dynamic client registration off
//!   unless `DYNAMIC_REGISTRATION` is `on` (the MCP specification of 28 July
//!   2026 deprecates it).
//! - Clients ask for the scope `mcp`. The grant's scope, `read` or `write`,
//!   is the person's choice on the consent page, stored with the code (see
//!   [`crate::grant`]).
//! - Token prefixes of this template, so a secret scanner can match them.

use crate::grant::Grant;
use crate::settings::Settings;
use oauth_provider::token::Prefixes;
use oauth_provider::{Config, ConfigError, Documents, Provider, Refusal, Storage, bearer};

/// The server's name on the consent page and in the metadata. Invented.
pub const SERVICE_NAME: &str = "kb-template";

/// The scope clients ask for.
pub const CLIENT_SCOPE: &str = "mcp";

/// The token prefixes. Invented.
pub fn prefixes() -> Prefixes {
    Prefixes {
        access: "kbat_".into(),
        refresh: "kbrt_".into(),
        client_secret: "kbcs_".into(),
    }
}

/// The crate's configuration for these settings.
pub fn config(s: &Settings) -> Config {
    let mut c = Config::new(
        &s.base_url,
        &format!("{}/authorize", s.base_url),
        &s.mcp_resource(),
    )
    .with_scopes(&[CLIENT_SCOPE])
    .with_prefixes(prefixes())
    .with_service_name(SERVICE_NAME);
    if cfg!(feature = "break_provider_resources") {
        c = c.with_resource("https://evil.example/mcp");
    }
    let registration = s.dynamic_registration || cfg!(feature = "break_provider_registration");
    if !registration {
        c = c.without_dynamic_registration();
    }
    c
}

/// The provider for these settings, storage and document fetcher.
pub fn provider<S: Storage>(
    s: &Settings,
    storage: S,
    documents: impl Documents,
) -> Result<Provider<S>, ConfigError> {
    Ok(Provider::new(config(s), storage)?.with_documents(documents))
}

/// The status and `WWW-Authenticate` value for a refused bearer token at
/// the MCP endpoint: 401 pointing at the resource metadata (RFC 9728), or
/// 503 when the token could not be checked.
pub fn unauthorized<S: Storage>(
    p: &Provider<S>,
    resource: &str,
    r: &Refusal,
) -> (u16, Option<String>) {
    let status = if matches!(r, Refusal::Unavailable(_)) {
        503
    } else {
        401
    };
    if cfg!(feature = "break_unauthorized_header") {
        return (status, None);
    }
    (status, Some(p.challenge(resource, r)))
}

/// The grant behind a request's `Authorization` header at the MCP endpoint
/// for `resource`, or why it is refused. A token that could not be checked
/// (the login store failed) is `Refusal::Unavailable`, which
/// [`unauthorized`] answers with 503, so a client keeps a good token and
/// tries again instead of dropping it on a 401.
pub async fn bearer_grant<S: Storage>(
    p: &Provider<S>,
    authorization: Option<&str>,
    resource: &str,
) -> Result<Grant, Refusal> {
    let Some(t) = bearer(authorization) else {
        return Err(Refusal::Missing);
    };
    let invalid = || {
        Refusal::Invalid(
            "The access token is unknown, expired, revoked or for another server.".into(),
        )
    };
    match p.verify(t, resource).await {
        Ok(Ok(v)) => Grant::from_token(&v.subject, &v.scopes).ok_or_else(invalid),
        Ok(Err(_)) => Err(invalid()),
        Err(_) if cfg!(feature = "break_bearer_unavailable") => Err(invalid()),
        Err(_) => Err(Refusal::Unavailable(
            "The token could not be checked. Try again.".into(),
        )),
    }
}
