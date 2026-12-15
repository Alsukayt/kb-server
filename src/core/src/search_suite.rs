//! The search guard suite: the guards of kb_search, run on every storage
//! adapter with the in memory embedder and index of
//! [`crate::search::fake`]. A storage adapter runs it with:
//!
//! ```ignore
//! mod search_guard_suite {
//!     kb_core::search_guard_suite!(|test: &str| {
//!         (my_adapter::Store::for_test(), format!("search-suite/{test}"))
//!     });
//! }
//! ```
//!
//! Each test runs inside its own folder through
//! [`Under`](crate::guard_suite::Under), as the guard suite does. Every
//! value written here is invented.

use crate::caller::{Caller, Scope};
use crate::guard_suite::context;
use crate::search::fake::{FakeEmbedder, MemoryIndex};
use crate::search::{
    self, Backend, Include, MAX_RESULTS, META_KEYS, Meta, QUERY_TOP_K, SEARCH_MAX_LOOKS,
    SYNC_LOOKS_PAID, SearchError, Stopped,
};
use crate::storage::{Change, CommitId, Storage};
use crate::writes::{self, WriteRequest};

/// Turns every test of the search guard suite into a `#[test]` function.
/// The argument works as for [`guard_suite!`](crate::guard_suite!).
#[macro_export]
macro_rules! search_guard_suite {
    ($make:expr) => {
        $crate::__search_suite_tests!($make;
            search_never_embeds_a_sensitive_folder,
            search_reindex_never_embeds_a_sensitive_folder,
            search_reindex_drops_a_folder_marked_later,
            search_metadata_holds_no_note_text,
            search_skips_logs_unless_asked,
            search_skips_proposals_unless_asked,
            search_skips_archive,
            search_hides_another_persons_personal_folder,
            search_hides_another_persons_proposals,
            search_reports_an_index_behind_the_head,
            search_refuses_clearly_when_exhausted,
            search_drops_removed_notes,
            search_caps_its_answer,
            search_finds_the_nearest_section,
            search_drops_a_hit_whose_folder_was_marked_at_head,
            search_stays_within_its_reads,
            search_counts_the_reads_of_dropped_hits,
            search_says_when_the_nearest_ran_out,
        );
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __search_suite_tests {
    ($make:expr; $($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let make = $make;
                let (store, folder) = make(stringify!($name));
                $crate::guard_suite::block_on($crate::search_suite::$name(
                    $crate::guard_suite::Under::new(store, &folder),
                ));
            }
        )*
    };
}

const ME: &str = "sample-user";

/// A read caller with its own folder `users/sample-user`.
pub fn reader() -> Caller {
    Caller::new(
        ME,
        Scope::Read,
        "search-suite-client",
        "search-suite-session-0001",
    )
    .expect("caller")
}

/// A fresh fake embedder and index.
pub fn backend() -> (FakeEmbedder, MemoryIndex) {
    (FakeEmbedder::default(), MemoryIndex::default())
}

pub(crate) async fn seed<S: Storage>(s: &S, files: &[(&str, &str)]) -> CommitId {
    let head = s.head().await.expect("head");
    let changes: Vec<Change> = files
        .iter()
        .map(|(p, c)| Change::Put {
            path: (*p).to_owned(),
            content: (*c).to_owned(),
        })
        .collect();
    s.commit(&head, &changes, "search suite: seed")
        .await
        .expect("seed commit")
}

pub(crate) async fn delete<S: Storage>(s: &S, path: &str) -> CommitId {
    let head = s.head().await.expect("head");
    let d = Change::Delete {
        path: path.to_owned(),
    };
    s.commit(&head, &[d], "search suite: delete")
        .await
        .expect("delete commit")
}

pub(crate) async fn sync_all<S: Storage>(s: &S, b: &Backend<'_, FakeEmbedder, MemoryIndex>) {
    let r = search::sync(s, b, SYNC_LOOKS_PAID).await.expect("sync");
    assert!(r.done, "{r:?}");
}

/// The paths that have at least one vector.
pub(crate) fn indexed_paths(i: &MemoryIndex) -> Vec<String> {
    let mut v: Vec<String> = i
        .vectors
        .borrow()
        .values()
        .filter_map(|v| Meta::from_json(&v.metadata).map(|m| m.path))
        .collect();
    v.sort();
    v.dedup();
    v
}

fn paths(a: &search::Answer) -> Vec<&str> {
    a.hits.iter().map(|h| h.path.as_str()).collect()
}

const SECRET: &str = "quillwort marmalade 7f3e";

/// A note in a folder marked sensitive is never sent to the embedder and
/// never has a vector; its plain neighbour does.
pub async fn search_never_embeds_a_sensitive_folder<S: Storage>(s: S) {
    seed(
        &s,
        &[
            ("notes/open.md", "# Open\n\nquillwort garden notes\n"),
            ("vault/.sensitive", ""),
            ("vault/deep/secret.md", &format!("# Secret\n\n{SECRET}\n")),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    assert!(
        !e.seen.borrow().iter().any(|t| t.contains("marmalade")),
        "text of a sensitive folder reached the embedder"
    );
    assert_eq!(indexed_paths(&i), vec!["notes/open.md".to_owned()]);
}

/// A write into a sensitive folder is not embedded by the re-embed step.
pub async fn search_reindex_never_embeds_a_sensitive_folder<S: Storage>(s: S) {
    seed(
        &s,
        &[
            ("notes/open.md", "# Open\n\ntext\n"),
            ("vault/.sensitive", ""),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let req = WriteRequest {
        path: "vault/new.md",
        content: &format!("# New\n\n{SECRET}\n"),
        expect_sha: None,
        allow_shrink: false,
    };
    let out = writes::write(&s, &context(), req).await.expect("write");
    search::reindex(&s, &b, &out.commit, &["vault/new.md"])
        .await
        .expect("reindex");
    assert!(!e.seen.borrow().iter().any(|t| t.contains("marmalade")));
    assert!(!indexed_paths(&i).contains(&"vault/new.md".to_owned()));
}

/// A note embedded before its folder was marked sensitive loses its
/// vectors on the next re-embed of it.
pub async fn search_reindex_drops_a_folder_marked_later<S: Storage>(s: S) {
    seed(&s, &[("later/a.md", "# A\n\nfirst text\n")]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    assert_eq!(indexed_paths(&i), vec!["later/a.md".to_owned()]);
    let at = seed(&s, &[("later/.sensitive", "")]).await;
    search::reindex(&s, &b, &at, &["later/a.md"])
        .await
        .expect("reindex");
    assert!(indexed_paths(&i).is_empty(), "{:?}", indexed_paths(&i));
}

/// Metadata holds exactly the allowed keys and no word of the note, not
/// even its heading.
pub async fn search_metadata_holds_no_note_text<S: Storage>(s: S) {
    seed(
        &s,
        &[(
            "notes/m.md",
            "# Heading zanzibar\n\nbody pelican\n\n## Second albatross\n\nmore cormorant\n",
        )],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let vectors = i.vectors.borrow();
    assert!(vectors.len() >= 2, "{}", vectors.len());
    for v in vectors.values() {
        let m = v.metadata.as_object().expect("object");
        let mut keys: Vec<&str> = m.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut want = META_KEYS.to_vec();
        want.sort_unstable();
        assert_eq!(keys, want);
        let text = v.metadata.to_string();
        for word in ["zanzibar", "pelican", "albatross", "cormorant", "Heading"] {
            assert!(!text.contains(word), "{word} in metadata");
        }
    }
}

/// Run logs are left out unless asked for.
pub async fn search_skips_logs_unless_asked<S: Storage>(s: S) {
    seed(
        &s,
        &[
            ("notes/n.md", "# Note\n\nweather report\n"),
            (
                "logs/run/2026-12.md",
                "# run log\n\n## Entries\n\n- heron heron heron migration\n",
            ),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "heron migration", Include::default())
        .await
        .expect("search");
    assert!(
        !paths(&a).iter().any(|p| p.starts_with("logs/")),
        "{:?}",
        paths(&a)
    );
    let inc = Include {
        logs: true,
        proposals: false,
    };
    let a = search::search(&s, &b, &reader(), "heron migration", inc)
        .await
        .expect("search");
    assert_eq!(paths(&a).first(), Some(&"logs/run/2026-12.md"));
}

/// Proposals are left out unless asked for.
pub async fn search_skips_proposals_unless_asked<S: Storage>(s: S) {
    seed(
        &s,
        &[
            ("notes/n.md", "# Note\n\nweather report\n"),
            (
                "users/sample-user/proposals/2026-12.md",
                "# Proposals\n\n## Open\n\n- ibis ibis nesting\n",
            ),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "ibis nesting", Include::default())
        .await
        .expect("search");
    assert!(
        !paths(&a).iter().any(|p| p.contains("/proposals/")),
        "{:?}",
        paths(&a)
    );
    let inc = Include {
        logs: false,
        proposals: true,
    };
    let a = search::search(&s, &b, &reader(), "ibis nesting", inc)
        .await
        .expect("search");
    assert_eq!(
        paths(&a).first(),
        Some(&"users/sample-user/proposals/2026-12.md")
    );
}

/// archive/ is never indexed.
pub async fn search_skips_archive<S: Storage>(s: S) {
    seed(
        &s,
        &[
            ("notes/n.md", "# Note\n\nweather\n"),
            ("projects/old/archive/x.md", "# Old\n\nkestrel kestrel\n"),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    assert_eq!(indexed_paths(&i), vec!["notes/n.md".to_owned()]);
}

/// Another person's personal folder never comes back; one's own does.
pub async fn search_hides_another_persons_personal_folder<S: Storage>(s: S) {
    seed(
        &s,
        &[
            (
                "users/other-user/personal/p.md",
                "# Private\n\nosprey osprey diary\n",
            ),
            (
                "users/sample-user/personal/q.md",
                "# Mine\n\nosprey osprey diary\n",
            ),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "osprey diary", Include::default())
        .await
        .expect("search");
    assert_eq!(paths(&a), vec!["users/sample-user/personal/q.md"]);
}

/// Another person's proposals never come back, in any letter case, even
/// when proposals are asked for; one's own come back only when asked.
pub async fn search_hides_another_persons_proposals<S: Storage>(s: S) {
    seed(
        &s,
        &[
            (
                "users/other-user/proposals/2026-12.md",
                "# Proposals\n\n## Open\n\n- egret egret colony\n",
            ),
            (
                "users/third-user/proposals/2026-11.md",
                "# Proposals\n\n## Open\n\n- egret egret colony\n",
            ),
            (
                "users/sample-user/proposals/2026-12.md",
                "# Proposals\n\n## Open\n\n- egret egret colony\n",
            ),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "egret colony", Include::default())
        .await
        .expect("search");
    assert!(paths(&a).is_empty(), "{:?}", paths(&a));
    let inc = Include {
        logs: false,
        proposals: true,
    };
    let a = search::search(&s, &b, &reader(), "egret colony", inc)
        .await
        .expect("search");
    let mut got = paths(&a);
    got.dedup();
    assert_eq!(got, vec!["users/sample-user/proposals/2026-12.md"]);
}

/// The answer names the indexed commit and says when it is behind.
pub async fn search_reports_an_index_behind_the_head<S: Storage>(s: S) {
    let first = seed(&s, &[("notes/a.md", "# A\n\nplover\n")]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "plover", Include::default())
        .await
        .expect("search");
    assert_eq!(a.indexed_commit.as_deref(), Some(first.as_str()));
    assert!(!a.behind_head);
    let second = seed(&s, &[("notes/b.md", "# B\n\nsandpiper\n")]).await;
    let a = search::search(&s, &b, &reader(), "plover", Include::default())
        .await
        .expect("search");
    assert_eq!(a.indexed_commit.as_deref(), Some(first.as_str()));
    assert_eq!(a.head, second.as_str());
    assert!(a.behind_head);
    assert_eq!(a.to_json()["behind_head"], serde_json::json!(true));
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "sandpiper", Include::default())
        .await
        .expect("search");
    assert_eq!(a.indexed_commit.as_deref(), Some(second.as_str()));
    assert!(!a.behind_head);
    assert_eq!(paths(&a).first(), Some(&"notes/b.md"));
}

/// Used up allowance: a clear refusal naming kb_find and kb_outline, from
/// the embedder and from the index alike.
pub async fn search_refuses_clearly_when_exhausted<S: Storage>(s: S) {
    seed(&s, &[("notes/a.md", "# A\n\nplover\n")]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    e.exhausted.set(true);
    let got = search::search(&s, &b, &reader(), "plover", Include::default()).await;
    assert_eq!(got.as_ref().err(), Some(&SearchError::Exhausted), "{got:?}");
    let msg = SearchError::Exhausted.to_string();
    assert!(
        msg.contains("kb_find") && msg.contains("kb_outline"),
        "{msg}"
    );
    e.exhausted.set(false);
    i.exhausted.set(true);
    let got = search::search(&s, &b, &reader(), "plover", Include::default()).await;
    assert_eq!(got.as_ref().err(), Some(&SearchError::Exhausted), "{got:?}");
}

/// A note deleted in git loses its vectors at the next sync.
pub async fn search_drops_removed_notes<S: Storage>(s: S) {
    seed(
        &s,
        &[
            ("notes/a.md", "# A\n\nstay\n"),
            ("notes/gone.md", "# Gone\n\nleave\n"),
        ],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    delete(&s, "notes/gone.md").await;
    sync_all(&s, &b).await;
    assert_eq!(indexed_paths(&i), vec!["notes/a.md".to_owned()]);
}

/// At most MAX_RESULTS hits.
pub async fn search_caps_its_answer<S: Storage>(s: S) {
    let notes: Vec<(String, String)> = (0..MAX_RESULTS + 5)
        .map(|n| {
            (
                format!("notes/n{n:02}.md"),
                "# Egret\n\negret egret\n".to_owned(),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> = notes
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    seed(&s, &files).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "egret", Include::default())
        .await
        .expect("search");
    assert_eq!(a.hits.len(), MAX_RESULTS);
    assert_eq!(a.stopped, None);
    assert_eq!(a.to_json()["complete"], serde_json::json!(true));
    assert!(a.to_json().get("stopped").is_none());
}

/// The nearest section comes first, with its heading, lines and snippet
/// read from git.
pub async fn search_finds_the_nearest_section<S: Storage>(s: S) {
    seed(
        &s,
        &[(
            "projects/alpha/overview.md",
            "# Alpha\n\n## Now\n\nbudget review pending\n\n## Risks\n\nflooding of the warehouse basement\n",
        )],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let a = search::search(&s, &b, &reader(), "warehouse flooding", Include::default())
        .await
        .expect("search");
    let h = a.hits.first().expect("a hit");
    assert_eq!(h.path, "projects/alpha/overview.md");
    assert_eq!(h.heading, "## Risks");
    assert_eq!((h.first_line, h.last_line), (7, 9));
    assert_eq!(h.snippet, "flooding of the warehouse basement");
}

/// A note embedded while plain, whose folder is marked sensitive at the
/// head outside a server write, is no longer returned, and its old text is
/// never shown, even before the next sync.
pub async fn search_drops_a_hit_whose_folder_was_marked_at_head<S: Storage>(s: S) {
    seed(&s, &[("later/deep/a.md", "# A\n\nsandpiper estuary\n")]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    seed(&s, &[("later/.sensitive", "")]).await;
    let a = search::search(&s, &b, &reader(), "sandpiper estuary", Include::default())
        .await
        .expect("search");
    assert!(paths(&a).is_empty(), "{:?}", paths(&a));
    assert!(!a.to_json().to_string().contains("sandpiper"));
}

/// Indexes `files`, then applies `change` and searches for egret.
async fn egret<S: Storage>(
    s: &S,
    files: &[(String, String)],
    change: &[(String, String)],
) -> search::Answer {
    let pairs = |v: &[(String, String)]| -> Vec<(String, String)> { v.to_vec() };
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    for (n, set) in [pairs(files), pairs(change)].iter().enumerate() {
        let set: Vec<(&str, &str)> = set.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect();
        if !set.is_empty() {
            seed(s, &set).await;
        }
        if n == 0 {
            sync_all(s, &b).await;
        }
    }
    search::search(s, &b, &reader(), "egret", Include::default())
        .await
        .expect("search")
}

/// Ten notes, each in three folders of its own.
fn deep_egrets() -> Vec<(String, String)> {
    (0..MAX_RESULTS)
        .map(|n| {
            (
                format!("t{n}/a/b/n.md"),
                "# Egret\n\negret egret\n".to_owned(),
            )
        })
        .collect()
}

/// Hits in deep folders of their own cost many reads: the answer stops at
/// SEARCH_MAX_LOOKS and says so.
pub async fn search_stays_within_its_reads<S: Storage>(s: S) {
    let a = egret(&s, &deep_egrets(), &[]).await;
    // The root once, then three folders and a note for each hit.
    assert_eq!(a.hits.len(), (SEARCH_MAX_LOOKS - 1) / 4);
    assert_eq!(a.stopped, Some(Stopped::Reads));
    let v = a.to_json();
    assert_eq!(v["complete"], serde_json::json!(false));
    assert_eq!(v["stopped"], Stopped::Reads.as_str());
}

/// A hit dropped at the head cost its reads too, so it counts.
pub async fn search_counts_the_reads_of_dropped_hits<S: Storage>(s: S) {
    let mut files = deep_egrets();
    let far = "# Far\n\negret lake swims north today\n";
    files.push(("notes/far.md".to_owned(), far.to_owned()));
    let marks: Vec<(String, String)> = (0..MAX_RESULTS)
        .map(|n| (format!("t{n}/a/b/.sensitive"), String::new()))
        .collect();
    let a = egret(&s, &files, &marks).await;
    assert!(a.hits.is_empty(), "{:?}", paths(&a));
    assert_eq!(a.stopped, Some(Stopped::Reads));
}

/// The index gives a fixed number of vectors. When sections that are not
/// shown fill it, the answer says that there may be more.
pub async fn search_says_when_the_nearest_ran_out<S: Storage>(s: S) {
    let log = "# Egret\n\negret egret\n\n".repeat(QUERY_TOP_K);
    let files = [
        ("logs/run/2026-12.md".to_owned(), log),
        (
            "notes/far.md".to_owned(),
            "# Far\n\negret lake swims north today\n".to_owned(),
        ),
    ];
    let a = egret(&s, &files, &[]).await;
    assert!(a.hits.is_empty(), "{:?}", paths(&a));
    assert_eq!(a.stopped, Some(Stopped::Nearest));
}
