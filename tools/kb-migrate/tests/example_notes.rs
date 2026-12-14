//! Tests of the example notes base, example-notes/ at the root of this
//! repository. They are here because this crate reads the schema and the
//! identity map, and because it can use both the checks and the in memory
//! store of the core.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kb_core::guard_suite::block_on;
use kb_core::memory::MemoryStore;
use kb_core::{
    Caller, Change, Scope, Secret, ServerInfo, Storage, ToolError, ToolFailure, dispatch,
};
use serde_json::{Value, json};

const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../example-notes");

/// Every file of the example, relative path with forward slashes and text.
fn example_files() -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, fs::read_to_string(&p).unwrap()));
            }
        }
    }
    let root = Path::new(EXAMPLE);
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kb-example-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Copies the example into a new git repository, committed on `day`.
/// Check 3 compares the updated field with the day of the commit, so the
/// test fixes that day instead of using today's. The test then stays green
/// when someone edits the example later in the real repository.
fn committed_copy(name: &str, day: &str) -> PathBuf {
    let dir = temp_dir(name);
    for (rel, text) in example_files() {
        let full = dir.join(&rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args([
                "-c",
                "user.name=tester",
                "-c",
                "user.email=tester@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .env("GIT_AUTHOR_DATE", format!("{day}T12:00:00+0000"))
            .env("GIT_COMMITTER_DATE", format!("{day}T12:00:00+0000"))
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "fixture"]);
    dir
}

#[test]
fn the_checks_find_nothing_in_the_example_notes() {
    let dir = committed_copy("checks", "2026-12-03");
    let report = kb_checks::run(&dir).unwrap();
    assert_eq!(report.counts(), (0, 0), "{}", report.render());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_date_check_would_notice_a_note_edited_after_its_updated_field() {
    // The same files committed later than their updated field: check 3 must
    // speak. This shows the quiet result above is not an empty check.
    let dir = committed_copy("late", "2027-01-15");
    let report = kb_checks::run(&dir).unwrap();
    let text = report.render();
    assert!(
        text.lines().any(|l| l.starts_with("3\twarn\t")),
        "check 3 said nothing: {text}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn example_paths_are_lowercase_ascii_and_notes_are_lowercase_md() {
    for (rel, _) in example_files() {
        // README.md is the one capitalised name: the name of a router.
        let shown = rel.replace("README.md", "readme.md");
        assert!(
            shown.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'/')
            }),
            "{rel}"
        );
        assert!(!rel.ends_with(".MD"), "{rel}");
    }
}
#[test]
fn the_example_holds_its_schema_version_and_one_identity() {
    let files = example_files();
    let get = |p: &str| {
        files
            .iter()
            .find(|(r, _)| r == p)
            .unwrap_or_else(|| panic!("{p} missing"))
            .1
            .clone()
    };
    assert_eq!(kb_migrate::parse_schema(&get(".kb/schema.toml")), Some(2));
    assert_eq!(
        kb_migrate::parse_schema(&get(".kb/schema.toml")),
        Some(kb_migrate::LIMITS_SCHEMA_VERSION)
    );
    // The size limits file holds the defaults, the text the migration
    // from version 1 to 2 writes.
    assert_eq!(get(".kb/limits.toml"), kb_core::limits::default_text());
    // The format the platform reads, and the same text the migration writes.
    let opts = kb_migrate::Options {
        folder: PathBuf::new(),
        login: "sample-user".to_owned(),
        provider: "github".to_owned(),
        id: "1000001".to_owned(),
        dry_run: false,
    };
    let written = kb_migrate::identities_text(&opts);
    let example: String = get(".kb/identities.toml")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(example.trim_end(), written.trim_end());
    assert!(
        files
            .iter()
            .any(|(r, _)| r == "users/sample-user/README.md")
    );
}

// ------------------------------------------------- the tools on the example

const CLIENT: &str = "test-client";
const SESSION: &str = "test-session-0001";

fn caller(folder: &str, scope: Scope) -> Caller {
    Caller::new(folder, scope, CLIENT, SESSION).expect("caller")
}

fn server() -> ServerInfo {
    ServerInfo {
        build: "kb-server example test".to_owned(),
        credential: Some(Secret::new("test-credential-value-4f2a9c")),
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
    }
}

fn loaded() -> MemoryStore {
    let store = MemoryStore::new();
    let changes: Vec<Change> = example_files()
        .into_iter()
        .map(|(path, content)| Change::Put { path, content })
        .collect();
    block_on(async {
        let head = store.head().await.unwrap();
        store
            .commit(&head, &changes, "load the example")
            .await
            .unwrap();
    });
    store
}

fn call(store: &MemoryStore, c: &Caller, tool: &str, args: Value) -> Result<Value, ToolFailure> {
    block_on(dispatch(store, &server(), c, tool, &args))
}

#[test]
fn kb_router_returns_the_root_projects_and_the_persons_router_at_one_commit() {
    let store = loaded();
    let head = block_on(store.head()).unwrap();
    let c = caller("sample-user", Scope::Read);
    let v = call(&store, &c, "kb_router", json!({})).unwrap_or_else(|f| panic!("{}", f.to_json()));
    assert_eq!(v["commit"], json!(head.as_str()));
    let paths: Vec<&str> = v["routers"]
        .as_array()
        .expect("routers")
        .iter()
        .map(|r| r["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        vec![
            "README.md",
            "projects/README.md",
            "users/sample-user/README.md"
        ]
    );
    for r in v["routers"].as_array().unwrap() {
        assert!(r["content"].as_str().unwrap().contains("# "), "{r}");
        assert!(r.get("missing").is_none(), "{r}");
    }
    // The person's rules ride on the answer.
    assert!(v["rules"].to_string().contains("Never state a fact"));
}

#[test]
fn kb_read_of_the_persons_preferences_works() {
    let store = loaded();
    let c = caller("sample-user", Scope::Read);
    let v = call(
        &store,
        &c,
        "kb_read",
        json!({ "path": "users/sample-user/preferences.md" }),
    )
    .unwrap_or_else(|f| panic!("{}", f.to_json()));
    assert!(v["content"].as_str().unwrap().contains("## Absolute rules"));
    // And the person's own private note.
    let own = call(
        &store,
        &c,
        "kb_read",
        json!({ "path": "users/sample-user/personal/notes-to-self.md" }),
    )
    .unwrap_or_else(|f| panic!("{}", f.to_json()));
    assert!(own["content"].as_str().unwrap().contains("# Notes to self"));
}

#[test]
fn another_persons_private_folder_answers_as_missing() {
    let store = loaded();
    let other = caller("visitor", Scope::Read);
    let private = "users/sample-user/personal/notes-to-self.md";
    let f = call(&store, &other, "kb_read", json!({ "path": private })).unwrap_err();
    let missing = call(
        &store,
        &other,
        "kb_read",
        json!({ "path": "notes/nothing.md" }),
    )
    .unwrap_err();
    assert_eq!(f.error, ToolError::FileNotFound);
    assert_eq!(f.to_json(), missing.to_json());
    assert!(!f.to_json().to_string().contains("thank you dinner"));
}

#[test]
fn every_note_outside_the_archive_has_title_and_updated() {
    for (rel, text) in example_files() {
        // Proposals are not notes: a month file has no frontmatter.
        if !rel.ends_with(".md")
            || rel.starts_with("archive/")
            || kb_core::path::is_proposals_path(&rel)
        {
            continue;
        }
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("---"), "{rel} has no frontmatter");
        let head: Vec<&str> = lines.take_while(|l| *l != "---").collect();
        assert!(
            head.iter().any(|l| l.starts_with("title: ")),
            "{rel} lacks title"
        );
        assert!(
            head.iter().any(|l| l.starts_with("updated: ")),
            "{rel} lacks updated"
        );
    }
}
