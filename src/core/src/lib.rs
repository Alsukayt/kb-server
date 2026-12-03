//! Platform independent core of the knowledge base template.
//!
//! Routing, rules injection, the seven tools, the write guards and the login
//! logic live here. This crate never depends on a platform or provider
//! library. `scripts/check.ps1` fails if one appears in its dependency tree.
//!
//! The write path: the four writes in [`writes`] apply their guards and go
//! through the one commit function in [`commit`], which talks to a
//! [`storage::Storage`] adapter.
//!
//! The tools: [`tools::tool_definitions`] lists the tools a grant's scope
//! may see, and [`tools::dispatch`] runs one call for a [`caller::Caller`].
//! Rules come from [`rules`], the assembled router from [`router`].

// A break_ feature removes a guard. It compiles only in this crate's own
// unit tests (`cargo test -p kb-core --lib --features <feature>`), never in
// a build, whatever the profile and its debug assertions. Another crate
// that uses kb-core, the adapters' own tests included, cannot turn one on.
#[cfg(all(feature = "guard-removal", not(test)))]
compile_error!(
    "a break_ feature removes a guard. It compiles only under cargo test --lib, for the guard removal harness only, never in a build."
);

pub mod caller;
pub mod commit;
pub(crate) mod markdown;
pub mod path;
pub mod router;
pub mod rules;
pub mod server;
pub mod storage;
pub mod tools;
pub mod writes;

#[cfg(test)]
mod tools_tests;

#[cfg(any(test, feature = "test-support"))]
pub mod guard_suite;
#[cfg(any(test, feature = "test-support"))]
pub mod memory;

pub use caller::{Caller, CallerRefused, Scope};
pub use commit::{CommitContext, ContextField};
pub use path::{NotePath, PathRule};
pub use rules::{AbsoluteRules, Rules};
pub use server::{Secret, ServerInfo};
pub use storage::{
    BlobSha, Change, CommitId, Entry, EntryKind, FileAtCommit, Storage, StorageError,
};
pub use tools::{ArgProblem, ToolDefinition, ToolError, ToolFailure, dispatch, tool_definitions};
pub use writes::{
    AppendRequest, CrIn, EditRequest, MoveRequest, WriteError, WriteOutcome, WriteRequest, append,
    edit, move_note, write,
};

/// The guard suite, run on the in memory store at its root.
#[cfg(test)]
mod memory_guard_suite {
    crate::guard_suite!(|_test: &str| (crate::memory::MemoryStore::new(), String::new()));
}

/// The guard suite again, each test in its own folder of a store that
/// already holds other notes, as a real repository would.
#[cfg(test)]
mod memory_guard_suite_in_folder {
    use crate::memory::MemoryStore;
    use crate::storage::{Change, Storage};

    fn store() -> MemoryStore {
        let s = MemoryStore::new();
        crate::guard_suite::block_on(async {
            let h = s.head().await.expect("head");
            let files = [
                ("README.md", "# Notes\n"),
                ("notes/a.md", "# A note outside the suite folder\n"),
                ("ops/log.md", "# Another note outside the suite folder\n"),
            ];
            let changes: Vec<Change> = files
                .iter()
                .map(|(p, c)| Change::Put {
                    path: (*p).to_owned(),
                    content: (*c).to_owned(),
                })
                .collect();
            s.commit(&h, &changes, "existing notes")
                .await
                .expect("seed");
        });
        s
    }

    crate::guard_suite!(|test: &str| (store(), format!("suite-runs/{test}")));
}

/// Keeps the guard list, the features and the suite macro in step.
#[cfg(test)]
mod consistency {
    use std::collections::BTreeSet;

    const CARGO: &str = include_str!("../Cargo.toml");
    const GUARDS: &str = include_str!("../../../scripts/guards.txt");
    const SUITE: &str = include_str!("guard_suite.rs");

    fn break_features() -> BTreeSet<&'static str> {
        CARGO
            .lines()
            .filter(|l| l.starts_with("break_"))
            .map(|l| l.split([' ', '=']).next().unwrap_or(""))
            .collect()
    }

    fn guard_lines() -> Vec<Vec<&'static str>> {
        GUARDS
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| l.split_whitespace().collect())
            .collect()
    }

    #[test]
    fn every_break_feature_is_listed_in_guards_txt() {
        let listed: BTreeSet<&str> = guard_lines()
            .iter()
            .filter(|f| f.first() == Some(&"kb-core"))
            .filter_map(|f| f.get(1).copied())
            .collect();
        assert_eq!(break_features(), listed);
        assert!(!GUARDS.lines().any(|l| l.trim() == "allow-empty"));
    }

    #[test]
    fn every_break_feature_enables_guard_removal() {
        for line in CARGO.lines().filter(|l| l.starts_with("break_")) {
            assert!(line.ends_with("= [\"guard-removal\"]"), "{line}");
        }
    }

    #[test]
    fn suite_macro_lists_every_suite_test() {
        let defined: BTreeSet<&str> = SUITE
            .lines()
            .filter_map(|l| l.strip_prefix("pub async fn "))
            .filter_map(|l| l.split('<').next())
            .collect();
        let start = SUITE.find("__guard_suite_tests!($make;").expect("macro");
        let end = start + SUITE[start..].find(");").expect("macro end");
        let listed: BTreeSet<&str> = SUITE[start..end]
            .lines()
            .skip(1)
            .map(|l| l.trim().trim_end_matches(','))
            .filter(|l| !l.is_empty())
            .collect();
        assert!(defined.len() > 40, "{}", defined.len());
        assert_eq!(defined, listed);
    }
}

/// The link guard on the in memory store.
#[cfg(test)]
mod memory_link_guard {
    use crate::memory::MemoryStore;
    use crate::storage::{Change, Storage};

    crate::link_guard_suite!(|| {
        let s = MemoryStore::new();
        crate::guard_suite::block_on(async {
            let h = s.head().await.expect("head");
            let put = Change::Put {
                path: "notes/a.md".to_owned(),
                content: "a\n".to_owned(),
            };
            s.commit(&h, &[put], "seed").await.expect("seed");
        });
        s.add_link("notes/link.md");
        let at = s.add_link("vendor/lib");
        (s, at, vec!["notes/link.md", "vendor/lib"], "notes/a.md")
    });
}
