//! Tests of kb_related as a tool, on the in memory store, embedder and
//! index. The guards that every adapter must hold are in
//! [`crate::related_suite`].

use crate::caller::{Caller, Scope};
use crate::find::FindPlan;
use crate::guard_suite::block_on;
use crate::memory::MemoryStore;
use crate::related::{CANDIDATES_NOTE, Method, NARROW_SHARE, Related, place};
use crate::search::fake::{FakeEmbedder, MemoryIndex};
use crate::search::{self, Backend, Hit};
use crate::server::ServerInfo;
use crate::storage::{Change, CommitId, Entry, FileAtCommit, Storage, StorageError};
use crate::tools::{dispatch, dispatch_with, dispatch_with_plain, tool_definitions};
use serde_json::{Value, json};

const ORG: &str = "# Org\n\nLong prose LONG-9d2.\n\n## Absolute rules\n\n- Be brief ORG-7c1.\n";

const FILES: [(&str, &str); 3] = [
    ("notes/a.md", "# A\n\n## Day\n\nplover nests on Monday\n"),
    ("notes/b.md", "# B\n\n## When\n\nplover nests on Friday\n"),
    ("rules/org.md", ORG),
];

fn caller(scope: Scope) -> Caller {
    Caller::new("sample-user", scope, "test-client", "test-session-0001").expect("caller")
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
    block_on(crate::search_suite::seed(&s, files));
    s
}

fn args(path: &str, section: &str) -> Value {
    json!({"path": path, "section": section})
}

/// The answer or the error as JSON, by meaning or by words.
fn call(s: &MemoryStore, by_meaning: bool, args: &Value) -> Result<Value, Value> {
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let read = caller(Scope::Read);
    let got = if by_meaning {
        block_on(search::sync(s, &b, 100)).expect("sync");
        block_on(dispatch_with(
            s,
            &info(),
            &read,
            "kb_related",
            args,
            Some(&b),
        ))
    } else {
        block_on(dispatch(s, &info(), &read, "kb_related", args))
    };
    got.map_err(|f| f.to_json())
}

#[test]
fn read_grants_see_kb_related() {
    for scope in [Scope::Read, Scope::Write] {
        let defs = tool_definitions(scope);
        assert!(defs.iter().any(|d| d.name == "kb_related"), "{scope:?}");
    }
}

#[test]
fn related_answer_carries_only_the_short_rules_and_claims_nothing() {
    let s = seeded(&FILES);
    let head = block_on(s.head()).expect("head");
    for by_meaning in [true, false] {
        let got = call(&s, by_meaning, &args("notes/a.md", "## Day"));
        assert!(got.is_ok(), "{got:?}");
        let v = got.unwrap_or_default();
        assert_eq!(v["commit"], json!(head.as_str()));
        assert_eq!(v["path"], "notes/a.md");
        assert_eq!(v["section"], "## Day");
        assert_eq!(v["note"], CANDIDATES_NOTE);
        assert_eq!(v["candidates"][0]["path"], "notes/b.md", "{v}");
        for k in ["heading", "first_line", "last_line", "score", "commit"] {
            assert!(v["candidates"][0].get(k).is_some(), "{k} missing in {v}");
        }
        assert!(v["absolute_rules"].to_string().contains("ORG-7c1"), "{v}");
        assert!(v.get("rules").is_none(), "{v}");
        assert!(!v.to_string().contains("LONG-9d2"), "{v}");
    }
}

#[test]
fn related_errors_carry_the_short_rules_and_no_body_text() {
    let s = seeded(&FILES);
    for by_meaning in [true, false] {
        for a in [
            args("notes/a.md", "## Nothing"),
            args("notes/none.md", "## Day"),
            args("../a.md", "## Day"),
            args("users/other-user/personal/x.md", "## Day"),
        ] {
            let v = call(&s, by_meaning, &a).expect_err("refused");
            let text = v.to_string();
            assert_ne!(v["error"], "unknown tool");
            assert!(!text.contains("plover"), "{text}");
            assert!(text.contains("ORG-7c1"), "{text}");
            assert!(!text.contains("LONG-9d2"), "{text}");
        }
    }
}

#[test]
fn related_answers_a_private_path_with_the_words_of_kb_read() {
    let mut files = FILES.to_vec();
    files.push(("users/other-user/personal/p.md", "# P\n\n## Day\n\nx\n"));
    let s = seeded(&files);
    let private = args("users/other-user/personal/p.md", "## Day");
    let missing = args("users/other-user/personal/none.md", "## Day");
    let a = call(&s, true, &private).expect_err("refused");
    assert_eq!(a, call(&s, true, &missing).expect_err("refused"));
    let read = block_on(dispatch(
        &s,
        &info(),
        &caller(Scope::Read),
        "kb_read",
        &json!({"path": "notes/none.md"}),
    ));
    let read = read.expect_err("missing").to_json();
    assert_eq!(a["error"], read["error"]);
}

/// The notes of the second store under the head of the first.
struct SameHead<'a>(&'a MemoryStore, &'a MemoryStore);

impl Storage for SameHead<'_> {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.0.head().await
    }
    async fn read(&self, _: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        self.1.read(&self.1.head().await?, path).await
    }
    async fn list(&self, _: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.1.list(&self.1.head().await?, folder).await
    }
    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        self.0.commit(parent, changes, message).await
    }
}

/// The encrypting store would open a sealed note outside a marked folder.
/// kb_related reads notes through the plain store, so it sees the sealed
/// text and refuses.
#[test]
fn related_reads_notes_through_the_plain_store() {
    let open = seeded(&FILES);
    let sealed = format!("{}v1 something\n", crate::seal::SEALED_MAGIC);
    let mut files = FILES.to_vec();
    files[0].1 = &sealed;
    let plain = seeded(&files);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    let got = block_on(dispatch_with_plain(
        &open,
        &SameHead(&open, &plain),
        &info(),
        &caller(Scope::Read),
        "kb_related",
        &args("notes/a.md", "## Day"),
        Some(&b),
    ));
    let v = got.expect_err("refused").to_json();
    let text = v["error"].as_str().unwrap_or("");
    assert!(text.contains("encrypted"), "{text}");
    assert!(e.seen.borrow().is_empty());
}

/// A hit of one note over these lines.
fn over(first_line: usize, last_line: usize, score: f32) -> Hit {
    Hit {
        path: "notes/b.md".to_owned(),
        heading: String::new(),
        first_line,
        last_line,
        score,
        snippet: String::new(),
        commit: "c".to_owned(),
    }
}

/// What is left after the hits are placed in this order: the first line
/// and the last line of each.
fn placed(hits: &[Hit]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for h in hits {
        place(&mut out, h.clone());
    }
    out.iter().map(|h| (h.first_line, h.last_line)).collect()
}

#[test]
fn related_gives_one_place_to_sections_that_overlap() {
    assert_eq!(placed(&[over(5, 9, 0.9), over(1, 9, 0.8)]), [(5, 9)]);
    assert_eq!(placed(&[over(1, 9, 0.9), over(5, 9, 0.1)]), [(1, 9)]);
    // Sections side by side, or of two notes, keep their own places.
    let side = [over(1, 4, 0.9), over(5, 9, 0.8)];
    assert_eq!(placed(&side), [(1, 4), (5, 9)]);
    let mut other = over(1, 4, 0.8);
    other.path = "notes/c.md".to_owned();
    assert_eq!(placed(&[over(1, 4, 0.9), other]).len(), 2);
}

#[test]
fn related_shows_the_inner_section_only_when_nearly_as_near() {
    let outer = over(1, 9, 0.5);
    let near = over(5, 9, 0.5 * NARROW_SHARE + 0.01);
    let far = over(5, 9, 0.5 * NARROW_SHARE - 0.01);
    assert_eq!(placed(&[outer.clone(), near]), [(5, 9)]);
    assert_eq!(placed(&[outer, far]), [(1, 9)]);
}

#[test]
fn debug_of_related_hides_note_text() {
    let r = Related {
        path: "notes/a.md".to_owned(),
        section: "## Day".to_owned(),
        commit: "c".to_owned(),
        method: Method::Meaning,
        fallback: None,
        hits: vec![Hit {
            path: "notes/b.md".to_owned(),
            heading: "## When".to_owned(),
            first_line: 3,
            last_line: 5,
            score: 1.0,
            snippet: "plover nests".to_owned(),
            commit: "c".to_owned(),
        }],
        stopped: None,
        section_cut: false,
        indexed_commit: None,
        behind_head: false,
    };
    assert!(!format!("{r:?}").contains("plover"));
}
