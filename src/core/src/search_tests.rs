//! Tests of kb_search in the core, on the in memory store, embedder and
//! index. The guards that every adapter must hold are in
//! [`crate::search_suite`].

use crate::caller::{Caller, Scope};
use crate::find::FindPlan;
use crate::guard_suite::block_on;
use crate::memory::MemoryStore;
use crate::search::fake::{FakeEmbedder, MemoryIndex, embed_one};
use crate::search::{
    self, Backend, Include, IndexState, MAX_EMBED_BYTES, Meta, SearchError, sections, vector_id,
};
use crate::server::ServerInfo;
use crate::storage::{Change, CommitId, Storage};
use crate::tools::{dispatch, dispatch_with, tool_definitions};
use serde_json::{Value, json};

const ME: &str = "sample-user";

fn caller(scope: Scope) -> Caller {
    Caller::new(ME, scope, "test-client", "test-session-0001").expect("caller")
}

fn info() -> ServerInfo {
    ServerInfo {
        build: "test".to_owned(),
        credential: None,
        find_plan: FindPlan::Free,
        today: None,
    }
}

fn seeded(files: &[(&str, &str)]) -> MemoryStore {
    let s = MemoryStore::new();
    block_on(async {
        let h = s.head().await.expect("head");
        let c: Vec<Change> = files
            .iter()
            .map(|(p, c)| Change::Put {
                path: (*p).to_owned(),
                content: (*c).to_owned(),
            })
            .collect();
        s.commit(&h, &c, "seed").await.expect("seed");
    });
    s
}

fn paths(i: &MemoryIndex) -> Vec<String> {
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

#[test]
fn sections_run_to_the_next_heading_of_the_same_or_higher_level() {
    let s = sections(
        "a.md",
        "intro line\n# Title\n\n## One\n\nx\n\n### Sub\n\ny\n\n## Two\n\nz\n",
    );
    let got: Vec<(&str, usize, usize)> = s
        .iter()
        .map(|x| (x.heading.as_str(), x.first_line, x.last_line))
        .collect();
    assert_eq!(
        got,
        vec![
            ("", 1, 1),
            ("# Title", 2, 14),
            ("## One", 4, 11),
            ("### Sub", 8, 11),
            ("## Two", 12, 14),
        ]
    );
    assert!(s[3].text.contains('y') && !s[3].text.contains('z'));
}

#[test]
fn sections_ignore_headings_in_code_and_cut_long_text() {
    let long = "w ".repeat(MAX_EMBED_BYTES);
    let s = sections(
        "a.md",
        &format!("# T\n\n```\n# not a heading\n```\n\n{long}\n"),
    );
    assert_eq!(s.len(), 1);
    assert!(s[0].text.len() <= MAX_EMBED_BYTES);
}

#[test]
fn vector_ids_fit_vectorize_and_differ() {
    let a = vector_id(
        "projects/a-very-long-folder-name/with/many/levels/note.md",
        1234,
    );
    assert!(a.len() <= 64, "{a}");
    assert_ne!(vector_id("a.md", 0), vector_id("a.md", 1));
    assert_ne!(vector_id("a.md", 0), vector_id("b.md", 0));
}

#[test]
fn state_round_trips_and_holds_no_text() {
    let s = seeded(&[("notes/a.md", "# A\n\nsecret-ish text heron\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let text = i.state.borrow().clone().expect("state");
    assert!(!text.contains("heron"), "{text}");
    let st = IndexState::from_text(&text).expect("parse");
    assert_eq!(st.to_text(), text);
    assert!(st.files.contains_key("notes/a.md"));
}

#[test]
fn text_still_encrypted_is_never_embedded() {
    let sealed = format!("{}v1 something\n", crate::seal::SEALED_MAGIC);
    let s = seeded(&[("notes/a.md", "# A\n\nopen\n"), ("notes/s.md", &sealed)]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    assert!(!e.seen.borrow().iter().any(|t| t.contains("kb-sealed")));
    assert_eq!(paths(&i), vec!["notes/a.md".to_owned()]);
}

#[test]
fn an_encrypted_folder_is_never_embedded() {
    let s = crate::memory_guard_suite_encrypted::store(
        &[("notes/a.md", "# A\n\nopen\n"), ("secret/.sensitive", "")],
        "secret",
    );
    let ctx = crate::guard_suite::context();
    block_on(async {
        let req = crate::writes::WriteRequest {
            path: "secret/x.md",
            content: "# X\n\nlapwing encrypted words\n",
            expect_sha: None,
            allow_shrink: false,
        };
        crate::writes::write(&s, &ctx, req).await.expect("write");
    });
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    assert!(!e.seen.borrow().iter().any(|t| t.contains("lapwing")));
    assert_eq!(paths(&i), vec!["notes/a.md".to_owned()]);
}

#[test]
fn sync_runs_in_parts_within_its_budget() {
    let files: Vec<(String, String)> = (0..12)
        .map(|n| (format!("notes/n{n:02}.md"), format!("# N{n}\n\nword{n}\n")))
        .collect();
    let f: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    let s = seeded(&f);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let first = block_on(search::sync(&s, &b, 12)).expect("sync");
    assert!(!first.done);
    assert_eq!(first.commit, None);
    let mut runs = 1;
    loop {
        let r = block_on(search::sync(&s, &b, 12)).expect("sync");
        runs += 1;
        if r.done {
            break;
        }
        assert!(runs < 10);
    }
    assert_eq!(paths(&i).len(), 12);
    let head = block_on(s.head()).expect("head");
    let st = IndexState::from_text(&i.state.borrow().clone().expect("state")).expect("state");
    assert_eq!(st.commit.as_deref(), Some(head.as_str()));
    // Nothing changed: no new embedding.
    let calls = e.calls.get();
    let r = block_on(search::sync(&s, &b, 12)).expect("sync");
    assert!(r.done);
    assert_eq!(e.calls.get(), calls);
}

#[test]
fn rebuild_makes_the_index_again_at_any_commit() {
    let s = seeded(&[("notes/a.md", "# A\n\nfirst\n")]);
    let old = block_on(s.head()).expect("head");
    block_on(async {
        let h = s.head().await.expect("head");
        let c = [Change::Put {
            path: "notes/b.md".to_owned(),
            content: "# B\n\nsecond\n".to_owned(),
        }];
        s.commit(&h, &c, "more").await.expect("commit");
    });
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    assert_eq!(paths(&i).len(), 2);
    let r = block_on(search::rebuild(&s, &b, &old, "request-1", 100)).expect("rebuild");
    assert!(r.done);
    assert_eq!(r.commit.as_deref(), Some(old.as_str()));
    assert_eq!(paths(&i), vec!["notes/a.md".to_owned()]);
}

#[test]
fn a_bad_query_is_refused() {
    for q in ["", "   ", "a\nb", &"x".repeat(search::MAX_QUERY_BYTES + 1)] {
        assert_eq!(search::check_query(q), Err(SearchError::Query), "{q:?}");
    }
    assert_eq!(search::check_query("where is the budget"), Ok(()));
}

#[test]
fn read_grants_see_kb_search() {
    let names: Vec<&str> = tool_definitions(Scope::Read)
        .iter()
        .map(|d| d.name)
        .collect();
    assert!(names.contains(&"kb_search"), "{names:?}");
}

#[test]
fn without_search_the_tool_says_not_configured() {
    let s = seeded(&[("notes/a.md", "# A\n")]);
    let got = block_on(dispatch(
        &s,
        &info(),
        &caller(Scope::Read),
        "kb_search",
        &json!({"query": "budget"}),
    ));
    let f = got.expect_err("refused");
    let msg = f.to_json()["error"].as_str().unwrap_or("").to_owned();
    assert!(
        msg.contains("not configured") && msg.contains("kb_find"),
        "{msg}"
    );
}

#[test]
fn exhausted_refusal_carries_only_the_short_rules() {
    let s = seeded(&[("notes/a.md", "# A\n\nplover\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    e.exhausted.set(true);
    let got = block_on(dispatch_with(
        &s,
        &info(),
        &caller(Scope::Read),
        "kb_search",
        &json!({"query": "plover"}),
        Some(&b),
    ));
    let v = got.expect_err("refused").to_json();
    let msg = v["error"].as_str().unwrap_or("");
    assert!(
        msg.contains("kb_find") && msg.contains("kb_outline"),
        "{msg}"
    );
    assert!(v.get("absolute_rules").is_some());
    assert!(v.get("rules").is_none());
}

#[test]
fn search_answer_carries_rules_and_the_index_commit() {
    let s = seeded(&[
        ("notes/a.md", "# A\n\nplover nests\n"),
        (
            "rules/org.md",
            "# Org\n\n## Absolute rules\n\n- Be brief ORG-7c1.\n",
        ),
    ]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let v = block_on(dispatch_with(
        &s,
        &info(),
        &caller(Scope::Read),
        "kb_search",
        &json!({"query": "plover"}),
        Some(&b),
    ))
    .expect("answer");
    let head = block_on(s.head()).expect("head");
    assert_eq!(v["indexed_commit"], json!(head.as_str()));
    assert_eq!(v["behind_head"], json!(false));
    assert!(v["absolute_rules"].to_string().contains("ORG-7c1"), "{v}");
    assert!(v.get("rules").is_none(), "{v}");
    let hit = &v["hits"][0];
    for k in [
        "path",
        "heading",
        "first_line",
        "last_line",
        "score",
        "snippet",
    ] {
        assert!(hit.get(k).is_some(), "{k} missing in {hit}");
    }
}

#[test]
fn a_write_through_the_server_reembeds_after_its_commit() {
    let s = seeded(&[("notes/a.md", "# A\n\nold words\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let v = block_on(dispatch_with(
        &s,
        &info(),
        &caller(Scope::Write),
        "kb_write",
        &json!({"path": "notes/new.md", "content": "# New\n\ncurlew words\n", "reason": "test"}),
        Some(&b),
    ))
    .expect("write");
    assert_eq!(v["index"], json!("updated"));
    let commit = v["commit"].as_str().expect("commit").to_owned();
    let found = i
        .vectors
        .borrow()
        .values()
        .filter_map(|x| Meta::from_json(&x.metadata))
        .any(|m| m.path == "notes/new.md" && m.commit == commit);
    assert!(found);
    let a = block_on(search::search(
        &s,
        &b,
        &caller(Scope::Read),
        "curlew",
        Include::default(),
    ))
    .expect("search");
    assert_eq!(
        a.hits.first().map(|h| h.path.as_str()),
        Some("notes/new.md")
    );
}

#[test]
fn a_move_drops_the_old_path_and_embeds_the_new_one() {
    let s = seeded(&[("notes/a.md", "# A\n\ngodwit\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let v = block_on(dispatch_with(
        &s,
        &info(),
        &caller(Scope::Write),
        "kb_move",
        &json!({"from": "notes/a.md", "to": "notes/b.md", "reason": "test"}),
        Some(&b),
    ))
    .expect("move");
    assert_eq!(v["index"], json!("updated"));
    assert_eq!(paths(&i), vec!["notes/b.md".to_owned()]);
}

#[test]
fn a_failed_reembed_never_fails_the_write() {
    let s = seeded(&[("notes/a.md", "# A\n\nold\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    e.exhausted.set(true);
    let v: Value = block_on(dispatch_with(
        &s,
        &info(),
        &caller(Scope::Write),
        "kb_write",
        &json!({"path": "notes/new.md", "content": "# New\n", "reason": "test"}),
        Some(&b),
    ))
    .expect("the write lands");
    let note = v["index"].as_str().unwrap_or("");
    assert!(note.starts_with("not updated"), "{note}");
    let head = block_on(s.head()).expect("head");
    assert_eq!(v["commit"], json!(head.as_str()));
    let _ = CommitId::new(head.as_str());
}

// Review findings of slice A.

fn commit_files(s: &MemoryStore, files: &[(&str, &str)]) -> CommitId {
    block_on(async {
        let h = s.head().await.expect("head");
        let c: Vec<Change> = files
            .iter()
            .map(|(p, c)| Change::Put {
                path: (*p).to_owned(),
                content: (*c).to_owned(),
            })
            .collect();
        s.commit(&h, &c, "change").await.expect("commit")
    })
}

fn hit_paths(a: &search::Answer) -> Vec<String> {
    a.hits.iter().map(|h| h.path.clone()).collect()
}

fn find(s: &MemoryStore, b: &Backend<'_, FakeEmbedder, MemoryIndex>, q: &str) -> search::Answer {
    block_on(search::search(
        s,
        b,
        &caller(Scope::Read),
        q,
        Include::default(),
    ))
    .expect("search")
}

#[test]
fn search_drops_a_hit_sealed_at_the_head() {
    let s = seeded(&[("notes/a.md", "# A\n\nsandpiper estuary\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let sealed = format!("{}v1 something\n", crate::seal::SEALED_MAGIC);
    commit_files(&s, &[("notes/a.md", &sealed)]);
    let a = find(&s, &b, "sandpiper estuary");
    assert!(hit_paths(&a).is_empty(), "{:?}", hit_paths(&a));
    assert!(!a.to_json().to_string().contains("sandpiper"));
}

#[test]
fn search_drops_a_hit_gone_at_the_head() {
    let s = seeded(&[("notes/a.md", "# A\n\nsandpiper estuary\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    block_on(async {
        let h = s.head().await.expect("head");
        let d = Change::Delete {
            path: "notes/a.md".to_owned(),
        };
        s.commit(&h, &[d], "delete").await.expect("delete");
    });
    let a = find(&s, &b, "sandpiper estuary");
    assert!(hit_paths(&a).is_empty(), "{:?}", hit_paths(&a));
}

#[test]
fn search_reads_the_snippet_at_the_head() {
    let s = seeded(&[("notes/a.md", "# A\n\nsandpiper estuary\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let head = commit_files(&s, &[("notes/a.md", "# A\n\nsandpiper heron\n")]);
    let a = find(&s, &b, "sandpiper estuary");
    assert_eq!(hit_paths(&a), vec!["notes/a.md".to_owned()]);
    assert!(a.hits[0].snippet.contains("heron"), "{}", a.hits[0].snippet);
    assert_eq!(a.hits[0].commit, head.as_str());
}

/// Every vector id the state knows, and every id in the index, agree.
fn orphans(i: &MemoryIndex) -> Vec<String> {
    let state = IndexState::from_text(i.state.borrow().as_deref().expect("state")).expect("read");
    let known: std::collections::BTreeSet<String> = state
        .files
        .iter()
        .flat_map(|(p, e)| (0..e.sections).map(move |n| vector_id(p, n)))
        .collect();
    i.vectors
        .borrow()
        .keys()
        .filter(|k| !known.contains(*k))
        .cloned()
        .collect()
}

#[test]
fn a_partial_apply_then_a_rebuild_leaves_no_orphan() {
    let s = seeded(&[("notes/a.md", "# A\n\none\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    // More sections than the sweep of a rebuild clears.
    let long: String = (0..search::SWEEP_SECTIONS + 6)
        .map(|n| format!("## S{n}\n\nword{n}\n\n"))
        .collect();
    let at = commit_files(&s, &[("notes/a.md", &format!("# A\n\none\n\n{long}"))]);
    i.fail_save.set(true);
    let _ = block_on(search::reindex(&s, &b, &at, &["notes/a.md"]));
    i.fail_save.set(false);
    let at = commit_files(&s, &[("notes/a.md", "# A\n\none\n")]);
    block_on(search::rebuild(&s, &b, &at, "r1", 100)).expect("rebuild");
    block_on(search::sync(&s, &b, 100)).expect("sync");
    assert!(orphans(&i).is_empty(), "{:?}", orphans(&i));
}

#[test]
fn a_rebuild_sweeps_ids_a_lost_state_forgot() {
    let s = seeded(&[("notes/a.md", "# A\n\none\n\n## B\n\ntwo\n\n## C\n\nthree\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    *i.state.borrow_mut() = None;
    let at = commit_files(&s, &[("notes/a.md", "# A\n\none\n")]);
    block_on(search::rebuild(&s, &b, &at, "r1", 100)).expect("rebuild");
    block_on(search::sync(&s, &b, 100)).expect("sync");
    assert!(orphans(&i).is_empty(), "{:?}", orphans(&i));
}

#[test]
fn a_reindex_during_a_sync_pass_is_not_overwritten() {
    let s = seeded(&[
        ("notes/a.md", "# A\n\none\n"),
        ("notes/b.md", "# B\n\ntwo\n"),
        ("notes/c.md", "# C\n\nthree\n"),
        ("notes/z.md", "# Z\n\nold words\n"),
    ]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let r = block_on(search::sync(&s, &b, 10)).expect("sync");
    assert!(!r.done, "{r:?}");
    let at = commit_files(
        &s,
        &[
            ("notes/z.md", "# Z\n\nnew words\n"),
            ("notes/n.md", "# N\n\nfresh\n"),
        ],
    );
    block_on(search::reindex(&s, &b, &at, &["notes/z.md", "notes/n.md"])).expect("reindex");
    let r = block_on(search::sync(&s, &b, 100)).expect("sync");
    assert!(r.done, "{r:?}");
    let state = IndexState::from_text(i.state.borrow().as_deref().expect("state")).expect("read");
    assert_eq!(state.files["notes/z.md"].commit, at.as_str());
    assert!(
        state.files.contains_key("notes/n.md"),
        "{:?}",
        state.files.keys()
    );
    let v = i.vectors.borrow();
    let m = Meta::from_json(&v[&vector_id("notes/z.md", 0)].metadata).expect("meta");
    assert_eq!(m.commit, at.as_str());
}

/// A store that records the paths read through it.
struct Spy<'a> {
    inner: &'a MemoryStore,
    reads: std::cell::RefCell<Vec<String>>,
}

impl Storage for Spy<'_> {
    async fn head(&self) -> Result<CommitId, crate::storage::StorageError> {
        self.inner.head().await
    }
    async fn read(
        &self,
        at: &CommitId,
        path: &str,
    ) -> Result<Option<crate::storage::FileAtCommit>, crate::storage::StorageError> {
        self.reads.borrow_mut().push(path.to_owned());
        self.inner.read(at, path).await
    }
    async fn list(
        &self,
        at: &CommitId,
        folder: &str,
    ) -> Result<Vec<crate::storage::Entry>, crate::storage::StorageError> {
        self.inner.list(at, folder).await
    }
    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, crate::storage::StorageError> {
        self.inner.commit(parent, changes, message).await
    }
}

#[test]
fn a_write_reembeds_through_the_plain_store() {
    let s = seeded(&[("notes/a.md", "# A\n\none\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let plain = Spy {
        inner: &s,
        reads: std::cell::RefCell::new(Vec::new()),
    };
    let v = block_on(crate::tools::dispatch_with_plain(
        &s,
        &plain,
        &info(),
        &caller(Scope::Write),
        "kb_write",
        &json!({"path": "notes/new.md", "content": "# New\n\nplover\n", "reason": "test"}),
        Some(&b),
    ))
    .expect("write");
    assert_eq!(v["index"], json!("updated"));
    assert!(
        plain.reads.borrow().iter().any(|p| p == "notes/new.md"),
        "{:?}",
        plain.reads.borrow()
    );
}

#[test]
fn a_move_out_of_budget_leaves_no_vector_for_the_old_path() {
    let s = seeded(&[("notes/a.md", "# A\n\ngodwit\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    e.exhausted.set(true);
    let v = block_on(dispatch_with(
        &s,
        &info(),
        &caller(Scope::Write),
        "kb_move",
        &json!({"from": "notes/a.md", "to": "notes/b.md", "reason": "test"}),
        Some(&b),
    ))
    .expect("move");
    assert!(
        v["index"].as_str().unwrap_or("").starts_with("not updated"),
        "{v}"
    );
    assert!(
        !paths(&i).contains(&"notes/a.md".to_owned()),
        "{:?}",
        paths(&i)
    );
}

fn vector(id: &str, metadata: Value) -> search::Vector {
    search::Vector {
        id: id.to_owned(),
        values: vec![1.0; 4],
        metadata,
    }
}

#[test]
fn the_fake_index_holds_the_vectorize_limits() {
    let i = MemoryIndex::default();
    block_on(async {
        use crate::search::VectorIndex;
        assert!(i.query(&[1.0; 4], 50).await.is_ok());
        assert!(i.query(&[1.0; 4], 51).await.is_err(), "topK past 50");
        assert!(
            i.upsert(&[vector(&"x".repeat(64), json!({}))])
                .await
                .is_ok()
        );
        assert!(
            i.upsert(&[vector(&"x".repeat(65), json!({}))])
                .await
                .is_err(),
            "id past 64 bytes"
        );
        let big = json!({"path": "y".repeat(10 * 1024)});
        assert!(
            i.upsert(&[vector("big", big)]).await.is_err(),
            "metadata past 10 KiB"
        );
        let many: Vec<search::Vector> = (0..=search::UPSERT_BATCH)
            .map(|n| vector(&format!("v{n}"), json!({})))
            .collect();
        assert!(i.upsert(&many).await.is_err(), "upsert batch");
        let ids: Vec<String> = (0..=search::DELETE_BATCH)
            .map(|n| format!("v{n}"))
            .collect();
        assert!(i.delete(&ids).await.is_err(), "delete batch");
        assert!(
            i.delete(&ids[1..]).await.is_ok(),
            "delete batch at the limit"
        );
    });
}

// Resumable sync: a tree of many folders is walked and read over several
// runs, each within its budget.

/// A store that counts every request made through it.
struct Counting<'a> {
    inner: &'a MemoryStore,
    calls: std::cell::Cell<usize>,
}

impl<'a> Counting<'a> {
    fn new(inner: &'a MemoryStore) -> Self {
        Self {
            inner,
            calls: std::cell::Cell::new(0),
        }
    }
    fn tick(&self) {
        self.calls.set(self.calls.get() + 1);
    }
}

impl Storage for Counting<'_> {
    async fn head(&self) -> Result<CommitId, crate::storage::StorageError> {
        self.tick();
        self.inner.head().await
    }
    async fn read(
        &self,
        at: &CommitId,
        path: &str,
    ) -> Result<Option<crate::storage::FileAtCommit>, crate::storage::StorageError> {
        self.tick();
        self.inner.read(at, path).await
    }
    async fn list(
        &self,
        at: &CommitId,
        folder: &str,
    ) -> Result<Vec<crate::storage::Entry>, crate::storage::StorageError> {
        self.tick();
        self.inner.list(at, folder).await
    }
    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, crate::storage::StorageError> {
        self.inner.commit(parent, changes, message).await
    }
}

/// `folders` folders, each with one note, named area00/n.md and so on.
fn many_folders(folders: usize) -> Vec<(String, String)> {
    (0..folders)
        .map(|n| {
            (
                format!("area{n:02}/n.md"),
                format!("# Area {n}\n\nbird{n}\n"),
            )
        })
        .collect()
}

fn refs(files: &[(String, String)]) -> Vec<(&str, &str)> {
    files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect()
}

fn indexed_commit(i: &MemoryIndex) -> Option<String> {
    IndexState::from_text(i.state.borrow().as_deref()?)?.commit
}

/// One run through a counting store. Returns the report and the requests.
fn run(
    s: &MemoryStore,
    b: &Backend<'_, FakeEmbedder, MemoryIndex>,
    max: usize,
) -> (search::SyncReport, usize) {
    let c = Counting::new(s);
    let r = block_on(search::sync(&c, b, max)).expect("sync run");
    (r, c.calls.get())
}

/// Runs until the index holds the head. Every run stays within `max`.
/// Returns how many runs it took.
fn run_to_head(s: &MemoryStore, b: &Backend<'_, FakeEmbedder, MemoryIndex>, max: usize) -> usize {
    let head = block_on(s.head()).expect("head");
    for n in 1..=60 {
        let (r, calls) = run(s, b, max);
        assert!(calls <= max, "run {n} made {calls} requests, budget {max}");
        if r.commit.as_deref() == Some(head.as_str()) {
            return n;
        }
    }
    panic!("the index never reached the head");
}

#[test]
fn a_base_of_many_folders_is_indexed_over_several_runs() {
    let files = many_folders(40);
    let mut all = refs(&files);
    all.push(("README.md", "# Root\n\nrouter\n"));
    let s = seeded(&all);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let runs = run_to_head(&s, &b, 30);
    assert!(runs > 1, "a tree of 41 folders cannot fit one run of 30");
    assert_eq!(paths(&i).len(), 41);
    let head = block_on(s.head()).expect("head");
    assert_eq!(indexed_commit(&i).as_deref(), Some(head.as_str()));
    // Later runs only look at the head.
    let calls = e.calls.get();
    let (r, n) = run(&s, &b, 30);
    assert!(r.done);
    assert_eq!(n, 1);
    assert_eq!(e.calls.get(), calls);
}

#[test]
fn a_run_that_stops_in_the_walk_keeps_the_index_behind_the_head() {
    let files = many_folders(40);
    let s = seeded(&refs(&files));
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let (first, _) = run(&s, &b, 30);
    assert!(!first.done, "{first:?}");
    assert_eq!(first.commit, None);
    let v = block_on(dispatch_with(
        &s,
        &info(),
        &caller(Scope::Read),
        "kb_search",
        &json!({"query": "bird3"}),
        Some(&b),
    ))
    .expect("answer");
    assert_eq!(v["behind_head"], json!(true), "{v}");
}

#[test]
fn a_head_that_moves_mid_sync_loses_and_keeps_nothing() {
    let files = many_folders(40);
    let s = seeded(&refs(&files));
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let old = block_on(s.head()).expect("head");
    let (first, _) = run(&s, &b, 30);
    assert!(!first.done);
    // The head moves: one note changes, one goes, one is new, in a folder
    // the walk has not reached yet and in one it may have.
    let new = block_on(async {
        let c = [
            Change::Put {
                path: "area10/n.md".to_owned(),
                content: "# Area 10\n\nchanged words\n".to_owned(),
            },
            Change::Put {
                path: "area99/n.md".to_owned(),
                content: "# Area 99\n\nnew words\n".to_owned(),
            },
            Change::Delete {
                path: "area05/n.md".to_owned(),
            },
        ];
        s.commit(&old, &c, "move the head").await.expect("commit")
    });
    // The pass in progress finishes for the commit it began at, so no
    // file of that commit is missed.
    let mut finished_old = false;
    for _ in 0..30 {
        let (r, calls) = run(&s, &b, 30);
        assert!(calls <= 30);
        if r.commit.as_deref() == Some(old.as_str()) {
            finished_old = true;
            assert_eq!(paths(&i).len(), 40, "the old commit is whole");
            break;
        }
    }
    assert!(finished_old, "the pass must end at the commit it began at");
    // Then the next pass brings the index to the new head.
    run_to_head(&s, &b, 30);
    assert_eq!(indexed_commit(&i).as_deref(), Some(new.as_str()));
    let got = paths(&i);
    assert!(!got.contains(&"area05/n.md".to_owned()), "deleted file");
    assert!(got.contains(&"area99/n.md".to_owned()), "new file");
    assert_eq!(got.len(), 40);
    let v = i.vectors.borrow();
    let m = Meta::from_json(&v[&vector_id("area10/n.md", 0)].metadata).expect("meta");
    assert_eq!(m.commit, new.as_str());
    let orphan = i.vectors.borrow().len();
    assert_eq!(orphan, 40, "one vector per note and no leftovers");
}

#[test]
fn a_file_deleted_mid_sync_leaves_no_vector() {
    let files: Vec<(String, String)> = (0..3)
        .flat_map(|d| {
            (0..8).map(move |n| {
                (
                    format!("dir{d}/n{n}.md"),
                    format!("# D{d} N{n}\n\nword{d}{n}\n"),
                )
            })
        })
        .collect();
    let s = seeded(&refs(&files));
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let old = block_on(s.head()).expect("head");
    let (first, _) = run(&s, &b, 14);
    assert!(!first.done);
    let done_now = paths(&i);
    let all: Vec<String> = files.iter().map(|(p, _)| p.clone()).collect();
    let embedded = done_now.first().cloned().expect("one note is embedded");
    let waiting = all
        .iter()
        .find(|p| !done_now.contains(p))
        .cloned()
        .expect("one note is waiting");
    block_on(async {
        let c = [
            Change::Delete {
                path: embedded.clone(),
            },
            Change::Delete {
                path: waiting.clone(),
            },
        ];
        s.commit(&old, &c, "delete two").await.expect("commit");
    });
    run_to_head(&s, &b, 14);
    let got = paths(&i);
    assert_eq!(got.len(), 22);
    assert!(!got.contains(&embedded));
    assert!(!got.contains(&waiting));
    let state = IndexState::from_text(i.state.borrow().as_deref().expect("state")).expect("read");
    assert!(!state.files.contains_key(&embedded));
    assert!(!state.files.contains_key(&waiting));
}

#[test]
fn sensitive_folders_are_skipped_across_batches() {
    let mut files = many_folders(20);
    let secret = [
        ("zprivate/.sensitive", ""),
        ("zprivate/a.md", "# A\n\nkestrel one\n"),
        ("zprivate/deep/b.md", "# B\n\nkestrel two\n"),
        ("zprivate/deep/deeper/c.md", "# C\n\nkestrel three\n"),
    ];
    for (p, c) in secret {
        files.push((p.to_owned(), c.to_owned()));
    }
    // Folders listed before the marked one, so the marker is read in an
    // earlier run than the notes below it.
    files.push(("aaa/.keep".to_owned(), String::new()));
    let s = seeded(&refs(&files));
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let runs = run_to_head(&s, &b, 10);
    assert!(runs > 2, "the walk must span several runs: {runs}");
    assert!(!e.seen.borrow().iter().any(|t| t.contains("kestrel")));
    let got = paths(&i);
    assert_eq!(got.len(), 20, "{got:?}");
    assert!(got.iter().all(|p| !p.starts_with("zprivate/")));
}

#[test]
fn an_encrypted_folder_is_skipped_across_batches() {
    let files = many_folders(20);
    let mut seed = refs(&files);
    seed.push(("secret/.sensitive", ""));
    let s = crate::memory_guard_suite_encrypted::store(&seed, "secret");
    let ctx = crate::guard_suite::context();
    block_on(async {
        for p in ["secret/x.md", "secret/sub/y.md", "secret/sub/sub/z.md"] {
            let req = crate::writes::WriteRequest {
                path: p,
                content: "# X\n\nlapwing encrypted words\n",
                expect_sha: None,
                allow_shrink: false,
            };
            crate::writes::write(&s, &ctx, req).await.expect("write");
        }
    });
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let head = block_on(s.head()).expect("head");
    let mut runs = 0;
    loop {
        let r = block_on(search::sync(&s, &b, 10)).expect("sync run");
        runs += 1;
        if r.commit.as_deref() == Some(head.as_str()) {
            break;
        }
        assert!(runs < 40, "never finished");
    }
    assert!(runs > 1);
    assert!(!e.seen.borrow().iter().any(|t| t.contains("lapwing")));
    let got = paths(&i);
    assert_eq!(got.len(), 20, "{got:?}");
    assert!(got.iter().all(|p| !p.starts_with("secret/")));
}

#[test]
fn a_reindex_during_the_walk_is_not_overwritten() {
    let files = many_folders(40);
    let s = seeded(&refs(&files));
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let (first, _) = run(&s, &b, 30);
    assert!(!first.done);
    let at = commit_files(
        &s,
        &[
            ("area39/n.md", "# Area 39\n\nnew words\n"),
            ("zz/new.md", "# New\n\nfresh\n"),
        ],
    );
    block_on(search::reindex(&s, &b, &at, &["area39/n.md", "zz/new.md"])).expect("reindex");
    // Finish the pass at its own commit.
    for _ in 0..30 {
        let (r, _) = run(&s, &b, 30);
        if r.done {
            break;
        }
    }
    let state = IndexState::from_text(i.state.borrow().as_deref().expect("state")).expect("read");
    assert_eq!(state.files["area39/n.md"].commit, at.as_str());
    assert!(state.files.contains_key("zz/new.md"));
    let v = i.vectors.borrow();
    let m = Meta::from_json(&v[&vector_id("area39/n.md", 0)].metadata).expect("meta");
    assert_eq!(m.commit, at.as_str());
}

#[test]
fn a_note_written_in_an_unlisted_folder_is_not_read_at_the_old_commit() {
    let files = many_folders(40);
    let s = seeded(&refs(&files));
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let (first, _) = run(&s, &b, 30);
    assert!(!first.done);
    // Folders are taken last first, so area00 is listed in a later run.
    let at = commit_files(&s, &[("area00/n.md", "# Area 0\n\nnewer words\n")]);
    block_on(search::reindex(&s, &b, &at, &["area00/n.md"])).expect("reindex");
    for _ in 0..30 {
        let (r, _) = run(&s, &b, 30);
        if r.done {
            break;
        }
    }
    assert!(
        !e.seen.borrow().iter().any(|t| t.contains("bird0")),
        "the old text was embedded"
    );
    let state = IndexState::from_text(i.state.borrow().as_deref().expect("state")).expect("read");
    assert_eq!(state.files["area00/n.md"].commit, at.as_str());
    let v = i.vectors.borrow();
    let m = Meta::from_json(&v[&vector_id("area00/n.md", 0)].metadata).expect("meta");
    assert_eq!(m.commit, at.as_str());
}

#[test]
fn a_state_from_before_the_walk_cursor_is_still_read() {
    let text = json!({
        "version": 1,
        "commit": null,
        "files": {},
        "pass": {"target": "abc", "all": ["a.md"], "todo": ["a.md"]},
        "rebuilt_for": null,
    })
    .to_string();
    let st = IndexState::from_text(&text).expect("old form");
    let again = IndexState::from_text(&st.to_text()).expect("round trip");
    let pass = again.pass.expect("pass");
    assert_eq!(pass.todo, vec!["a.md".to_owned()]);
}

#[test]
fn a_search_says_how_far_the_sync_has_come() {
    let files = many_folders(40);
    let s = seeded(&refs(&files));
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    // Mid walk the total is not known yet.
    let (first, _) = run(&s, &b, 30);
    assert!(!first.done);
    let ask = |b: &Backend<'_, FakeEmbedder, MemoryIndex>| {
        block_on(dispatch_with(
            &s,
            &info(),
            &caller(Scope::Read),
            "kb_search",
            &json!({"query": "bird3"}),
            Some(b),
        ))
        .expect("answer")
    };
    let v = ask(&b);
    assert_eq!(v["sync"]["state"], json!("listing"), "{v}");
    assert!(v["sync"]["folders_listed"].as_u64().unwrap_or(0) > 0, "{v}");
    // Mid reading the total is known.
    let mut seen_reading = false;
    for _ in 0..30 {
        let (r, _) = run(&s, &b, 30);
        if r.done {
            break;
        }
        let v = ask(&b);
        if v["sync"]["state"] == json!("reading") {
            seen_reading = true;
            assert!(!v["sync"].to_string().contains("area"), "no path: {v}");
            let (d, t) = (&v["sync"]["files_done"], &v["sync"]["files_total"]);
            assert_eq!(t, &json!(40), "{v}");
            assert!(d.as_u64().unwrap_or(99) < 40, "{v}");
        }
    }
    assert!(seen_reading);
    let v = ask(&b);
    assert!(v.get("sync").is_none(), "{v}");
}

/// Records the bytes and the count of every call.
#[derive(Default)]
struct CallSizes {
    calls: std::cell::RefCell<Vec<(usize, usize)>>,
}

impl search::Embedder for CallSizes {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, SearchError> {
        let bytes = texts.iter().map(String::len).sum();
        self.calls.borrow_mut().push((texts.len(), bytes));
        Ok(texts.iter().map(|t| search::fake::embed_one(t)).collect())
    }
}

#[test]
fn search_caps_the_bytes_of_one_embed_call() {
    // Twelve sections of about 7 KB: far under the count cap of one call,
    // far over 32 KB together.
    let mut note = String::new();
    for n in 0..12 {
        note.push_str(&format!("## Part {n}\n\n{}\n\n", "word ".repeat(1400)));
    }
    let s = seeded(&[("notes/long.md", &note)]);
    let (e, i) = (CallSizes::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 100)).expect("sync");
    let calls = e.calls.borrow().clone();
    let total: usize = calls.iter().map(|c| c.0).sum();
    assert_eq!(total, 12, "{calls:?}");
    assert!(calls.len() >= 3, "{calls:?}");
    for (n, bytes) in &calls {
        assert!(
            *bytes <= 32 * 1024,
            "one call of {n} texts held {bytes} bytes"
        );
    }
}

#[test]
fn embed_chunks_cut_by_count_and_bytes_in_order() {
    let texts: Vec<String> = (0..9)
        .map(|n| format!("{n}{}", "x".repeat(8 * 1024 - 1)))
        .collect();
    let chunks = search::embed_chunks(&texts);
    let sizes: Vec<usize> = chunks.iter().map(|c| c.len()).collect();
    assert_eq!(sizes, vec![2, 2, 2, 2, 1]);
    let flat: Vec<&String> = chunks.iter().flat_map(|c| c.iter()).collect();
    assert_eq!(
        flat,
        texts.iter().collect::<Vec<_>>(),
        "order or content changed"
    );
    let small: Vec<String> = (0..70).map(|n| n.to_string()).collect();
    let chunks = search::embed_chunks(&small);
    let sizes: Vec<usize> = chunks.iter().map(|c| c.len()).collect();
    assert_eq!(sizes, vec![16, 16, 16, 16, 6]);
    let flat: Vec<&String> = chunks.iter().flat_map(|c| c.iter()).collect();
    assert_eq!(
        flat,
        small.iter().collect::<Vec<_>>(),
        "order or content changed"
    );
    assert!(search::embed_chunks(&[]).is_empty());
}

/// A note of `n` sections of about `bytes` bytes each.
fn sectioned(n: usize, bytes: usize) -> String {
    let mut note = String::new();
    for k in 0..n {
        note.push_str(&format!("## Part {k}\n\n{}\n\n", "w".repeat(bytes)));
    }
    note
}

/// Runs sync until the index holds the head. Every run must keep its
/// storage requests, its embed calls and the five index calls of an apply
/// within `max`. Returns how many runs it took.
fn run_counting_embeds(s: &MemoryStore, i: &MemoryIndex, max: usize) -> usize {
    let head = block_on(s.head()).expect("head");
    for n in 1..=60 {
        let e = CallSizes::default();
        let b = Backend {
            embedder: &e,
            index: i,
        };
        let c = Counting::new(s);
        let r = block_on(search::sync(&c, &b, max)).expect("sync run");
        let total = c.calls.get() + e.calls.borrow().len() + 5;
        assert!(
            total <= max,
            "run {n}: {} storage + {} embed + 5 index calls, budget {max}",
            c.calls.get(),
            e.calls.borrow().len()
        );
        if r.commit.as_deref() == Some(head.as_str()) {
            return n;
        }
    }
    panic!("the index never reached the head");
}

#[test]
fn a_big_note_after_a_small_one_never_passes_the_run_budget() {
    // The big note is 100 sections of 8 KB: about 25 embed calls, more than
    // a run of 30 can hold beside the rest. It must not push the run past
    // its budget, and the sync must still reach the head.
    let big = sectioned(100, 8000);
    let s = seeded(&[("notes/a.md", "# A\n\nsmall\n"), ("notes/b.md", &big)]);
    let i = MemoryIndex::default();
    run_counting_embeds(&s, &i, 30);
    assert!(
        paths(&i).iter().any(|p| p == "notes/a.md"),
        "{:?}",
        paths(&i)
    );
}

#[test]
fn the_embed_calls_of_the_files_read_are_reserved() {
    // Four notes of 12 sections of 7 KB: six embed calls each, and room
    // for one halving retry. A run of 21 holds one of them with its reads
    // and its index calls, never four.
    let note = sectioned(12, 7000);
    let s = seeded(&[
        ("notes/a.md", &note),
        ("notes/b.md", &note),
        ("notes/c.md", &note),
        ("notes/d.md", &note),
    ]);
    let i = MemoryIndex::default();
    let runs = run_counting_embeds(&s, &i, 21);
    assert!(runs > 1, "four notes cannot fit one run of 21");
    assert_eq!(paths(&i).len(), 4);
}

#[test]
fn a_note_too_large_for_any_run_is_skipped_and_counted() {
    let big = sectioned(100, 8000);
    let s = seeded(&[
        ("notes/a.md", "# A\n\nsmall bird\n"),
        ("notes/b.md", &big),
        ("notes/c.md", "# C\n\nsmall fish\n"),
    ]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let (r, _) = run(&s, &b, 30);
    assert!(r.done, "{r:?}");
    assert_eq!(r.skipped, 1, "{r:?}");
    // The notes after the large one are indexed, the large one is not.
    assert_eq!(paths(&i), vec!["notes/a.md", "notes/c.md"]);
    let a = find(&s, &b, "bird");
    assert_eq!(a.skipped_files, 1);
    let v = a.to_json();
    assert_eq!(v["skipped_files"], json!(1), "{v}");
    assert!(!v.to_string().contains("notes/b.md"), "no path: {v}");
    // A later run changes nothing and the count stays.
    let (r, _) = run(&s, &b, 30);
    assert!(r.done);
    assert_eq!(find(&s, &b, "bird").skipped_files, 1);
}

#[test]
fn a_base_with_no_large_note_reports_none_skipped() {
    let s = seeded(&[("notes/a.md", "# A\n\nsmall bird\n")]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    run_to_head(&s, &b, 30);
    let v = find(&s, &b, "bird").to_json();
    assert!(v.get("skipped_files").is_none(), "{v}");
}

/// `n` notes of one short section each.
fn one_section_notes(n: usize) -> MemoryStore {
    let files: Vec<(String, String)> = (0..n)
        .map(|k| (format!("notes/n{k:02}.md"), format!("# N{k}\n\nword{k}\n")))
        .collect();
    let f: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    seeded(&f)
}

/// Workers AI refused a batch of 29 Arabic sections in the 0.4.1 sync. A
/// call refused as too large is tried again once, in two halves.
#[test]
fn sync_halves_a_batch_the_embedder_refuses_as_too_large() {
    let s = one_section_notes(search::EMBED_BATCH);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    e.max_batch.set(search::EMBED_BATCH / 2);
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let r = block_on(search::sync(&s, &b, 1000)).expect("sync");
    assert!(r.done);
    assert_eq!(paths(&i).len(), search::EMBED_BATCH);
    assert_eq!(e.seen.borrow().len(), search::EMBED_BATCH);
    assert_eq!(e.calls.get(), 3, "one refused call and its two halves");
}

/// The halves are joined in order: every stored vector is the fake's
/// vector for the text of its own note, not that of another note.
#[test]
fn sync_halves_keep_every_vector_with_its_own_text() {
    let s = one_section_notes(search::EMBED_BATCH);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    e.max_batch.set(search::EMBED_BATCH / 2);
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let r = block_on(search::sync(&s, &b, 1000)).expect("sync");
    assert!(r.done);
    let seen = e.seen.borrow();
    let stored = i.vectors.borrow();
    assert_eq!(stored.len(), search::EMBED_BATCH);
    for v in stored.values() {
        let m = Meta::from_json(&v.metadata).expect("metadata");
        let k: usize = m.path[7..m.path.len() - 3]
            .trim_start_matches('n')
            .parse()
            .expect("number");
        let word = format!("word{k}");
        let text = seen
            .iter()
            .find(|t| t.split_whitespace().any(|w| w == word))
            .unwrap_or_else(|| panic!("no text with {word}"));
        assert_eq!(v.values, embed_one(text), "vector of {}", m.path);
    }
}

/// Only one retry: a half refused again fails the run, it does not split
/// on and on.
#[test]
fn a_half_refused_again_fails_the_sync() {
    let s = one_section_notes(search::EMBED_BATCH);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    e.max_batch.set(search::EMBED_BATCH / 4);
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let r = block_on(search::sync(&s, &b, 1000));
    assert!(matches!(r, Err(SearchError::Oversize)), "{r:?}");
    assert_eq!(e.calls.get(), 2);
}

/// The calls reserved for a run cover the halving retry: the refused call
/// and its two halves.
#[test]
fn the_embed_call_bound_covers_the_halving_retry() {
    assert!(search::embed_calls_bound(1, 10) >= 3);
    assert!(search::embed_calls_bound(search::EMBED_BATCH, 100) >= 3);
    assert_eq!(search::embed_calls_bound(0, 0), 0);
}

/// The batch caps stay well inside the model's 60,000 token window even
/// for dense Arabic text, at a worst case of one token per two bytes.
#[test]
fn embed_batch_caps_stay_inside_the_token_window() {
    let (count, bytes) = std::hint::black_box((search::EMBED_BATCH, search::EMBED_BATCH_BYTES));
    assert!(count <= 16, "{count}");
    assert!(bytes <= 16 * 1024, "{bytes}");
    assert!(bytes / 2 < 60_000 / 3, "{bytes}");
}

// Deletes of vector ids: only ids that were written, in batches Vectorize
// takes, counted in the run budget, and never at the cost of the progress
// the upserts made.

/// A note of exactly `n` sections.
fn note_of(n: usize) -> String {
    (0..n).map(|k| format!("## S{k}\n\nword{k}\n\n")).collect()
}

/// Every id deleted so far, in order.
fn deleted_ids(i: &MemoryIndex) -> Vec<String> {
    i.deleted.borrow().iter().flatten().cloned().collect()
}

#[test]
fn a_first_build_deletes_nothing() {
    let s = seeded(&[
        ("notes/a.md", &note_of(3)),
        ("notes/b.md", &note_of(1)),
        ("projects/c.md", &note_of(5)),
    ]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    assert_eq!(i.vectors.borrow().len(), 9);
    assert!(deleted_ids(&i).is_empty(), "{:?}", deleted_ids(&i).len());
}

#[test]
fn a_shrunk_file_deletes_exactly_its_unused_ids() {
    let s = seeded(&[("notes/a.md", &note_of(4)), ("notes/b.md", &note_of(2))]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    i.deleted.borrow_mut().clear();
    commit_files(&s, &[("notes/a.md", &note_of(1))]);
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    let mut got = deleted_ids(&i);
    got.sort();
    let mut want: Vec<String> = (1..4).map(|n| vector_id("notes/a.md", n)).collect();
    want.sort();
    assert_eq!(got, want);
    assert!(orphans(&i).is_empty(), "{:?}", orphans(&i));
}

#[test]
fn a_removed_file_deletes_all_its_ids() {
    let s = seeded(&[("notes/a.md", &note_of(3)), ("notes/b.md", &note_of(2))]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    i.deleted.borrow_mut().clear();
    block_on(async {
        let h = s.head().await.expect("head");
        let d = Change::Delete {
            path: "notes/a.md".to_owned(),
        };
        s.commit(&h, &[d], "delete").await.expect("delete");
    });
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    let mut got = deleted_ids(&i);
    got.sort();
    let mut want: Vec<String> = (0..3).map(|n| vector_id("notes/a.md", n)).collect();
    want.sort();
    assert_eq!(got, want);
    assert_eq!(paths(&i), vec!["notes/b.md".to_owned()]);
}

#[test]
fn deletes_are_batched_at_the_limit() {
    let s = seeded(&[("notes/a.md", &note_of(250))]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    commit_files(&s, &[("notes/a.md", &note_of(1))]);
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    let calls: Vec<usize> = i.deleted.borrow().iter().map(Vec::len).collect();
    assert_eq!(calls, vec![100, 100, 49], "{calls:?}");
    assert!(orphans(&i).is_empty(), "{:?}", orphans(&i).len());
}

#[test]
fn the_run_budget_counts_delete_calls() {
    let s = seeded(&[
        ("notes/a.md", &note_of(300)),
        ("notes/b.md", &note_of(300)),
        ("notes/c.md", &note_of(300)),
    ]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    let head = commit_files(
        &s,
        &[
            ("notes/a.md", &note_of(1)),
            ("notes/b.md", &note_of(1)),
            ("notes/c.md", &note_of(1)),
        ],
    );
    let max = 14;
    for n in 1..=40 {
        let c = Counting::new(&s);
        let (e0, i0) = (e.calls.get(), i.calls.get());
        let r = block_on(search::sync(&c, &b, max)).expect("sync run");
        // The load of the state is the one call a run makes before its
        // budget starts.
        let spent = c.calls.get() + (e.calls.get() - e0) + (i.calls.get() - i0) - 1;
        assert!(spent <= max, "run {n} made {spent} calls, budget {max}");
        if r.commit.as_deref() == Some(head.as_str()) && orphans(&i).is_empty() {
            assert_eq!(deleted_ids(&i).len(), 3 * 299);
            return;
        }
    }
    panic!("the deletes never finished");
}

#[test]
fn the_run_budget_counts_every_upsert_call() {
    // A run that embeds 3100 sections sends four upserts while ids of a
    // removed note are pending. The embedder may take every call its bound
    // allows, so its calls count at that bound: the run still stays within
    // its budget, however tight, and the pass still ends.
    let mut fitted = 0;
    for max in (190..=320).step_by(5) {
        let s = seeded(&[("notes/a.md", &note_of(8_000)), ("notes/b.md", &note_of(1))]);
        let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
        let b = Backend {
            embedder: &e,
            index: &i,
        };
        block_on(search::sync(&s, &b, 2_000)).expect("sync");
        let head = block_on(async {
            let h = s.head().await.expect("head");
            let c = vec![
                Change::Delete {
                    path: "notes/a.md".to_owned(),
                },
                Change::Put {
                    path: "notes/b.md".to_owned(),
                    content: note_of(3_100),
                },
            ];
            s.commit(&h, &c, "change").await.expect("commit")
        });
        let mut done = false;
        let mut embedded = 0;
        for n in 1..=60 {
            let c = Counting::new(&s);
            let (s0, i0) = (e.seen.borrow().len(), i.calls.get());
            let r = block_on(search::sync(&c, &b, max)).expect("sync run");
            let seen = e.seen.borrow();
            let texts = &seen[s0..];
            let bytes: usize = texts.iter().map(String::len).sum();
            let embeds = search::embed_calls_bound(texts.len(), bytes);
            let spent = c.calls.get() + embeds + (i.calls.get() - i0) - 1;
            assert!(spent <= max, "max {max}: run {n} made {spent} calls");
            embedded += r.embedded;
            if r.commit.as_deref() == Some(head.as_str()) && orphans(&i).is_empty() {
                done = true;
                break;
            }
        }
        assert!(done, "max {max}: the pass never ended");
        if embedded == 3_100 {
            fitted += 1;
        }
    }
    // Some budgets are large enough for the note to be indexed.
    assert!(fitted > 0, "no budget indexed the note");
}

#[test]
fn a_delete_failure_keeps_the_upserts_and_retries_the_delete() {
    let s = seeded(&[("notes/a.md", &note_of(3)), ("notes/b.md", &note_of(1))]);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    let head = commit_files(
        &s,
        &[
            ("notes/a.md", &note_of(1)),
            ("notes/b.md", "## New\n\nheron\n"),
        ],
    );
    i.fail_delete.set(true);
    assert!(block_on(search::sync(&s, &b, 2_000)).is_err());
    i.fail_delete.set(false);
    // The upserts of that run are kept: both files are indexed at the new
    // commit, so the next run embeds nothing again.
    let state = IndexState::from_text(i.state.borrow().as_deref().expect("state")).expect("read");
    assert_eq!(state.commit.as_deref(), Some(head.as_str()));
    assert!(state.pass.is_none());
    for p in ["notes/a.md", "notes/b.md"] {
        let f = &state.files[p];
        assert!(!f.sha.is_empty(), "{p}");
        assert_eq!(f.sections, 1, "{p}");
    }
    let seen = e.calls.get();
    block_on(search::sync(&s, &b, 2_000)).expect("sync");
    assert_eq!(e.calls.get(), seen, "the next run embedded again");
    // The failed delete is done by the next run.
    let mut got = deleted_ids(&i);
    got.sort();
    let mut want: Vec<String> = (1..3).map(|n| vector_id("notes/a.md", n)).collect();
    want.sort();
    assert_eq!(got, want);
    assert!(orphans(&i).is_empty(), "{:?}", orphans(&i));
}

#[test]
fn a_state_saved_without_section_counts_still_loads() {
    let old = r#"{"version":1,"commit":"c1","files":{"notes/a.md":{"sha":"s1","commit":"c1"},"notes/b.md":{"sha":"s2","sections":2,"commit":"c1"}},"pass":null,"rebuilt_for":null,"skipped":0}"#;
    let st = IndexState::from_text(old).expect("an older state loads");
    assert_eq!(st.files["notes/b.md"].sections, 2);
    assert!(st.files.contains_key("notes/a.md"));
}
