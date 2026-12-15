//! The related guard suite: the guards of kb_related, run on every storage
//! adapter with the in memory embedder and index of
//! [`crate::search::fake`]. A storage adapter runs it with:
//!
//! ```ignore
//! mod related_guard_suite {
//!     kb_core::related_guard_suite!(|test: &str| {
//!         (my_adapter::Store::for_test(), format!("related-suite/{test}"))
//!     });
//! }
//! ```
//!
//! Most tests run three times on the same notes: by meaning, and by words
//! on each plan of kb_find ([`Mode`]), so the fallback holds every guard
//! the index holds. Every value written here is invented.

use crate::find::{FindPlan, FindRefusal};
use crate::related::{
    MAX_RELATED, Method, RELATED_MAX_LOOKS, RELATED_SOURCE_LOOKS, Related, RelatedError, Source,
    TOO_MANY_FOR_WORDS, WORDS_FREE_SCAN_BYTES, related,
};
use crate::search::fake::{FakeEmbedder, MemoryIndex, embed_one};
use crate::search::{
    self, Backend, Embedder, MAX_EMBED_BYTES, Meta, QUERY_TOP_K, SearchError, Stopped, UnitKind,
    Vector, VectorIndex, vector_id,
};
use crate::search_suite::{backend, delete, indexed_paths, reader, seed, sync_all};
use crate::storage::Storage;
use crate::writes::WriteError;

/// Turns every test of the related guard suite into a `#[test]` function.
/// The argument works as for [`guard_suite!`](crate::guard_suite!).
#[macro_export]
macro_rules! related_guard_suite {
    ($make:expr) => {
        $crate::__related_suite_tests!($make;
            related_returns_the_planted_contradiction_in_its_top_three,
            related_ranks_the_nearest_first,
            related_never_returns_the_source_note,
            related_hides_another_persons_personal_folder,
            related_hides_another_persons_proposals,
            related_skips_logs,
            related_skips_the_callers_own_proposals,
            related_skips_archive,
            related_drops_a_folder_marked_at_the_head,
            related_drops_a_note_sealed_at_the_head,
            related_drops_a_note_gone_at_the_head,
            related_reads_text_at_the_head,
            related_drops_a_section_that_moved,
            related_refuses_a_source_in_a_marked_folder,
            related_refuses_a_sealed_source,
            related_answers_a_private_source_like_a_missing_one,
            related_refuses_a_source_in_archive,
            related_refuses_a_heading_missing_or_repeated,
            related_sends_only_the_section_and_writes_nothing,
            related_falls_back_to_words_and_says_so,
            related_never_uses_an_index_not_fully_built,
            related_refuses_when_the_service_fails,
            related_refuses_when_words_cannot_cover_the_base,
            related_says_when_the_index_is_behind,
            related_caps_its_candidates,
            related_stays_within_its_reads,
            related_refuses_a_source_too_deep,
            related_says_when_the_nearest_ran_out,
            related_drops_what_shares_nothing,
            related_says_when_the_section_was_cut,
            related_compares_few_bytes_by_words_on_the_free_plan,
            related_says_when_words_cannot_compare,
        );
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __related_suite_tests {
    ($make:expr; $($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let make = $make;
                let (store, folder) = make(stringify!($name));
                $crate::guard_suite::block_on($crate::related_suite::$name(
                    $crate::guard_suite::Under::new(store, &folder),
                ));
            }
        )*
    };
}

/// How a test asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// With the embedder and the index.
    Meaning,
    /// Without them, on a plan of kb_find.
    Words(FindPlan),
}

const MODES: [Mode; 3] = [
    Mode::Meaning,
    Mode::Words(FindPlan::Free),
    Mode::Words(FindPlan::Paid),
];

type Fakes<'a> = Backend<'a, FakeEmbedder, MemoryIndex>;

async fn ask<S: Storage>(
    s: &S,
    b: &Fakes<'_>,
    mode: Mode,
    path: &str,
    section: &str,
) -> Result<Related, RelatedError> {
    let head = s.head().await.expect("head");
    let source = Source { path, section };
    let (plan, search) = match mode {
        Mode::Meaning => (FindPlan::Free, Some(b)),
        Mode::Words(plan) => (plan, None),
    };
    related(s, plan, &reader(), source, &head, search).await
}

/// Seeds `files`, builds the index and asks in every mode.
async fn every_mode<S: Storage>(
    s: &S,
    files: &[(&str, &str)],
    path: &str,
    section: &str,
) -> Vec<(Mode, Related)> {
    seed(s, files).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(s, &b).await;
    let mut out = Vec::new();
    for mode in MODES {
        let r = ask(s, &b, mode, path, section).await;
        assert!(r.is_ok(), "{mode:?}: {r:?}");
        out.extend(r.ok().map(|r| (mode, r)));
    }
    out
}

fn paths(r: &Related) -> Vec<&str> {
    r.hits.iter().map(|h| h.path.as_str()).collect()
}

/// Many notes as borrowed pairs.
fn pairs(files: &[(String, String)]) -> Vec<(&str, &str)> {
    files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect()
}

const SOURCE: &str = "projects/alpha/overview.md";
const SOURCE_TEXT: &str = "# Alpha\n\n## Delivery\n\nosprey crates delivery warehouse\n";
const DELIVERY: &str = "## Delivery";
const TWIN: &str = "# Twin\n\nosprey crates delivery warehouse\n";

/// Invented notes with one planted contradiction: the delivery day of the
/// apple crates is Monday in one file and Thursday in the other.
const PLANTED: [(&str, &str); 9] = [
    (
        "projects/orchard/overview.md",
        "# Orchard\n\n## Now\n\nPruning starts after the frost.\n\n## Delivery day\n\nThe apple crates reach the warehouse every Monday morning.\n",
    ),
    (
        "projects/market/plan.md",
        "# Market\n\n## Stall\n\nThe stall needs a new awning.\n\n## Crates\n\nApple crates come to the warehouse on Thursday, never earlier.\n",
    ),
    ("notes/bees.md", "# Bees\n\nHives face south in winter.\n"),
    ("notes/tools.md", "# Tools\n\nSharpen the saw blades.\n"),
    ("notes/paint.md", "# Paint\n\nBlue fence, two coats.\n"),
    ("notes/van.md", "# Van\n\nTyres checked in spring.\n"),
    ("notes/seeds.md", "# Seeds\n\nBeans sprout indoors.\n"),
    ("notes/water.md", "# Water\n\nPump filter cleaned.\n"),
    ("notes/books.md", "# Books\n\nLedger kept by hand.\n"),
];

/// kb_related on one side of the planted contradiction returns the other
/// side in its top three, from both sides, with and without embeddings.
pub async fn related_returns_the_planted_contradiction_in_its_top_three<S: Storage>(s: S) {
    let at = seed(&s, &PLANTED).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let sides = [
        ("projects/orchard/overview.md", "## Delivery day"),
        ("projects/market/plan.md", "## Crates"),
    ];
    for (ours, theirs) in [(sides[0], sides[1]), (sides[1], sides[0])] {
        for mode in MODES {
            let r = ask(&s, &b, mode, ours.0, ours.1).await;
            let r = r.expect("related");
            let top: Vec<(&str, &str)> = r
                .hits
                .iter()
                .take(3)
                .map(|h| (h.path.as_str(), h.heading.as_str()))
                .collect();
            assert!(top.contains(&theirs), "{mode:?}: {top:?}");
            assert_eq!(r.commit, at.as_str());
            assert!(r.hits.iter().all(|h| h.commit == at.as_str()), "{mode:?}");
        }
    }
}

/// The nearest section is first and the scores never rise.
pub async fn related_ranks_the_nearest_first<S: Storage>(s: S) {
    let files = [
        (SOURCE, SOURCE_TEXT),
        ("notes/far.md", "# Far\n\nosprey lake swims north today\n"),
        ("notes/near.md", TWIN),
        ("notes/mid.md", "# Mid\n\nosprey crates rest beside lake\n"),
    ];
    for (mode, r) in every_mode(&s, &files, SOURCE, DELIVERY).await {
        assert_eq!(
            paths(&r),
            vec!["notes/near.md", "notes/mid.md", "notes/far.md"],
            "{mode:?}"
        );
        assert!(
            r.hits.windows(2).all(|w| w[0].score >= w[1].score),
            "{mode:?}"
        );
    }
}

/// No section of the note asked about comes back, not even a twin.
pub async fn related_never_returns_the_source_note<S: Storage>(s: S) {
    let twin = format!("{SOURCE_TEXT}\n## Again\n\nosprey crates delivery warehouse\n");
    let files = [
        (SOURCE, twin.as_str()),
        ("notes/a.md", "# A\n\nosprey crates\n"),
    ];
    for (mode, r) in every_mode(&s, &files, SOURCE, DELIVERY).await {
        assert_eq!(paths(&r), vec!["notes/a.md"], "{mode:?}");
    }
}

/// Seeds `files` beside a source and one open note that is always found,
/// and checks that only the open note and `also` come back.
async fn only_open<S: Storage>(s: &S, files: &[(&str, &str)], also: &[&str]) {
    let mut all = vec![
        (SOURCE, SOURCE_TEXT),
        ("notes/open.md", "# Open\n\nosprey crates delivery\n"),
    ];
    all.extend_from_slice(files);
    let mut want = vec!["notes/open.md"];
    want.extend_from_slice(also);
    want.sort_unstable();
    for (mode, r) in every_mode(s, &all, SOURCE, DELIVERY).await {
        let mut got = paths(&r);
        got.sort_unstable();
        assert_eq!(got, want, "{mode:?}");
    }
}

/// Another person's personal folder never comes back; one's own does.
pub async fn related_hides_another_persons_personal_folder<S: Storage>(s: S) {
    let files = [
        ("users/other-user/personal/p.md", TWIN),
        ("users/sample-user/personal/q.md", TWIN),
    ];
    only_open(&s, &files, &["users/sample-user/personal/q.md"]).await;
}

/// Another person's proposals never come back.
pub async fn related_hides_another_persons_proposals<S: Storage>(s: S) {
    only_open(&s, &[("users/other-user/proposals/2026-12.md", TWIN)], &[]).await;
}

/// Run logs never come back.
pub async fn related_skips_logs<S: Storage>(s: S) {
    only_open(&s, &[("logs/run/2026-12.md", TWIN)], &[]).await;
}

/// The caller's own proposals never come back: they are not notes.
pub async fn related_skips_the_callers_own_proposals<S: Storage>(s: S) {
    only_open(&s, &[("users/sample-user/proposals/2026-12.md", TWIN)], &[]).await;
}

/// archive/ never comes back, even when the index still holds a vector of
/// a note there.
pub async fn related_skips_archive<S: Storage>(s: S) {
    const OLD: &str = "projects/old/archive/x.md";
    let files = [
        (SOURCE, SOURCE_TEXT),
        ("notes/open.md", "# Open\n\nosprey crates delivery\n"),
        (OLD, TWIN),
    ];
    let commit = seed(&s, &files).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let stale = Vector {
        id: vector_id(OLD, 0),
        values: embed_one(TWIN),
        metadata: Meta {
            path: OLD.to_owned(),
            first_line: 1,
            last_line: 3,
            commit: commit.as_str().to_owned(),
            kind: UnitKind::Note,
        }
        .to_json(),
    };
    i.upsert(&[stale]).await.expect("upsert");
    for mode in MODES {
        let r = ask(&s, &b, mode, SOURCE, DELIVERY).await;
        let r = r.expect("related");
        assert_eq!(paths(&r), vec!["notes/open.md"], "{mode:?}");
    }
}

/// Seeds a source, an open note and `later/deep/a.md`, builds the index,
/// then applies `change` (empty: deletes the last note) and asks in every
/// mode without a new sync.
async fn after_indexing<S: Storage>(s: &S, change: &[(&str, &str)]) -> Vec<(Mode, Related)> {
    let files = [
        (SOURCE, SOURCE_TEXT),
        ("notes/open.md", "# Open\n\nosprey crates\n"),
        ("later/deep/a.md", TWIN),
    ];
    seed(s, &files).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(s, &b).await;
    if change.is_empty() {
        delete(s, "later/deep/a.md").await;
    } else {
        seed(s, change).await;
    }
    assert!(indexed_paths(&i).contains(&"later/deep/a.md".to_owned()));
    let mut out = Vec::new();
    for mode in MODES {
        let r = ask(s, &b, mode, SOURCE, DELIVERY).await;
        out.push((mode, r.expect("related")));
    }
    out
}

/// A note indexed while plain, whose folder was marked sensitive since, is
/// never returned and its text is never shown.
pub async fn related_drops_a_folder_marked_at_the_head<S: Storage>(s: S) {
    for (mode, r) in after_indexing(&s, &[("later/.sensitive", "")]).await {
        assert_eq!(paths(&r), vec!["notes/open.md"], "{mode:?}");
        assert!(!r.to_json().to_string().contains("Twin"), "{mode:?}");
    }
}

/// A note that is an encrypted file at the head is never returned, nor the
/// plain text it had when it was indexed.
pub async fn related_drops_a_note_sealed_at_the_head<S: Storage>(s: S) {
    let magic = crate::seal::SEALED_MAGIC;
    let sealed = format!("{magic}v1 osprey crates delivery warehouse\n");
    for (mode, r) in after_indexing(&s, &[("later/deep/a.md", &sealed)]).await {
        assert_eq!(paths(&r), vec!["notes/open.md"], "{mode:?}");
        assert!(!r.to_json().to_string().contains("Twin"), "{mode:?}");
    }
}

/// A note deleted since it was indexed is never returned.
pub async fn related_drops_a_note_gone_at_the_head<S: Storage>(s: S) {
    for (mode, r) in after_indexing(&s, &[]).await {
        assert_eq!(paths(&r), vec!["notes/open.md"], "{mode:?}");
    }
}

/// The heading and the snippet come from the head, not from the commit the
/// vector was made at.
pub async fn related_reads_text_at_the_head<S: Storage>(s: S) {
    let new = "# Fresh\n\nosprey crates delivery tomorrow\n";
    for (mode, r) in after_indexing(&s, &[("later/deep/a.md", new)]).await {
        let h = r.hits.iter().find(|h| h.path == "later/deep/a.md");
        let h = h.expect("the changed note");
        assert_eq!(h.heading, "# Fresh", "{mode:?}");
        assert_eq!(h.snippet, "osprey crates delivery tomorrow", "{mode:?}");
        assert_eq!(h.commit, r.commit, "{mode:?}");
    }
}

/// A vector whose section no longer starts where it did is dropped, so a
/// line of body text is never passed off as a section.
pub async fn related_drops_a_section_that_moved<S: Storage>(s: S) {
    let old = "# Note\n\npelican\n\n## Part\n\nosprey crates delivery warehouse\n";
    let new = "# Note\n\npelican\npelican\npelican\npelican\n\n## Part\n\nosprey crates delivery warehouse\n";
    seed(&s, &[(SOURCE, SOURCE_TEXT), ("notes/m.md", old)]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    seed(&s, &[("notes/m.md", new)]).await;
    for mode in MODES {
        let r = ask(&s, &b, mode, SOURCE, DELIVERY).await;
        let r = r.expect("related");
        let got: Vec<(&str, usize)> = r
            .hits
            .iter()
            .map(|h| (h.heading.as_str(), h.first_line))
            .collect();
        let want = match mode {
            Mode::Meaning => ("# Note", 1),
            Mode::Words(_) => ("## Part", 8),
        };
        assert_eq!(got, vec![want], "{mode:?}");
    }
}

/// Asks for a source that must be refused, in every mode, and checks that
/// nothing reached the embedder and no body text is in the refusal.
async fn refused<S: Storage>(
    s: &S,
    files: &[(&str, &str)],
    path: &str,
    section: &str,
) -> Vec<RelatedError> {
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    seed(s, files).await;
    sync_all(s, &b).await;
    e.seen.borrow_mut().clear();
    let mut out = Vec::new();
    for mode in MODES {
        let got = ask(s, &b, mode, path, section).await;
        let err = got.expect_err("refused");
        assert!(e.seen.borrow().is_empty(), "{mode:?}: text left the core");
        assert!(!err.to_string().contains("marmalade"), "{mode:?}: {err}");
        assert!(!format!("{err:?}").contains("marmalade"), "{mode:?}");
        out.push(err);
    }
    out
}

const SECRET: &str = "# Secret\n\n## Hidden heading\n\nquillwort marmalade 7f3e\n";

/// A section in a folder marked sensitive is never embedded or compared,
/// and the refusal names no heading of it.
pub async fn related_refuses_a_source_in_a_marked_folder<S: Storage>(s: S) {
    let files = [
        ("notes/open.md", "# Open\n\ntext\n"),
        ("vault/.sensitive", ""),
        ("vault/deep/secret.md", SECRET),
    ];
    for section in ["## Hidden heading", "## Not there"] {
        for err in refused(&s, &files, "vault/deep/secret.md", section).await {
            assert_eq!(err, RelatedError::Sensitive);
        }
    }
}

/// A source that is still an encrypted file is never embedded.
pub async fn related_refuses_a_sealed_source<S: Storage>(s: S) {
    let magic = crate::seal::SEALED_MAGIC;
    let sealed = format!("{magic}v1 x\n\n## Delivery\n\nword\n");
    let files = [
        ("notes/open.md", "# Open\n\ntext\n"),
        ("notes/sealed.md", sealed.as_str()),
    ];
    for err in refused(&s, &files, "notes/sealed.md", DELIVERY).await {
        assert_eq!(err, RelatedError::Sensitive);
    }
}

/// Another person's personal note and proposals answer exactly like a file
/// that does not exist, whatever the heading.
pub async fn related_answers_a_private_source_like_a_missing_one<S: Storage>(s: S) {
    let files = [
        ("notes/open.md", "# Open\n\ntext\n"),
        ("users/other-user/personal/p.md", SECRET),
        ("users/other-user/proposals/2026-12.md", SECRET),
    ];
    for path in [
        "users/other-user/personal/nothing.md",
        "users/other-user/personal/p.md",
        "users/other-user/personal/archive/p.md",
        "users/other-user/proposals/2026-12.md",
        "notes/nothing.md",
    ] {
        for section in ["## Hidden heading", "## Not there"] {
            for err in refused(&s, &files, path, section).await {
                assert_eq!(err, RelatedError::NotFound, "{path}");
            }
        }
    }
}

/// A note in archive/ is never indexed, so it is never embedded as a
/// source either.
pub async fn related_refuses_a_source_in_archive<S: Storage>(s: S) {
    let files = [
        ("notes/open.md", "# Open\n\ntext\n"),
        ("projects/Archive/x.md", SECRET),
    ];
    for err in refused(&s, &files, "projects/Archive/x.md", "## Hidden heading").await {
        assert_eq!(err, RelatedError::NotCompared);
    }
}

/// A missing heading lists the headings; a repeated one is refused.
pub async fn related_refuses_a_heading_missing_or_repeated<S: Storage>(s: S) {
    let files = [(
        "notes/r.md",
        "# R\n\n## Twice\n\nmarmalade\n\n## Twice\n\nmarmalade\n",
    )];
    for err in refused(&s, &files, "notes/r.md", "## Twice").await {
        let want = WriteError::HeadingRepeated { count: 2 };
        assert_eq!(err, RelatedError::Section(want));
    }
    for err in refused(&s, &files, "notes/r.md", "## None").await {
        let existing = vec!["# R".into(), "## Twice".into(), "## Twice".into()];
        let want = WriteError::HeadingMissing { existing };
        assert_eq!(err, RelatedError::Section(want));
    }
}

/// Only the section asked for is embedded, and neither the vectors nor the
/// state of the index change.
pub async fn related_sends_only_the_section_and_writes_nothing<S: Storage>(s: S) {
    let text = format!("{SOURCE_TEXT}\n## Other\n\npelican ledger\n");
    seed(&s, &[(SOURCE, &text), ("notes/a.md", TWIN)]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let vectors = i.vectors.borrow().clone();
    let state = i.state.borrow().clone();
    e.seen.borrow_mut().clear();
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    assert_eq!(paths(&r.expect("related")), vec!["notes/a.md"]);
    let seen = e.seen.borrow().clone();
    assert_eq!(seen.len(), 1, "{}", seen.len());
    assert!(seen[0].contains("osprey crates delivery warehouse"));
    assert!(!seen[0].contains("pelican"), "the rest of the note left");
    assert!(*i.vectors.borrow() == vectors && *i.state.borrow() == state);
}

/// Not configured, not built, used up: the answer comes from shared words
/// and names the reason. By meaning it names none.
pub async fn related_falls_back_to_words_and_says_so<S: Storage>(s: S) {
    seed(&s, &[(SOURCE, SOURCE_TEXT), ("notes/a.md", TWIN)]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let check = |r: Result<Related, RelatedError>, why: SearchError, words: &str| {
        let r = r.expect("related");
        assert_eq!(r.method, Method::Words, "{why:?}");
        assert_eq!(r.fallback, Some(why));
        assert_eq!(paths(&r), vec!["notes/a.md"]);
        let v = r.to_json();
        assert_eq!(v["method"], "words");
        let said = v["fallback"].as_str().unwrap_or("").to_owned();
        assert!(
            said.contains("not by meaning") && said.contains(words),
            "{said}"
        );
    };
    let free = Mode::Words(FindPlan::Free);
    let r = ask(&s, &b, free, SOURCE, DELIVERY).await;
    check(r, SearchError::NotConfigured, "not configured");
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    check(r, SearchError::NotBuilt, "not built");
    sync_all(&s, &b).await;
    e.exhausted.set(true);
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    check(r, SearchError::Exhausted, "used up or rate limited");
    e.exhausted.set(false);
    i.exhausted.set(true);
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    check(r, SearchError::Exhausted, "used up or rate limited");
    i.exhausted.set(false);
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    let r = r.expect("related");
    assert_eq!((r.method, r.fallback.clone()), (Method::Meaning, None));
    assert!(r.to_json().get("fallback").is_none());
}

/// An index whose first pass has not ended holds a part of the notes. It is
/// not used, so a part is never passed off as the base.
pub async fn related_never_uses_an_index_not_fully_built<S: Storage>(s: S) {
    let mut files = vec![(SOURCE.to_owned(), SOURCE_TEXT.to_owned())];
    files.extend((0..8).map(|n| (format!("notes/n{n}.md"), TWIN.to_owned())));
    seed(&s, &pairs(&files)).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let part = search::sync(&s, &b, 14).await.expect("sync");
    assert!(!part.done && part.embedded > 0, "{part:?}");
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    let r = r.expect("related");
    assert_eq!(r.method, Method::Words);
    assert_eq!(r.fallback, Some(SearchError::NotBuilt));
}

/// An embedder whose every call fails.
struct Broken;

impl Embedder for Broken {
    async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, SearchError> {
        Err(SearchError::Failed("the fake embedder failed"))
    }
}

/// A provider that fails for another reason, or a state that cannot be
/// read, is a refusal that points to the other tools.
pub async fn related_refuses_when_the_service_fails<S: Storage>(s: S) {
    seed(&s, &[(SOURCE, SOURCE_TEXT), ("notes/a.md", TWIN)]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let head = s.head().await.expect("head");
    let broken = Backend {
        embedder: &Broken,
        index: &i,
    };
    let source = Source {
        path: SOURCE,
        section: DELIVERY,
    };
    let plan = FindPlan::Free;
    let got = related(&s, plan, &reader(), source, &head, Some(&broken)).await;
    let want = RelatedError::Search(SearchError::Failed("the fake embedder failed"));
    assert_eq!(got, Err(want));
    i.save_state("not a state").await.expect("save");
    let got = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    let Err(RelatedError::Search(SearchError::Failed(what))) = got else {
        panic!("{got:?}");
    };
    assert!(what.contains("unreadable"), "{what}");
}

/// On the free plan a base too large to read whole is refused by words,
/// with both reasons, never answered from a part.
pub async fn related_refuses_when_words_cannot_cover_the_base<S: Storage>(s: S) {
    let mut files = vec![(SOURCE.to_owned(), SOURCE_TEXT.to_owned())];
    files.extend((0..30).map(|n| (format!("notes/n{n:02}.md"), TWIN.to_owned())));
    seed(&s, &pairs(&files)).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let got = ask(&s, &b, Mode::Words(FindPlan::Free), SOURCE, DELIVERY).await;
    let err = got.expect_err("refused");
    let want = RelatedError::Words {
        why: SearchError::NotConfigured,
        refusal: FindRefusal::TooLargeForFree,
    };
    assert_eq!(err, want);
    let text = err.to_string();
    assert!(
        text.contains("not configured") && text.contains(TOO_MANY_FOR_WORDS),
        "{text}"
    );
    // kb_related takes no area, so it never tells to make one smaller.
    assert!(!text.contains("smaller area"), "{text}");
}

/// The answer names the indexed commit and says when it is behind the head.
pub async fn related_says_when_the_index_is_behind<S: Storage>(s: S) {
    let first = seed(&s, &[(SOURCE, SOURCE_TEXT), ("notes/a.md", TWIN)]).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    let r = r.expect("related");
    assert_eq!(r.indexed_commit.as_deref(), Some(first.as_str()));
    assert!(!r.behind_head);
    let second = seed(&s, &[("notes/b.md", TWIN)]).await;
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    let r = r.expect("related");
    assert_eq!(r.indexed_commit.as_deref(), Some(first.as_str()));
    assert_eq!(r.commit, second.as_str());
    assert!(r.behind_head);
    assert_eq!(r.to_json()["behind_head"], serde_json::json!(true));
}

/// At most MAX_RELATED candidates.
pub async fn related_caps_its_candidates<S: Storage>(s: S) {
    let mut files = vec![(SOURCE.to_owned(), SOURCE_TEXT.to_owned())];
    files.extend((0..MAX_RELATED + 4).map(|n| (format!("notes/n{n}.md"), TWIN.to_owned())));
    for (mode, r) in every_mode(&s, &pairs(&files), SOURCE, DELIVERY).await {
        assert_eq!(r.hits.len(), MAX_RELATED, "{mode:?}");
        assert!(r.stopped.is_none(), "{mode:?}");
    }
}

/// Candidates deep in folders of their own cost many reads: the answer
/// stops at RELATED_MAX_LOOKS and says it is not complete.
pub async fn related_stays_within_its_reads<S: Storage>(s: S) {
    let mut files = vec![(SOURCE.to_owned(), SOURCE_TEXT.to_owned())];
    files.extend((0..5).map(|n| (format!("t{n}/a/b/c/d/e/n.md"), TWIN.to_owned())));
    seed(&s, &pairs(&files)).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    let r = r.expect("related");
    // The source costs the root, two folders and itself; each candidate six
    // folders and itself.
    assert_eq!(r.hits.len(), (RELATED_MAX_LOOKS - 4) / 7);
    assert_eq!(r.stopped, Some(Stopped::Reads));
    assert_eq!(r.to_json()["complete"], serde_json::json!(false));
    assert!(r.to_json()["stopped"].is_string());
}

/// A note in too many folders is refused before it is read: its folders
/// alone would pass the budget. A private one still answers as missing.
pub async fn related_refuses_a_source_too_deep<S: Storage>(s: S) {
    // The root and the note cost two reads; the rest are folders.
    let inside = |n: usize| format!("{}n.md", "d/".repeat(n));
    let last = inside(RELATED_SOURCE_LOOKS - 2);
    let deep = inside(RELATED_SOURCE_LOOKS - 1);
    let private = format!("users/other-user/personal/{deep}");
    let files = [
        (last.as_str(), SOURCE_TEXT),
        (deep.as_str(), SOURCE_TEXT),
        (private.as_str(), SOURCE_TEXT),
    ];
    for err in refused(&s, &files, &deep, DELIVERY).await {
        assert_eq!(err, RelatedError::TooDeep);
    }
    for err in refused(&s, &files, &private, DELIVERY).await {
        assert_eq!(err, RelatedError::NotFound);
    }
    let paid = Mode::Words(FindPlan::Paid);
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let r = ask(&s, &b, paid, &last, DELIVERY).await;
    assert!(r.is_ok(), "{r:?}");
}

/// The index gives a fixed number of vectors. When sections that never
/// come back fill it, the answer says that there may be more.
pub async fn related_says_when_the_nearest_ran_out<S: Storage>(s: S) {
    let own = "\n## Again\n\nosprey crates delivery warehouse\n".repeat(QUERY_TOP_K);
    let own = format!("{SOURCE_TEXT}{own}");
    seed(
        &s,
        &[(SOURCE, &own), ("notes/a.md", "# A\n\nosprey crates\n")],
    )
    .await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    sync_all(&s, &b).await;
    let r = ask(&s, &b, Mode::Meaning, SOURCE, DELIVERY).await;
    let r = r.expect("related");
    assert!(r.hits.is_empty(), "{r:?}");
    assert_eq!(r.stopped, Some(Stopped::Nearest));
    let v = r.to_json();
    assert_eq!(v["complete"], serde_json::json!(false));
    assert_eq!(v["stopped"], Stopped::Nearest.as_str());
}

/// A section that shares nothing with the one asked about is no
/// candidate, however few there are.
pub async fn related_drops_what_shares_nothing<S: Storage>(s: S) {
    let files = [
        (SOURCE, SOURCE_TEXT),
        ("notes/a.md", "# A\n\nosprey crates\n"),
        ("notes/hives.md", "# Hives\n\nhives face south\n"),
    ];
    for (mode, r) in every_mode(&s, &files, SOURCE, DELIVERY).await {
        assert_eq!(paths(&r), vec!["notes/a.md"], "{mode:?}");
        assert_eq!(r.stopped, None, "{mode:?}");
    }
}

/// A section longer than the embedder is sent is compared by its start
/// only, and the answer says so.
pub async fn related_says_when_the_section_was_cut<S: Storage>(s: S) {
    let long = format!(
        "{SOURCE_TEXT}{}",
        "osprey crates\n".repeat(MAX_EMBED_BYTES / 14)
    );
    for (text, cut) in [(SOURCE_TEXT, false), (long.as_str(), true)] {
        let files = [(SOURCE, text), ("notes/a.md", TWIN)];
        for (mode, r) in every_mode(&s, &files, SOURCE, DELIVERY).await {
            assert_eq!(r.section_cut, cut, "{mode:?}");
            assert_eq!(r.to_json()["section_cut"], serde_json::json!(cut));
        }
    }
}

/// On the free plan words are compared over fewer bytes than kb_find
/// reads, to stay within the CPU limit. The paid plan takes the same base.
pub async fn related_compares_few_bytes_by_words_on_the_free_plan<S: Storage>(s: S) {
    let size = usize::try_from(WORDS_FREE_SCAN_BYTES / 4).expect("size");
    let big = format!("# Big\n\n{}\n", "pelican ".repeat(size / 8));
    let files = [
        (SOURCE, SOURCE_TEXT),
        ("notes/a.md", TWIN),
        ("notes/b.md", big.as_str()),
        ("notes/c.md", big.as_str()),
        ("notes/d.md", big.as_str()),
    ];
    seed(&s, &files).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let free = Mode::Words(FindPlan::Free);
    let r = ask(&s, &b, free, SOURCE, DELIVERY).await;
    assert_eq!(paths(&r.expect("under the cap")), vec!["notes/a.md"]);
    seed(&s, &[("notes/e.md", &big)]).await;
    let err = ask(&s, &b, free, SOURCE, DELIVERY).await;
    let err = err.expect_err("over the cap");
    let want = RelatedError::Words {
        why: SearchError::NotConfigured,
        refusal: FindRefusal::OverBudget,
    };
    assert_eq!(err, want);
    assert!(err.to_string().contains(TOO_MANY_FOR_WORDS), "{err}");
    let paid = Mode::Words(FindPlan::Paid);
    let r = ask(&s, &b, paid, SOURCE, DELIVERY).await;
    assert_eq!(paths(&r.expect("paid")), vec!["notes/a.md"]);
}

/// A section with no word long enough, or in a script without spaces,
/// cannot be compared by words. The answer says so and is not complete.
pub async fn related_says_when_words_cannot_compare<S: Storage>(s: S) {
    let files = [
        ("notes/short.md", "# N\n\n## It\n\nis at 5 or 6\n"),
        (
            "notes/han.md",
            "# N\n\n## Now\n\n\u{82f9}\u{679c}\u{661f}\u{671f}\u{4e00}\u{5230}\n",
        ),
        (
            "notes/thai.md",
            "# N\n\n## Now\n\n\u{e2a}\u{e48}\u{e07}\u{e02}\u{e2d}\u{e07}\n",
        ),
        (
            "notes/arabic.md",
            "# N\n\n## Now\n\n\u{62a}\u{635}\u{644} \u{627}\u{644}\u{635}\u{646}\u{627}\u{62f}\u{64a}\u{642}\n",
        ),
    ];
    seed(&s, &files).await;
    let (e, i) = backend();
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    for plan in [FindPlan::Free, FindPlan::Paid] {
        for (path, section, stopped) in [
            ("notes/short.md", "## It", Some(Stopped::Words)),
            ("notes/han.md", "## Now", Some(Stopped::Words)),
            ("notes/thai.md", "## Now", Some(Stopped::Words)),
            ("notes/arabic.md", "## Now", None),
        ] {
            let r = ask(&s, &b, Mode::Words(plan), path, section).await;
            let r = r.expect("related");
            assert_eq!(r.stopped, stopped, "{plan:?} {path}");
            let complete = serde_json::json!(stopped.is_none());
            assert_eq!(r.to_json()["complete"], complete, "{path}");
        }
    }
}
