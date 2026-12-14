//! Cloudflare Workers platform adapter: every decision of the platform in
//! plain Rust.
//!
//! The Worker in `worker/` receives the HTTP requests, reads the settings,
//! talks to the Durable Object and sends the outbound fetches. Everything it
//! decides is decided here, so it builds and is tested on the host:
//!
//! - [`settings`]: the login settings and the local only switches. No mode
//!   without login: a missing setting refuses every request.
//! - [`routes`]: the route table. Unknown paths answer 404.
//! - [`login_store`]: the login storage logic behind the oauth-provider
//!   `Storage` trait, run inside the Durable Object.
//! - [`provider`]: the oauth-provider setup built from the settings.
//! - [`cimd`]: the limits on fetching a Client ID Metadata Document.
//! - [`consent`], [`cookie`]: the consent page and the browser binding.
//! - [`signin`]: the binding check of the consent answer and the callback.
//! - [`github`]: the OAuth client towards GitHub.
//! - [`identity`]: the identity map, `.kb/identities.toml`.
//! - [`grant`]: what a grant records: account, folder and scope.
//! - [`mcp`]: the caller of a tool call, the session id, the body cap.
//! - [`revoke`]: the gate of the revoke command.
//! - [`logline`]: the one log line per request.
//! - [`limits`]: fixed numbers, with their sources.

// A break_ feature removes a guard. It compiles only in this crate's own
// unit tests (`cargo test -p kb-platform-cloudflare --lib --features
// <feature>`), never in a build, as in kb-core.
#[cfg(all(feature = "guard-removal", not(test)))]
compile_error!(
    "a break_ feature removes a guard. It compiles only under cargo test --lib, for the guard removal harness only, never in a build."
);

pub mod cimd;
pub mod consent;
pub mod cookie;
pub mod github;
pub mod grant;
pub mod html;
pub mod identity;
pub mod limits;
pub mod login_store;
pub mod logline;
pub mod mcp;
pub mod provider;
pub mod revoke;
pub mod routes;
pub mod search;
pub mod settings;
pub mod signin;
pub mod tool_list;

#[cfg(test)]
mod flow_tests;

/// Keeps the guard list and the features in step.
#[cfg(test)]
mod consistency {
    use std::collections::BTreeSet;

    const CARGO: &str = include_str!("../Cargo.toml");
    const GUARDS: &str = include_str!("../../../../../scripts/guards.txt");

    #[test]
    fn every_break_feature_is_listed_in_guards_txt() {
        let features: BTreeSet<&str> = CARGO
            .lines()
            .filter(|l| l.starts_with("break_"))
            .map(|l| l.split([' ', '=']).next().unwrap_or(""))
            .collect();
        let listed: BTreeSet<&str> = GUARDS
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .filter(|f| f.first() == Some(&"kb-platform-cloudflare"))
            .filter_map(|f| f.get(1).copied())
            .collect();
        assert_eq!(features, listed);
    }

    #[test]
    fn every_break_feature_enables_guard_removal() {
        for line in CARGO.lines().filter(|l| l.starts_with("break_")) {
            assert!(line.ends_with("= [\"guard-removal\"]"), "{line}");
        }
    }
}
