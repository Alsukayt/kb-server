//! Platform independent core of the knowledge base template.
//!
//! Routing, rules injection, the tools, the write guards and the login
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
pub mod crypto;
pub mod dates;
pub mod encrypted;
pub mod find;
pub mod history;
pub mod limits;
pub(crate) mod markdown;
pub mod path;
pub mod proposals;
pub mod related;
pub mod router;
pub mod rules;
pub mod seal;
pub mod search;
pub mod server;
pub mod storage;
pub mod tools;
pub mod writes;

#[cfg(test)]
mod tools_tests;

#[cfg(test)]
mod find_tests;

#[cfg(test)]
mod related_tests;

#[cfg(test)]
mod search_tests;

#[cfg(test)]
mod encrypted_tests;

#[cfg(any(test, feature = "test-support"))]
pub mod guard_suite;
#[cfg(any(test, feature = "test-support"))]
pub mod memory;
#[cfg(any(test, feature = "test-support"))]
pub mod related_suite;
#[cfg(any(test, feature = "test-support"))]
pub mod search_suite;

pub use caller::{Caller, CallerRefused, Scope};
pub use commit::{CommitContext, ContextField};
pub use crypto::{Cipher, CryptoError, MasterKey};
pub use encrypted::{
    Backup, EncryptedFolders, EncryptingStore, EncryptionError, EncryptionStatus, KeyState,
};
pub use find::{FindPlan, FindRefusal};
pub use limits::{Limits, LimitsError};
pub use path::{NotePath, PathRule};
pub use proposals::{ProposeRequest, Proposed, propose};
pub use rules::{AbsoluteRules, Rules};
pub use search::{Backend, Embedder, SearchError, VectorIndex};
pub use server::{Secret, ServerInfo};
pub use storage::{
    ArchiveLimits, ArchivedFile, BlobSha, Change, CommitId, CommitInfo, Entry, EntryKind,
    FileAtCommit, HistoryQuery, Storage, StorageError,
};
pub use tools::{
    ArgProblem, ToolDefinition, ToolError, ToolFailure, dispatch, dispatch_with,
    dispatch_with_plain, tool_definitions,
};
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

    pub(crate) fn store() -> MemoryStore {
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

/// The guard suite again, each test inside an encrypted folder: every file
/// it writes and reads is encrypted in the store. The marker starts empty,
/// so the suite's first write also creates the folder's key.
#[cfg(test)]
mod memory_guard_suite_encrypted {
    use crate::crypto::{MasterKey, RustCipher};
    use crate::encrypted::{EncryptedFolders, EncryptingStore, KeyState, backup_digest};
    use crate::memory::MemoryStore;
    use crate::storage::{Change, Storage};

    /// A store holding `seed`, with `listed` as the encrypted folders.
    pub(crate) fn store(
        seed: &[(&str, &str)],
        listed: &str,
    ) -> EncryptingStore<MemoryStore, RustCipher> {
        let s = MemoryStore::new();
        let c = RustCipher::counter(3);
        let m = MasterKey::from_bytes([0x42; 32]);
        let keys = crate::guard_suite::block_on(async {
            let h = s.head().await.expect("head");
            let changes: Vec<Change> = seed
                .iter()
                .map(|(p, c)| Change::Put {
                    path: (*p).to_owned(),
                    content: (*c).to_owned(),
                })
                .collect();
            s.commit(&h, &changes, "existing notes")
                .await
                .expect("seed");
            let d = backup_digest(&c, &m).await.expect("digest");
            KeyState::new(&c, Some(m), Some(&d)).await.expect("keys")
        });
        let folders = EncryptedFolders::parse(listed).expect("listing");
        EncryptingStore::new(s, RustCipher::counter(4), keys, folders)
    }

    crate::guard_suite!(|test: &str| (
        store(
            &[("README.md", "# Notes\n"), ("sealed-runs/.sensitive", "")],
            "sealed-runs"
        ),
        format!("sealed-runs/{test}")
    ));
}

/// The guard suite under an encrypted folder whose key already exists.
#[cfg(test)]
mod memory_guard_suite_encrypted_keyed {
    use crate::storage::Storage;

    fn store()
    -> crate::encrypted::EncryptingStore<crate::memory::MemoryStore, crate::crypto::RustCipher>
    {
        let s = super::memory_guard_suite_encrypted::store(
            &[("sealed-keyed/.sensitive", "")],
            "sealed-keyed",
        );
        let ctx = crate::guard_suite::context();
        crate::guard_suite::block_on(async {
            let req = crate::writes::WriteRequest {
                path: "sealed-keyed/first.md",
                content: "# First\n",
                expect_sha: None,
                allow_shrink: false,
            };
            crate::writes::write(&s, &ctx, req)
                .await
                .expect("first write");
            let h = s.head().await.expect("head");
            let m = s.inner().read(&h, "sealed-keyed/.sensitive").await;
            assert!(
                m.expect("read")
                    .expect("marker")
                    .content
                    .contains("wrapped")
            );
        });
        s
    }

    crate::guard_suite!(|test: &str| (store(), format!("sealed-keyed/{test}")));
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

    #[test]
    fn related_suite_macro_lists_every_suite_test() {
        const SUITE: &str = include_str!("related_suite.rs");
        let defined: BTreeSet<&str> = SUITE
            .lines()
            .filter_map(|l| l.strip_prefix("pub async fn "))
            .filter_map(|l| l.split('<').next())
            .collect();
        let start = SUITE.find("__related_suite_tests!($make;").expect("macro");
        let end = start + SUITE[start..].find(");").expect("macro end");
        let listed: BTreeSet<&str> = SUITE[start..end]
            .lines()
            .skip(1)
            .map(|l| l.trim().trim_end_matches(','))
            .filter(|l| !l.is_empty())
            .collect();
        assert!(defined.len() > 15, "{}", defined.len());
        assert_eq!(defined, listed);
    }
}

/// The search guard suite on the in memory store, at its root.
#[cfg(test)]
mod memory_search_suite {
    crate::search_guard_suite!(|_test: &str| (crate::memory::MemoryStore::new(), String::new()));
}

/// The search guard suite in a folder of a store that holds other notes.
#[cfg(test)]
mod memory_search_suite_in_folder {
    crate::search_guard_suite!(|test: &str| (
        super::memory_guard_suite_in_folder::store(),
        format!("search-runs/{test}")
    ));
}

/// The related guard suite on the in memory store, at its root.
#[cfg(test)]
mod memory_related_suite {
    crate::related_guard_suite!(|_test: &str| (crate::memory::MemoryStore::new(), String::new()));
}

/// The related guard suite in a folder of a store that holds other notes.
#[cfg(test)]
mod memory_related_suite_in_folder {
    crate::related_guard_suite!(|test: &str| (
        super::memory_guard_suite_in_folder::store(),
        format!("related-runs/{test}")
    ));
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

/// The link guard on the encrypting store around the in memory store: a
/// link in an encrypted folder and one in a plain folder read as
/// `NotAFile`, as the adapter answers, and a sealed file beside them reads.
#[cfg(test)]
mod encrypted_link_guard {
    use crate::memory_guard_suite_encrypted::store;
    use crate::storage::{Change, Storage};

    crate::link_guard_suite!(|| {
        let s = store(&[("secret/.sensitive", "")], "secret");
        crate::guard_suite::block_on(async {
            let h = s.head().await.expect("head");
            let put = Change::Put {
                path: "secret/a.md".to_owned(),
                content: "a\n".to_owned(),
            };
            s.commit(&h, &[put], "seed").await.expect("seed");
        });
        s.inner().add_link("secret/link.md");
        let at = s.inner().add_link("vendor/lib");
        (s, at, vec!["secret/link.md", "vendor/lib"], "secret/a.md")
    });
}
