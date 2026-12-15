//! Tests of kb_find on the in memory store, on both plans. Every value
//! here is invented.

use crate::caller::{Caller, Scope};
use crate::find::{FREE_MAX_LOOKS, FindPlan, MAX_HIT_BYTES, MAX_HITS, PAID_LIMITS};
use crate::guard_suite::block_on;
use crate::memory::MemoryStore;
use crate::server::{Secret, ServerInfo};
use crate::storage::{
    ArchiveLimits, ArchivedFile, Change, CommitId, Entry, FileAtCommit, Storage, StorageError,
};
use crate::tools::{ToolFailure, dispatch, tool_definitions};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};

const ME: &str = "sample-user";
const NEEDLE: &str = "NEEDLE-5e2";
const PLANS: [FindPlan; 2] = [FindPlan::Free, FindPlan::Paid];

fn seed() -> Vec<(String, String)> {
    let n = NEEDLE;
    let files: Vec<(&str, String)> = vec![
        (
            "rules/org.md",
            "# Org\n\n## Absolute rules\n\n- Short rule ORG-ABS-5e2.\n".to_owned(),
        ),
        ("users/sample-user/README.md", "# Me\n".to_owned()),
        (
            "users/sample-user/notes.md",
            format!("# Notes\n\n## Log\n\n- {n} own note\n"),
        ),
        (
            "users/sample-user/personal/diary.md",
            format!("# Diary\n\n{n} own personal\n"),
        ),
        ("users/sample-user/vault/.sensitive", String::new()),
        (
            "users/sample-user/vault/v.md",
            format!("# Vault\n\n{n} vault\n"),
        ),
        (
            "users/sample-user/vault/sub/deep.md",
            format!("# Deep\n\n{n} deep in vault\n"),
        ),
        (
            "users/other-user/notes.md",
            format!("# Other\n\n{n} other shared\n"),
        ),
        (
            "users/other-user/personal/secret.md",
            format!("# Secret\n\n{n} OTHER-PERSONAL-5e2\n"),
        ),
        (
            "users/other-user/PERSONAL/upper.md",
            format!("{n} OTHER-PERSONAL-5e2 upper\n"),
        ),
        (
            "users/other-user/personal/deeper/x.md",
            format!("{n} OTHER-PERSONAL-5e2 deeper\n"),
        ),
        (
            "Users/other-user/Personal/caps.md",
            format!("{n} OTHER-PERSONAL-5e2 caps\n"),
        ),
        (
            "Users/other-user/shared.md",
            format!("{n} capital users shared\n"),
        ),
        (
            "projects/alpha/overview.md",
            format!("# Alpha\n\nIntro {n} one.\n\n## Decisions\n\n- {n} two.\n"),
        ),
        ("projects/alpha/.hidden/x.md", format!("{n} DOT-5e2\n")),
        ("projects/alpha/.dot.md", format!("{n} DOT-5e2\n")),
        (
            "projects/alpha/archive/old.md",
            format!("{n} ARCHIVED-5e2 inner\n"),
        ),
        (
            "projects/alpha/ARCHIVE/up.md",
            format!("{n} ARCHIVED-5e2 upper\n"),
        ),
        (
            "projects/alpha/sealed.md",
            format!("kb-sealed 1\n{n} SEALED-5e2\n"),
        ),
        (
            "projects/alpha/plain.txt",
            format!("{n} NOT-MARKDOWN-5e2\n"),
        ),
        ("archive/old.md", format!("# Old\n\n{n} root archive\n")),
        ("Archive/old2.md", format!("{n} capital archive\n")),
    ];
    files.into_iter().map(|(p, c)| (p.to_owned(), c)).collect()
}

fn store_with(files: &[(String, String)]) -> MemoryStore {
    let s = MemoryStore::new();
    block_on(async {
        let h = s.head().await.expect("head");
        let changes: Vec<Change> = files
            .iter()
            .map(|(p, c)| Change::Put {
                path: p.clone(),
                content: c.clone(),
            })
            .collect();
        s.commit(&h, &changes, "seed").await.expect("seed");
    });
    s
}

fn seeded() -> MemoryStore {
    store_with(&seed())
}

fn me() -> Caller {
    Caller::new(ME, Scope::Read, "test-client", "test-session-5e2").expect("caller")
}

fn server(plan: FindPlan) -> ServerInfo {
    ServerInfo {
        build: "test".to_owned(),
        credential: Some(Secret::new("x")),
        find_plan: plan,
        today: Some("2026-12-14".to_owned()),
    }
}

fn find<S: Storage>(s: &S, plan: FindPlan, args: Value) -> Result<Value, ToolFailure> {
    block_on(dispatch(s, &server(plan), &me(), "kb_find", &args))
}

fn ok<S: Storage>(s: &S, plan: FindPlan, area: &str) -> Value {
    find(s, plan, json!({ "text": NEEDLE, "area": area }))
        .unwrap_or_else(|e| panic!("{plan:?} {area}: {e}"))
}

fn paths(v: &Value) -> Vec<String> {
    v["hits"]
        .as_array()
        .expect("hits")
        .iter()
        .map(|h| h["path"].as_str().expect("path").to_owned())
        .collect()
}

fn error<S: Storage>(s: &S, plan: FindPlan, args: Value) -> String {
    match find(s, plan, args) {
        Ok(v) => panic!("{plan:?}: expected a refusal, got {v}"),
        Err(e) => e.to_json().to_string(),
    }
}

#[test]
fn find_never_returns_another_persons_personal_notes() {
    let s = seeded();
    for plan in PLANS {
        for area in ["users", "Users", "users/other-user", "Users/other-user"] {
            let v = ok(&s, plan, area);
            let text = v.to_string();
            assert!(
                !text.contains("OTHER-PERSONAL-5e2"),
                "{plan:?} {area}: {text}"
            );
            for p in paths(&v) {
                let lower = p.to_ascii_lowercase();
                assert!(
                    !(lower.starts_with("users/other-user/personal/")),
                    "{plan:?} {area}: {p}"
                );
            }
        }
        // The caller's own personal folder is searched.
        let v = ok(&s, plan, "users/sample-user");
        assert!(paths(&v).contains(&"users/sample-user/personal/diary.md".to_owned()));
        // Another person's shared notes are.
        let v = ok(&s, plan, "users/other-user");
        assert_eq!(paths(&v), vec!["users/other-user/notes.md"], "{plan:?}");
    }
}

#[test]
fn find_private_area_answers_like_a_missing_area() {
    let s = seeded();
    let h = block_on(s.head()).expect("head");
    for plan in PLANS {
        let missing = error(
            &s,
            plan,
            json!({ "text": NEEDLE, "area": "projects/nothing" }),
        );
        assert!(missing.contains("the area does not exist"), "{missing}");
        for area in [
            "users/other-user/personal",
            "users/other-user/Personal",
            "USERS/other-user/PERSONAL",
            "Users/other-user/Personal",
            "users/other-user/personal/deeper",
        ] {
            let got = error(&s, plan, json!({ "text": NEEDLE, "area": area }));
            assert_eq!(got, missing, "{plan:?} {area}");
            let at = error(
                &s,
                plan,
                json!({ "text": NEEDLE, "area": area, "at": h.as_str() }),
            );
            assert_eq!(at, missing, "{plan:?} {area} at head");
        }
        let unknown = "0".repeat(40);
        let a = error(
            &s,
            plan,
            json!({ "text": NEEDLE, "area": "users/other-user/personal", "at": unknown }),
        );
        let b = error(
            &s,
            plan,
            json!({ "text": NEEDLE, "area": "projects/nothing", "at": unknown }),
        );
        assert_eq!(a, b, "{plan:?}");
        assert!(a.contains("the commit does not exist"), "{a}");
    }
}

#[test]
fn find_searches_archive_only_when_the_area_is_in_archive() {
    let s = seeded();
    for plan in PLANS {
        let v = ok(&s, plan, "projects");
        assert!(!v.to_string().contains("ARCHIVED-5e2"), "{plan:?}: {v}");
        let v = ok(&s, plan, "projects/alpha/archive");
        assert_eq!(paths(&v), vec!["projects/alpha/archive/old.md"], "{plan:?}");
        let v = ok(&s, plan, "archive");
        assert_eq!(paths(&v), vec!["archive/old.md"], "{plan:?}");
        let v = ok(&s, plan, "Archive");
        assert_eq!(paths(&v), vec!["Archive/old2.md"], "{plan:?}");
    }
}

#[test]
fn find_skips_archive_in_any_letter_case() {
    let s = seeded();
    for plan in PLANS {
        let v = ok(&s, plan, "projects/alpha");
        assert!(
            !paths(&v).iter().any(|p| p.contains("ARCHIVE")),
            "{plan:?}: {v}"
        );
    }
}

#[test]
fn find_skips_dot_folders_and_dot_files() {
    let s = seeded();
    for plan in PLANS {
        let v = ok(&s, plan, "projects/alpha");
        assert!(!v.to_string().contains("DOT-5e2"), "{plan:?}: {v}");
        assert!(!v.to_string().contains("NOT-MARKDOWN-5e2"), "{plan:?}: {v}");
    }
}

#[test]
fn find_skips_folders_marked_sensitive_and_counts_them() {
    let s = seeded();
    for plan in PLANS {
        let v = ok(&s, plan, "users/sample-user");
        assert!(
            !paths(&v).iter().any(|p| p.contains("/vault/")),
            "{plan:?}: {v}"
        );
        assert_eq!(v["skipped_sensitive"], json!(2), "{plan:?}");
        // A marker above the area counts too.
        let v = ok(&s, plan, "users/sample-user/vault/sub");
        assert_eq!(paths(&v), Vec::<String>::new(), "{plan:?}");
        assert_eq!(v["skipped_sensitive"], json!(1), "{plan:?}");
    }
}

#[test]
fn find_skips_encrypted_files_and_counts_them() {
    let s = seeded();
    for plan in PLANS {
        let v = ok(&s, plan, "projects/alpha");
        assert!(!v.to_string().contains("SEALED-5e2"), "{plan:?}: {v}");
        assert_eq!(v["skipped_sensitive"], json!(1), "{plan:?}");
    }
}

#[test]
fn find_returns_path_heading_line_and_snippet() {
    let s = seeded();
    for plan in PLANS {
        let v = ok(&s, plan, "projects/alpha");
        assert_eq!(
            v["hits"],
            json!([
                { "path": "projects/alpha/overview.md", "heading": "# Alpha", "line": 3, "snippet": format!("Intro {NEEDLE} one.") },
                { "path": "projects/alpha/overview.md", "heading": "## Decisions", "line": 7, "snippet": format!("- {NEEDLE} two.") },
            ]),
            "{plan:?}"
        );
        assert_eq!(v["complete"], json!(true));
        assert!(v.get("stopped").is_none());
        assert_eq!(v["plan"], json!(plan.as_str()));
        assert_eq!(v["area"], json!("projects/alpha"));
        let h = block_on(s.head()).expect("head");
        assert_eq!(v["commit"], json!(h.as_str()));
        assert_eq!(v["rules_commit"], json!(h.as_str()));
        assert!(
            v["absolute_rules"].to_string().contains("ORG-ABS-5e2"),
            "{v}"
        );
        assert!(v.get("rules").is_none(), "{v}");
    }
}

#[test]
fn find_cuts_long_lines_and_headings() {
    let long = format!(
        "# {}\n\n{} {NEEDLE} {}\n",
        "h".repeat(400),
        "a".repeat(300),
        "b".repeat(300)
    );
    let s = store_with(&[("notes/long.md".to_owned(), long)]);
    for plan in PLANS {
        let v = ok(&s, plan, "notes");
        let hit = &v["hits"][0];
        let snip = hit["snippet"].as_str().expect("snippet");
        assert!(
            snip.contains(NEEDLE) && snip.starts_with("...") && snip.ends_with("..."),
            "{snip}"
        );
        assert!(
            snip.len() <= crate::find::SNIPPET_BYTES + 6,
            "{}",
            snip.len()
        );
        assert!(hit["heading"].as_str().expect("heading").len() <= crate::find::SNIPPET_BYTES + 3);
    }
}

#[test]
fn find_stops_at_the_hits_cap_and_says_so() {
    let body: String = (0..MAX_HITS + 10)
        .map(|i| format!("{NEEDLE} {i}\n"))
        .collect();
    let s = store_with(&[("notes/many.md".to_owned(), body)]);
    for plan in PLANS {
        let v = ok(&s, plan, "notes");
        assert_eq!(
            v["hits"].as_array().expect("hits").len(),
            MAX_HITS,
            "{plan:?}"
        );
        assert_eq!(v["complete"], json!(false), "{plan:?}");
        assert!(
            v["stopped"].as_str().expect("stopped").contains("cap"),
            "{v}"
        );
    }
}

#[test]
fn find_stops_at_the_bytes_cap_and_says_so() {
    let path = format!("notes/{}.md", "p".repeat(600));
    let body: String = (0..40).map(|i| format!("{NEEDLE} {i}\n")).collect();
    let s = store_with(&[(path, body)]);
    for plan in PLANS {
        let v = ok(&s, plan, "notes");
        let hits = v["hits"].as_array().expect("hits");
        assert!(hits.len() < 40, "{plan:?}: {}", hits.len());
        let bytes: usize = hits
            .iter()
            .map(|h| {
                h["path"].as_str().map_or(0, str::len)
                    + h["heading"].as_str().map_or(0, str::len)
                    + h["snippet"].as_str().map_or(0, str::len)
            })
            .sum();
        assert!(bytes <= MAX_HIT_BYTES, "{bytes}");
        assert_eq!(v["complete"], json!(false), "{plan:?}");
        assert!(
            v["stopped"].as_str().expect("stopped").contains("bytes"),
            "{v}"
        );
    }
}

/// A store that counts what kb_find asks of it.
struct Counting<'a> {
    inner: &'a MemoryStore,
    archives: Cell<usize>,
    reads: Cell<usize>,
    lists: Cell<usize>,
    limits: RefCell<Option<ArchiveLimits>>,
    over: bool,
    /// The archive ignores `keep` and returns every file.
    ignore_keep: bool,
}

impl<'a> Counting<'a> {
    fn new(inner: &'a MemoryStore) -> Self {
        Self {
            inner,
            archives: Cell::new(0),
            reads: Cell::new(0),
            lists: Cell::new(0),
            limits: RefCell::new(None),
            over: false,
            ignore_keep: false,
        }
    }
}

impl Storage for Counting<'_> {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.inner.head().await
    }
    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        self.reads.set(self.reads.get() + 1);
        self.inner.read(at, path).await
    }
    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.lists.set(self.lists.get() + 1);
        self.inner.list(at, folder).await
    }
    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        self.inner.commit(parent, changes, message).await
    }
    async fn archive(
        &self,
        at: &CommitId,
        keep: &dyn Fn(&str) -> bool,
        limits: &ArchiveLimits,
    ) -> Result<Vec<ArchivedFile>, StorageError> {
        self.archives.set(self.archives.get() + 1);
        *self.limits.borrow_mut() = Some(*limits);
        if self.over {
            return Err(StorageError::OverBudget);
        }
        if self.ignore_keep {
            return self.inner.archive(at, &|_| true, limits).await;
        }
        self.inner.archive(at, keep, limits).await
    }
}

#[test]
fn find_paid_plan_filters_the_archive_again() {
    let s = seeded();
    for area in ["users", "users/other-user", "projects/alpha"] {
        let mut c = Counting::new(&s);
        c.ignore_keep = true;
        let v = ok(&c, FindPlan::Paid, area);
        let text = v.to_string();
        for leak in ["OTHER-PERSONAL-5e2", "DOT-5e2", "ARCHIVED-5e2"] {
            assert!(!text.contains(leak), "{area}: {leak} in {text}");
        }
        for p in paths(&v) {
            assert!(p.starts_with(area), "{area}: {p}");
        }
    }
}

/// The paid limits leave one call well under half of a 128 MB isolate:
/// the packed body and the kept files, each counted twice for the copies
/// a platform may make, stay within 64 MiB.
#[test]
fn find_paid_limits_fit_half_an_isolate() {
    let l = PAID_LIMITS;
    let mib = 1024 * 1024;
    assert!(
        2 * l.max_packed_bytes + 2 * l.max_kept_bytes <= 64 * mib,
        "{l:?}"
    );
    assert!(l.max_kept_bytes <= l.max_unpacked_bytes);
}

#[test]
fn find_free_plan_reads_trees_and_blobs_and_never_the_archive() {
    let s = seeded();
    let c = Counting::new(&s);
    ok(&c, FindPlan::Free, "projects/alpha");
    assert_eq!(c.archives.get(), 0);
    assert!(c.reads.get() >= 2, "{}", c.reads.get());
    let c = Counting::new(&s);
    ok(&c, FindPlan::Paid, "projects/alpha");
    assert_eq!(c.archives.get(), 1);
    assert_eq!(*c.limits.borrow(), Some(PAID_LIMITS));
}

#[test]
fn find_paid_plan_passes_its_limits() {
    let s = seeded();
    let c = Counting::new(&s);
    ok(&c, FindPlan::Paid, "users");
    assert_eq!(*c.limits.borrow(), Some(PAID_LIMITS));
}

#[test]
fn find_paid_plan_refuses_whole_over_its_budget() {
    let s = seeded();
    let mut c = Counting::new(&s);
    c.over = true;
    let e = error(
        &c,
        FindPlan::Paid,
        json!({ "text": NEEDLE, "area": "projects" }),
    );
    assert!(e.contains("too large to search"), "{e}");
    assert!(
        e.contains("kb_outline") && e.contains("kb_read by section"),
        "{e}"
    );
    assert!(!e.contains("hits"), "{e}");
    assert!(
        e.contains("ORG-ABS-5e2"),
        "the short rules ride on the error: {e}"
    );
}

#[test]
fn find_free_plan_refuses_a_large_area_before_reading() {
    let files: Vec<(String, String)> = (0..FREE_MAX_LOOKS)
        .map(|i| (format!("big/n{i:02}.md"), format!("{NEEDLE} {i}\n")))
        .collect();
    let s = store_with(&files);
    let c = Counting::new(&s);
    let e = error(&c, FindPlan::Free, json!({ "text": NEEDLE, "area": "big" }));
    assert!(e.contains("too large for search on the free plan"), "{e}");
    assert!(
        e.contains("kb_outline") && e.contains("kb_read by section"),
        "{e}"
    );
    // Only the rules on the error were read; no note.
    let rules_reads = 2;
    assert!(c.reads.get() <= rules_reads, "{} reads", c.reads.get());
    // The paid plan searches it.
    let v = ok(&s, FindPlan::Paid, "big");
    assert_eq!(v["hits"].as_array().expect("hits").len(), FREE_MAX_LOOKS);
    // A smaller area fits the free plan: its looks stay within the limit.
    let few: Vec<(String, String)> = files.into_iter().take(FREE_MAX_LOOKS - 4).collect();
    let s = store_with(&few);
    let c = Counting::new(&s);
    ok(&c, FindPlan::Free, "big");
    assert!(c.lists.get() + c.reads.get() <= FREE_MAX_LOOKS + 4);
}

#[test]
fn find_free_plan_refuses_past_its_scan_budget() {
    let big = format!(
        "{NEEDLE}\n{}\n",
        "x".repeat(crate::find::FREE_MAX_SCAN_BYTES as usize)
    );
    let s = store_with(&[("notes/huge.md".to_owned(), big)]);
    let e = error(
        &s,
        FindPlan::Free,
        json!({ "text": NEEDLE, "area": "notes" }),
    );
    assert!(e.contains("too large to search"), "{e}");
}

#[test]
fn find_refuses_a_bad_text() {
    let s = seeded();
    let long = "x".repeat(crate::find::MAX_FIND_TEXT_BYTES + 1);
    for text in ["", "two\nlines", "tab\there", long.as_str()] {
        let e = error(
            &s,
            FindPlan::Free,
            json!({ "text": text, "area": "projects" }),
        );
        assert!(e.contains("text must hold"), "{text:?}: {e}");
    }
}

#[test]
fn find_refuses_a_bad_area() {
    let s = seeded();
    for area in [
        ".kb",
        "projects/.hidden",
        "projects//alpha",
        "projects\\alpha",
        "/projects",
    ] {
        let e = error(&s, FindPlan::Paid, json!({ "text": NEEDLE, "area": area }));
        assert!(e.contains("area refused"), "{area:?}: {e}");
    }
}

#[test]
fn find_is_shown_to_a_read_grant() {
    let names: Vec<&str> = tool_definitions(Scope::Read)
        .iter()
        .map(|t| t.name)
        .collect();
    assert!(names.contains(&"kb_find"), "{names:?}");
}

#[test]
fn find_reads_at_an_old_commit() {
    let s = seeded();
    let old = block_on(s.head()).expect("head");
    block_on(async {
        let h = s.head().await.expect("head");
        s.commit(
            &h,
            &[Change::Put {
                path: "projects/alpha/new.md".to_owned(),
                content: format!("{NEEDLE} new\n"),
            }],
            "later",
        )
        .await
        .expect("commit");
    });
    for plan in PLANS {
        let v = find(
            &s,
            plan,
            json!({ "text": NEEDLE, "area": "projects/alpha", "at": old.as_str() }),
        )
        .expect("find");
        assert!(
            !paths(&v).contains(&"projects/alpha/new.md".to_owned()),
            "{plan:?}"
        );
        assert_eq!(v["commit"], json!(old.as_str()));
        let v = ok(&s, plan, "projects/alpha");
        assert!(
            paths(&v).contains(&"projects/alpha/new.md".to_owned()),
            "{plan:?}"
        );
    }
}

#[test]
fn memory_archive_refuses_over_its_limits() {
    let s = seeded();
    let h = block_on(s.head()).expect("head");
    let tight = ArchiveLimits {
        max_packed_bytes: 10,
        ..PAID_LIMITS
    };
    let r = block_on(s.archive(&h, &|_| true, &tight));
    assert_eq!(r.err(), Some(StorageError::OverBudget));
    let few = ArchiveLimits {
        max_kept_files: 1,
        ..PAID_LIMITS
    };
    let r = block_on(s.archive(&h, &|_| true, &few));
    assert_eq!(r.err(), Some(StorageError::OverBudget));
    let all = block_on(s.archive(&h, &|_| true, &PAID_LIMITS)).expect("archive");
    assert_eq!(all.len(), seed().len());
}

/// Logs are skipped unless the area is logs/ itself or inside it.
#[test]
fn find_skips_logs_unless_the_area_is_logs() {
    let files = vec![
        (
            "projects/alpha/overview.md".to_owned(),
            format!("# Alpha\n\n{NEEDLE} note\n"),
        ),
        (
            "logs/runs/2026-12.md".to_owned(),
            format!("# runs log\n\n## Entries\n\n- {NEEDLE} LOG-5e2\n"),
        ),
    ];
    let s = store_with(&files);
    for plan in PLANS {
        let v = ok(&s, plan, "");
        assert!(!v.to_string().contains("LOG-5e2"), "{plan:?}: {v}");
        assert_eq!(paths(&v), vec!["projects/alpha/overview.md"], "{plan:?}");
        for area in ["logs", "logs/", "logs/runs"] {
            let v = ok(&s, plan, area);
            assert_eq!(paths(&v), vec!["logs/runs/2026-12.md"], "{plan:?} {area}");
        }
    }
}

/// kb_find skips every proposals folder unless the area asked for is one.
#[test]
fn find_skips_proposals_unless_the_area_is_proposals() {
    let files = vec![
        (
            "projects/alpha/overview.md".to_owned(),
            format!("# Alpha\n\n{NEEDLE} note\n"),
        ),
        (
            "users/sample-user/notes.md".to_owned(),
            format!("# Notes\n\n{NEEDLE} mine\n"),
        ),
        (
            "users/sample-user/proposals/2026-12.md".to_owned(),
            format!(
                "# Proposals\n\n## Entries\n\n- id: p-0123456789ab\n  fact:\n    {NEEDLE} PROP-5e2\n"
            ),
        ),
    ];
    let s = store_with(&files);
    for plan in PLANS {
        for area in ["", "users", "users/sample-user"] {
            let v = ok(&s, plan, area);
            assert!(!v.to_string().contains("PROP-5e2"), "{plan:?} {area}: {v}");
            assert!(
                !paths(&v).iter().any(|p| p.contains("proposals")),
                "{plan:?} {area}"
            );
        }
        let v = ok(&s, plan, "users/sample-user/proposals");
        assert_eq!(
            paths(&v),
            vec!["users/sample-user/proposals/2026-12.md"],
            "{plan:?}"
        );
    }
}

#[test]
fn find_refuses_another_persons_proposals() {
    let files = vec![
        (
            "users/sample-user/proposals/2026-12.md".to_owned(),
            format!("# Proposals\n\n{NEEDLE} OWN-PROP-5e2\n"),
        ),
        (
            "users/other-user/proposals/2026-12.md".to_owned(),
            format!("# Proposals\n\n{NEEDLE} OTHER-PROP-5e2\n"),
        ),
        (
            "Users/other-user/Proposals/2026-11.md".to_owned(),
            format!("# Proposals\n\n{NEEDLE} OTHER-PROP-5e2 caps\n"),
        ),
    ];
    let s = store_with(&files);
    for plan in PLANS {
        let missing = error(
            &s,
            plan,
            json!({ "text": NEEDLE, "area": "projects/nothing" }),
        );
        for area in [
            "users/other-user/proposals",
            "Users/other-user/Proposals",
            "USERS/other-user/PROPOSALS",
            "users/Sample-User/proposals",
        ] {
            let got = error(&s, plan, json!({ "text": NEEDLE, "area": area }));
            assert_eq!(got, missing, "{plan:?} {area}");
            assert!(!got.contains("OTHER-PROP-5e2"), "{plan:?} {area}");
        }
        let v = ok(&s, plan, "users/sample-user/proposals");
        assert_eq!(
            paths(&v),
            vec!["users/sample-user/proposals/2026-12.md"],
            "{plan:?}"
        );
    }
}
