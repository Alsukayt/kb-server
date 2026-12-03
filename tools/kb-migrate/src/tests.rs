//! Tests of the migration. Every fixture is a small invented flat base in a
//! temporary folder. Each refusal is a guard: a break_ feature removes it
//! and the test of the same name as its row below must fail.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{
    Action, IDENTITIES_PATH, Options, Refusal, SCHEMA_PATH, day_text, parse_schema, plan, run,
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A temporary notes folder, removed when dropped.
struct Fx {
    dir: PathBuf,
}

const FLAT: &[(&str, &str)] = &[
    ("README.md", "# Router\n\n- [Glossary](glossary.md)\n"),
    ("glossary.md", "# Glossary\n"),
    ("preferences.md", "# Preferences\n\n- Short points.\n"),
    ("about-me.md", "# About me\n"),
    ("stack.md", "# Stack\n"),
    ("personal/diary.md", "# Diary\n"),
    ("projects/README.md", "# Projects\n"),
];

impl Fx {
    /// A plain folder, not a git clone.
    fn plain(files: &[(&str, &str)]) -> Fx {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("kb-migrate-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fx = Fx { dir };
        for (p, c) in files {
            fx.put(p, c);
        }
        fx
    }

    /// A git clone with everything committed.
    fn clone(files: &[(&str, &str)]) -> Fx {
        let fx = Fx::plain(files);
        fx.git(&["init", "-q"]);
        fx.commit_all();
        fx
    }

    fn put(&self, path: &str, content: &str) {
        let full = self.dir.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, content).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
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
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit_all(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "fixture"]);
    }

    fn opts(&self) -> Options {
        Options {
            folder: self.dir.clone(),
            login: "sample-user".to_owned(),
            provider: "github".to_owned(),
            id: "1000001".to_owned(),
            dry_run: false,
        }
    }

    /// Every file outside .git with its bytes, and every folder.
    fn snapshot(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
            for e in fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let p = e.path();
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel == ".git" {
                    continue;
                }
                if p.is_dir() {
                    out.insert(rel, None);
                    walk(root, &p, out);
                } else {
                    out.insert(rel, Some(fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.dir, &self.dir, &mut out);
        out
    }

    fn text(&self, path: &str) -> String {
        fs::read_to_string(self.dir.join(path)).unwrap()
    }

    fn commits(&self) -> usize {
        self.git(&["rev-list", "--count", "HEAD"])
            .trim()
            .parse()
            .unwrap()
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Runs the migration and checks that it refused and changed nothing.
fn refused(fx: &Fx, opts: &Options) -> Refusal {
    let before = fx.snapshot();
    let r = run(opts).expect_err("the migration should refuse");
    assert_eq!(before, fx.snapshot(), "a refusal changed the folder");
    r
}

// ---------------------------------------------------------------- guards

const GUARDS: &str = include_str!("../../../scripts/guards.txt");
const CARGO: &str = include_str!("../Cargo.toml");

#[test]
fn every_break_feature_has_a_guard_line() {
    let features: BTreeSet<&str> = CARGO
        .lines()
        .filter(|l| l.starts_with("break_"))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let listed: BTreeSet<&str> = GUARDS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.first() == Some(&"kb-migrate"))
        .filter_map(|f| f.get(1).copied())
        .collect();
    assert!(!features.is_empty());
    assert_eq!(features, listed);
}

#[test]
fn every_break_feature_enables_guard_removal() {
    for line in CARGO.lines().filter(|l| l.starts_with("break_")) {
        assert!(line.ends_with("= [\"guard-removal\"]"), "{line}");
    }
}

// ----------------------------------------------------------- the happy path

#[test]
fn migrates_a_clone_with_git_mv_and_never_commits() {
    let fx = Fx::clone(FLAT);
    let before = fx.commits();
    let actions = run(&fx.opts()).expect("migration");
    assert_eq!(fx.commits(), before, "the script must not commit");
    let moves: Vec<(&str, &str)> = actions
        .iter()
        .filter_map(|a| match a {
            Action::Move { from, to } => Some((from.as_str(), to.as_str())),
            Action::Create { .. } => None,
        })
        .collect();
    assert_eq!(
        moves,
        vec![
            ("preferences.md", "users/sample-user/preferences.md"),
            ("about-me.md", "users/sample-user/about-me.md"),
            ("stack.md", "users/sample-user/stack.md"),
            ("personal", "users/sample-user/personal"),
        ]
    );
    for (from, to) in moves {
        assert!(!fx.dir.join(from).exists(), "{from} should be gone");
        assert!(fx.dir.join(to).exists(), "{to} should exist");
    }
    // Git knows these as renames, so history follows the files.
    let status = fx.git(&["status", "--porcelain"]);
    let renames = status.lines().filter(|l| l.starts_with("R ")).count();
    assert_eq!(renames, 4, "{status}");
    // Files that are not personal stay.
    assert!(fx.dir.join("README.md").exists());
    assert!(fx.dir.join("glossary.md").exists());
    assert!(fx.dir.join("projects/README.md").exists());
}

#[test]
fn writes_the_identity_map_the_schema_file_and_a_router() {
    let fx = Fx::clone(FLAT);
    run(&fx.opts()).expect("migration");
    assert_eq!(
        fx.text(IDENTITIES_PATH),
        "version = 1\n\n[[person]]\naccount = \"github:1000001\"\nfolder = \"sample-user\"\n"
    );
    assert_eq!(fx.text(SCHEMA_PATH), "version = 1\n");
    let router = fx.text("users/sample-user/README.md");
    assert!(router.starts_with("---\ntitle: sample-user router\nupdated: "));
    for n in [
        "users/sample-user/preferences.md",
        "users/sample-user/about-me.md",
        "users/sample-user/stack.md",
        "users/sample-user/personal/diary.md",
    ] {
        assert!(
            router.contains(&format!("({n})")),
            "{n} missing from router"
        );
    }
}

#[test]
fn migrates_a_plain_folder_without_git() {
    let fx = Fx::plain(FLAT);
    run(&fx.opts()).expect("migration");
    assert!(!fx.dir.join("preferences.md").exists());
    assert!(fx.dir.join("users/sample-user/preferences.md").exists());
    assert!(fx.dir.join("users/sample-user/personal/diary.md").exists());
    assert_eq!(fx.text(SCHEMA_PATH), "version = 1\n");
    assert!(!fx.dir.join(".git").exists());
}

#[test]
fn a_base_with_no_personal_files_still_gets_a_folder_and_files() {
    let fx = Fx::clone(&[("README.md", "# Router\n")]);
    let actions = run(&fx.opts()).expect("migration");
    assert!(actions.iter().all(|a| matches!(a, Action::Create { .. })));
    assert!(fx.dir.join("users/sample-user/README.md").exists());
    assert_eq!(fx.text(SCHEMA_PATH), "version = 1\n");
}

#[test]
fn the_second_run_is_refused_as_current() {
    let fx = Fx::clone(FLAT);
    run(&fx.opts()).expect("first run");
    fx.commit_all();
    assert_eq!(refused(&fx, &fx.opts()), Refusal::AlreadyCurrent(1));
}

#[test]
fn dry_run_changes_nothing_and_lists_what_a_real_run_does() {
    let fx = Fx::clone(FLAT);
    let before = fx.snapshot();
    let status_before = fx.git(&["status", "--porcelain"]);
    let mut opts = fx.opts();
    opts.dry_run = true;
    let listed = run(&opts).expect("dry run");
    assert_eq!(before, fx.snapshot(), "the dry run changed files");
    assert_eq!(status_before, fx.git(&["status", "--porcelain"]));
    assert!(!fx.dir.join(".kb").exists());
    assert!(!fx.dir.join("users").exists());
    let done = run(&fx.opts()).expect("real run");
    assert_eq!(listed, done);
}

#[test]
fn dry_run_still_refuses() {
    let fx = Fx::clone(FLAT);
    fx.put("stray.md", "x\n");
    let mut opts = fx.opts();
    opts.dry_run = true;
    assert_eq!(refused(&fx, &opts), Refusal::Dirty);
}

// ----------------------------------------------------------- the refusals

#[test]
fn refuses_a_schema_version_that_is_current_or_newer() {
    for v in ["version = 1\n", "version = 2\n", "# note\nversion = 17\n"] {
        let fx = Fx::clone(FLAT);
        fx.put(SCHEMA_PATH, v);
        fx.commit_all();
        let want: u32 = v.trim().rsplit('=').next().unwrap().trim().parse().unwrap();
        assert_eq!(refused(&fx, &fx.opts()), Refusal::AlreadyCurrent(want));
    }
}

#[test]
fn refuses_a_schema_file_it_cannot_read() {
    for text in [
        "",
        "version = one\n",
        "version = 1\nversion = 2\n",
        "[table]\nversion = 1\n",
        "version 1\n",
    ] {
        let fx = Fx::clone(FLAT);
        fx.put(SCHEMA_PATH, text);
        fx.commit_all();
        assert_eq!(
            refused(&fx, &fx.opts()),
            Refusal::SchemaUnreadable,
            "{text:?}"
        );
    }
}

#[test]
fn refuses_a_dirty_working_tree() {
    // A changed tracked file.
    let fx = Fx::clone(FLAT);
    fx.put("stack.md", "# Stack\n\nchanged\n");
    assert_eq!(refused(&fx, &fx.opts()), Refusal::Dirty);
    // A new file that git does not know yet.
    let fx = Fx::clone(FLAT);
    fx.put("new-note.md", "x\n");
    assert_eq!(refused(&fx, &fx.opts()), Refusal::Dirty);
    // A staged change.
    let fx = Fx::clone(FLAT);
    fx.put("glossary.md", "# Glossary\n\nmore\n");
    fx.git(&["add", "-A"]);
    assert_eq!(refused(&fx, &fx.opts()), Refusal::Dirty);
}

#[test]
fn refuses_when_a_target_exists() {
    let fx = Fx::clone(&[
        ("preferences.md", "x\n"),
        ("users/sample-user/old.md", "x\n"),
    ]);
    assert_eq!(
        refused(&fx, &fx.opts()),
        Refusal::TargetExists("users/sample-user".to_owned())
    );
    let fx = Fx::clone(&[("preferences.md", "x\n"), (".kb/other.toml", "a = 1\n")]);
    assert_eq!(
        refused(&fx, &fx.opts()),
        Refusal::TargetExists(".kb".to_owned())
    );
    let fx = Fx::clone(&[("preferences.md", "x\n"), ("users", "a file\n")]);
    assert_eq!(
        refused(&fx, &fx.opts()),
        Refusal::TargetExists("users".to_owned())
    );
}

#[test]
fn refuses_a_file_to_move_that_git_does_not_track() {
    let fx = Fx::plain(&[
        ("README.md", "# Router\n"),
        (".gitignore", "preferences.md\n"),
    ]);
    fx.put("preferences.md", "# Preferences\n");
    fx.git(&["init", "-q"]);
    fx.commit_all();
    assert_eq!(fx.git(&["status", "--porcelain"]).trim(), "");
    assert_eq!(
        refused(&fx, &fx.opts()),
        Refusal::Untracked("preferences.md".to_owned())
    );
}

#[test]
fn refuses_a_login_that_is_not_one_lowercase_folder_name() {
    for login in [
        "",
        "Sample",
        "a/b",
        "..",
        "sample user",
        "sample\\user",
        "archive",
        "x\u{200b}y",
    ] {
        let fx = Fx::clone(FLAT);
        let mut opts = fx.opts();
        opts.login = login.to_owned();
        assert_eq!(refused(&fx, &opts), Refusal::BadLogin, "{login:?}");
    }
}

#[test]
fn refuses_a_provider_other_than_github() {
    for provider in ["", "gitlab", "GitHub", "github:"] {
        let fx = Fx::clone(FLAT);
        let mut opts = fx.opts();
        opts.provider = provider.to_owned();
        assert_eq!(refused(&fx, &opts), Refusal::BadProvider, "{provider:?}");
    }
}

#[test]
fn refuses_an_id_that_is_not_a_permanent_number() {
    for id in [
        "",
        "sample-user",
        "10x",
        "-5",
        "123456789012345678901",
        "1 2",
    ] {
        let fx = Fx::clone(FLAT);
        let mut opts = fx.opts();
        opts.id = id.to_owned();
        assert_eq!(refused(&fx, &opts), Refusal::BadId, "{id:?}");
    }
}

#[test]
fn refuses_a_folder_that_is_not_a_folder() {
    let fx = Fx::plain(&[]);
    let mut opts = fx.opts();
    opts.folder = fx.dir.join("missing");
    assert_eq!(plan(&opts).unwrap_err(), Refusal::NotAFolder);
}

#[test]
fn refuses_a_personal_file_that_is_a_folder() {
    let fx = Fx::clone(&[("preferences.md/inside.md", "x\n")]);
    assert_eq!(
        refused(&fx, &fx.opts()),
        Refusal::WrongKind("preferences.md".to_owned())
    );
}

// ------------------------------------------------------------ small parts

#[test]
fn schema_text_reads_one_version_line_only() {
    assert_eq!(parse_schema("version = 1\n"), Some(1));
    assert_eq!(parse_schema("# a comment\n\nversion=3"), Some(3));
    assert_eq!(parse_schema("version = 1 # no\n"), None);
    assert_eq!(parse_schema(""), None);
    assert_eq!(parse_schema("version = 1\nversion = 1\n"), None);
    assert_eq!(parse_schema("version = 99999999999\n"), None);
}

#[test]
fn day_text_counts_civil_days() {
    assert_eq!(day_text(0), "1970-01-01");
    assert_eq!(day_text(20_790), "2026-12-03");
    assert_eq!(day_text(19_782), "2024-02-29");
    assert_eq!(day_text(19_783), "2024-03-01");
}
