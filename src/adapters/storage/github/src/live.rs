//! The guard suite against a real GitHub repository.
//!
//! Compiled only with the feature live-github, and only in this crate's
//! unit tests. The settings come from environment variables at run time,
//! never from a file:
//!
//! - `KB_LIVE_REPO`: `owner/repository` of a throwaway test repository
//!   that already has at least one commit on the branch;
//! - `KB_LIVE_BRANCH`: the branch to write to;
//! - `KB_LIVE_TOKEN`: a fine grained token for that repository only, with
//!   Contents read and write.
//!
//! Every test writes under its own folder `guard-suite/run-<seconds>/<test>`,
//! so the run needs `--test-threads=1` and leaves those folders behind in
//! the throwaway repository.
//!
//! Requests go through the curl program (the module curl), so the crate
//! needs no HTTP library.

use crate::curl::Curl;
use crate::store::GitHubStore;
use kb_core::Secret;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        panic!(
            "the live test needs KB_LIVE_REPO, KB_LIVE_BRANCH and KB_LIVE_TOKEN; {name} is not set"
        )
    })
}

fn run_id() -> &'static str {
    static RUN: OnceLock<String> = OnceLock::new();
    RUN.get_or_init(|| {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("run-{secs}")
    })
}

pub fn live_store() -> GitHubStore<Curl> {
    let repo = setting("KB_LIVE_REPO");
    let (owner, name) = repo
        .split_once('/')
        .expect("KB_LIVE_REPO is owner/repository");
    GitHubStore::new(
        Curl::new().expect("a temporary folder"),
        owner,
        name,
        &setting("KB_LIVE_BRANCH"),
        Secret::new(setting("KB_LIVE_TOKEN")),
    )
    .expect("valid live settings")
}

mod guard_suite_live {
    kb_core::guard_suite!(|test: &str| (
        super::live_store(),
        format!("guard-suite/{}/{test}", super::run_id())
    ));
}
