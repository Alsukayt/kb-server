//! The login flow on the host: the crate's provider with this adapter's
//! settings and login store, the way the Worker drives it.

use crate::grant::Grant;
use crate::login_store::{LocalCaller, OpsStorage};
use crate::provider::{self, prefixes};
use crate::settings::Settings;
use crate::settings::tests::{load, local};
use async_trait::async_trait;
use kb_core::Scope;
use oauth_provider::token::{self, pkce_challenge};
use oauth_provider::{Documents, Provider, Refusal, parse_params};
use serde_json::json;

const CLIENT_ID: &str = "https://client.kb-local.test/oauth/client.json";
const REDIRECT: &str = "http://127.0.0.1:8791/callback";
const VERIFIER: &str = "a-pkce-verifier-of-enough-length-0123456789-abcdefgh";

struct Docs;

#[async_trait]
impl Documents for Docs {
    async fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        Ok(json!({"client_id": url, "client_name": "Local test client", "redirect_uris": [REDIRECT]})
            .to_string()
            .into_bytes())
    }
}

fn settings() -> Settings {
    load(&local()).unwrap()
}

fn make() -> Provider<OpsStorage<LocalCaller>> {
    provider::provider(&settings(), OpsStorage::new(LocalCaller::default()), Docs).unwrap()
}

fn query(extra: &[(&str, &str)]) -> String {
    let s = settings();
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    let mcp = s.mcp_resource();
    let challenge = pkce_challenge(VERIFIER);
    let mut pairs = vec![
        ("response_type", "code"),
        ("client_id", CLIENT_ID),
        ("redirect_uri", REDIRECT),
        ("state", "client-state"),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("resource", mcp.as_str()),
        ("scope", "mcp"),
    ];
    for (k, v) in extra {
        pairs.retain(|(n, _)| n != k);
        pairs.push((k, v));
    }
    for (k, v) in pairs {
        q.append_pair(k, v);
    }
    q.finish()
}

async fn code_for(p: &Provider<OpsStorage<LocalCaller>>, grant: &Grant) -> String {
    let a = p
        .authorization(&parse_params(&query(&[])).unwrap())
        .await
        .unwrap();
    let to = p
        .approve(
            &a,
            &grant.subject(),
            &[crate::grant::scope_str(grant.scope).to_owned()],
        )
        .await
        .unwrap();
    let u = url::Url::parse(&to).unwrap();
    u.query_pairs()
        .find(|(k, _)| k == "code")
        .unwrap()
        .1
        .into_owned()
}

fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        q.append_pair(k, v);
    }
    q.finish().into_bytes()
}

const FORM: Option<&str> = Some("application/x-www-form-urlencoded");

#[tokio::test]
async fn metadata_advertises_s256_only_and_no_registration() {
    let p = make();
    let m = p.authorization_server_metadata();
    assert_eq!(m["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(m["client_id_metadata_document_supported"], json!(true));
    assert!(m.get("registration_endpoint").is_none(), "{m}");
    assert!(
        p.register(br#"{"redirect_uris":["http://127.0.0.1:1/cb"]}"#)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn plain_pkce_and_foreign_resources_are_refused() {
    let p = make();
    let plain = query(&[("code_challenge_method", "plain")]);
    assert!(
        p.authorization(&parse_params(&plain).unwrap())
            .await
            .is_err()
    );
    let foreign = query(&[("resource", "https://evil.example/mcp")]);
    assert!(
        p.authorization(&parse_params(&foreign).unwrap())
            .await
            .is_err()
    );
    let other = query(&[("resource", "http://127.0.0.1:8787/other")]);
    assert!(
        p.authorization(&parse_params(&other).unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn grant_survives_the_token_round_trip() {
    let p = make();
    let s = settings();
    let grant = Grant {
        account: "github:1000001".into(),
        folder: "sample-user".into(),
        scope: Scope::Write,
    };
    let code = code_for(&p, &grant).await;
    let body = form(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("code_verifier", VERIFIER),
        ("client_id", CLIENT_ID),
        ("redirect_uri", REDIRECT),
    ]);
    let issued = p.token(&body, FORM, None).await.unwrap();
    assert!(issued.access_token.starts_with(&prefixes().access));
    assert_eq!(issued.scope, "write");
    let v = p
        .verify(&issued.access_token, &s.mcp_resource())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        Grant::from_token(&v.subject, &v.scopes),
        Some(grant.clone())
    );
    let wrong = p
        .verify(&issued.access_token, "https://evil.example/mcp")
        .await
        .unwrap();
    assert!(matches!(wrong, Err(Refusal::Invalid(_))));
    let again = p.token(&body, FORM, None).await;
    assert!(again.is_err(), "a code was exchanged twice");
    let after = p
        .verify(&issued.access_token, &s.mcp_resource())
        .await
        .unwrap();
    assert!(after.is_err(), "a replayed code left its tokens alive");
}

#[tokio::test]
async fn refresh_rotates_and_reuse_revokes() {
    let p = make();
    let s = settings();
    let grant = Grant {
        account: "github:1000001".into(),
        folder: "sample-user".into(),
        scope: Scope::Read,
    };
    let code = code_for(&p, &grant).await;
    let body = form(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("code_verifier", VERIFIER),
        ("client_id", CLIENT_ID),
        ("redirect_uri", REDIRECT),
    ]);
    let first = p.token(&body, FORM, None).await.unwrap();
    let refresh = |r: &str| {
        form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", r),
            ("client_id", CLIENT_ID),
        ])
    };
    let second = p
        .token(&refresh(&first.refresh_token), FORM, None)
        .await
        .unwrap();
    assert_ne!(second.refresh_token, first.refresh_token);
    assert!(
        p.verify(&second.access_token, &s.mcp_resource())
            .await
            .unwrap()
            .is_ok()
    );
    assert!(
        p.token(&refresh(&first.refresh_token), FORM, None)
            .await
            .is_err()
    );
    assert!(
        p.verify(&second.access_token, &s.mcp_resource())
            .await
            .unwrap()
            .is_err()
    );
    assert!(
        p.token(&refresh(&second.refresh_token), FORM, None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn unauthorized_points_at_resource_metadata() {
    let p = make();
    let s = settings();
    let (status, header) = provider::unauthorized(&p, &s.mcp_resource(), &Refusal::Missing);
    assert_eq!(status, 401);
    let h = header.expect("a WWW-Authenticate header");
    assert!(
        h.starts_with("Bearer resource_metadata=\"http://127.0.0.1:8787/.well-known/oauth-protected-resource/mcp\""),
        "{h}"
    );
    let (status, _) =
        provider::unauthorized(&p, &s.mcp_resource(), &Refusal::Unavailable("x".into()));
    assert_eq!(status, 503);
}

#[test]
fn token_digest_is_what_the_cookie_stores() {
    assert_eq!(token::digest("x").len(), 64);
}
