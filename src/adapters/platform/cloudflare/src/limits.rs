//! Fixed numbers of the platform adapter, with their sources.

/// Subrequests per invocation on the Workers Free plan. Source: the row
/// "Subrequests per invocation" on
/// <https://developers.cloudflare.com/workers/platform/limits/>, read on
/// 3 December 2026 (50 on Free, 10,000 on Paid). The page counts "any
/// request a Worker makes using the Fetch API or to Cloudflare services";
/// it does not say whether a call to a Durable Object counts, so this
/// adapter counts it.
pub const FREE_PLAN_SUBREQUESTS: u32 = 50;

/// The most outbound requests one tool call may need, cold: two thirds of
/// the free plan limit, rounded down (inbox 006, item 16).
pub const SUBREQUEST_BUDGET: u32 = FREE_PLAN_SUBREQUESTS * 2 / 3;

/// The largest request body the platform reads, in bytes: 1.25 MiB.
/// Invented. The core caps every text argument at 1 MiB
/// (`kb_core::tools::MAX_TEXT_ARG_BYTES`); the rest leaves room for the
/// JSON-RPC envelope, the other arguments and escaped characters.
pub const MAX_BODY_BYTES: usize = 1_310_720;

/// The largest body of an OAuth request (token, revoke, register, the
/// consent form), in bytes. Invented.
pub const MAX_FORM_BYTES: usize = 16 * 1024;

/// How long a pending sign in waits between the consent page and the
/// GitHub callback, in seconds. Invented.
pub const PENDING_TTL_SECONDS: i64 = 600;

/// How long a failed metadata document fetch is remembered, in seconds:
/// the oauth-provider crate's own default `document_retry`.
pub const CIMD_FAILURE_TTL_SECONDS: i64 = 300;

/// How long the sweep keeps what has expired, in seconds: it deletes what
/// expired more than an hour before it runs. Invented. The margin keeps a
/// metadata document's client that was fetched for a sign in still under
/// way (the crate deletes clients created before the sweep's time that
/// nobody connected).
pub const SWEEP_MARGIN_SECONDS: i64 = 3_600;

/// The cron schedule of the sweep, in worker/wrangler.toml: once an hour,
/// at minute 17. Invented.
pub const SWEEP_CRON: &str = "17 * * * *";

/// How long a metadata document fetch may take, in milliseconds. Invented.
pub const CIMD_FETCH_TIMEOUT_MS: u32 = 5_000;

/// How long a fetch to GitHub during sign in may take, in milliseconds.
/// Invented.
pub const GITHUB_FETCH_TIMEOUT_MS: u32 = 10_000;

#[cfg(test)]
mod tests {
    #[test]
    fn budget_is_two_thirds_of_the_free_limit() {
        assert_eq!(super::FREE_PLAN_SUBREQUESTS, 50);
        assert_eq!(super::SUBREQUEST_BUDGET, 33);
    }

    /// The Worker's configuration declares the sweep's cron trigger, so a
    /// deploy runs it; nothing in the oauth-provider crate sweeps by itself.
    #[test]
    fn wrangler_declares_the_sweep_cron() {
        const WRANGLER: &str = include_str!("../worker/wrangler.toml");
        let line = format!("crons = [\"{}\"]", super::SWEEP_CRON);
        assert!(WRANGLER.lines().any(|l| l.trim() == line), "{line}");
        assert!(WRANGLER.lines().any(|l| l.trim() == "[triggers]"));
    }

    #[test]
    fn body_cap_is_above_the_text_argument_cap() {
        let arg = kb_core::tools::MAX_TEXT_ARG_BYTES;
        assert!(super::MAX_BODY_BYTES > arg);
        assert!(super::MAX_BODY_BYTES <= arg + arg / 2);
    }
}
