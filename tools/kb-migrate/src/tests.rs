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

// ------------------------------------------------------ review round findings

use crate::seam::{fail_step, fail_undo};

/// The number of steps `apply` takes on the FLAT fixture: four moves, then
/// the .sensitive marker, the router, the identity map and the schema file.
const FLAT_STEPS: usize = 8;

fn assert_undone(fx: &Fx, before: &BTreeMap<String, Option<Vec<u8>>>, n: usize, clone: bool) {
    assert_eq!(before, &fx.snapshot(), "step {n}: the base is not back");
    if clone {
        assert_eq!(
            fx.git(&["status", "--porcelain"]).trim(),
            "",
            "step {n}: git still sees changes"
        );
    }
}

#[test]
fn a_failure_on_any_step_is_undone_in_a_clone() {
    for n in 1..=FLAT_STEPS {
        let fx = Fx::clone(FLAT);
        let before = fx.snapshot();
        let _seam = fail_step(n);
        let err = run(&fx.opts()).expect_err("the injected failure should stop the run");
        let text = err.to_string();
        assert!(text.contains("undone"), "step {n}: {text}");
        assert_undone(&fx, &before, n, true);
        // The run can be repeated once the cause is gone.
        drop(_seam);
        run(&fx.opts()).unwrap_or_else(|e| panic!("step {n}: the repeat failed: {e}"));
    }
}

#[test]
fn a_failure_on_any_step_is_undone_in_a_plain_folder() {
    for n in 1..=FLAT_STEPS {
        let fx = Fx::plain(FLAT);
        let before = fx.snapshot();
        let _seam = fail_step(n);
        let err = run(&fx.opts()).expect_err("the injected failure should stop the run");
        let text = err.to_string();
        assert!(text.contains("undone"), "step {n}: {text}");
        assert_undone(&fx, &before, n, false);
        drop(_seam);
        run(&fx.opts()).unwrap_or_else(|e| panic!("step {n}: the repeat failed: {e}"));
    }
}

#[test]
fn a_failed_undo_prints_the_commands_to_restore() {
    let fx = Fx::clone(FLAT);
    let _a = fail_step(3);
    let _b = fail_undo();
    let text = run(&fx.opts()).expect_err("must fail").to_string();
    assert!(text.contains("could not be undone"), "{text}");
    assert!(text.contains("git restore --staged ."), "{text}");
    assert!(text.contains("git restore ."), "{text}");
    let fx = Fx::plain(FLAT);
    let _a = fail_step(3);
    let _b = fail_undo();
    let text = run(&fx.opts()).expect_err("must fail").to_string();
    assert!(text.contains("could not be undone"), "{text}");
    assert!(text.contains("users/sample-user/preferences.md"), "{text}");
}

#[test]
fn a_schema_file_of_version_0_does_not_block_the_migration() {
    for clone in [true, false] {
        let files: Vec<(&str, &str)> = FLAT
            .iter()
            .copied()
            .chain([(SCHEMA_PATH, "version = 0\n")])
            .collect();
        let fx = if clone {
            Fx::clone(&files)
        } else {
            Fx::plain(&files)
        };
        run(&fx.opts()).expect("a version 0 base should migrate");
        assert_eq!(fx.text(SCHEMA_PATH), "version = 1\n");
        assert!(fx.dir.join(IDENTITIES_PATH).exists());
    }
}

#[test]
fn a_kb_folder_with_more_than_the_version_0_schema_is_refused() {
    let fx = Fx::clone(&[
        ("preferences.md", "x\n"),
        (SCHEMA_PATH, "version = 0\n"),
        (".kb/other.toml", "a = 1\n"),
    ]);
    assert_eq!(
        refused(&fx, &fx.opts()),
        Refusal::TargetExists(".kb".to_owned())
    );
    let fx = Fx::clone(&[("preferences.md", "x\n"), (".kb/schema.toml/inside", "x\n")]);
    assert!(matches!(
        run(&fx.opts()),
        Err(Refusal::TargetExists(_) | Refusal::SchemaUnreadable | Refusal::Io(_))
    ));
}

#[test]
fn a_folder_inside_another_repository_is_refused() {
    let parent = Fx::plain(&[("README.md", "# Outer\n")]);
    parent.git(&["init", "-q"]);
    parent.commit_all();
    for (p, c) in FLAT {
        parent.put(&format!("notes/{p}"), c);
    }
    parent.commit_all();
    let mut opts = parent.opts();
    opts.folder = parent.dir.join("notes");
    let r = refused(&parent, &opts);
    let text = r.to_string();
    assert!(text.contains("top level"), "{text}");
    assert!(text.contains("notes repository itself"), "{text}");
    // The same folder with a dirty parent is refused the same way.
    parent.put("README.md", "# Outer\n\nchanged\n");
    let r = refused(&parent, &opts);
    assert!(r.to_string().contains("top level"));
}

/// Makes `link` point at the folder `target`: a junction on Windows, which
/// needs no special right, and a symbolic link elsewhere.
fn link_folder(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn outside_folder(fx: &Fx) -> PathBuf {
    let out = fx.dir.with_file_name(format!(
        "{}-outside",
        fx.dir.file_name().unwrap().to_string_lossy()
    ));
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out).unwrap();
    out
}

#[test]
fn refuses_a_users_folder_that_is_a_link() {
    let fx = Fx::plain(FLAT);
    let out = outside_folder(&fx);
    assert!(link_folder(&out, &fx.dir.join("users")));
    let r = run(&fx.opts()).expect_err("a users link must be refused");
    assert_eq!(r, Refusal::WrongKind("users".to_owned()));
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "wrote outside");
    assert!(fx.dir.join("preferences.md").exists());
    let _ = fs::remove_dir(fx.dir.join("users"));
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn refuses_a_person_folder_or_a_kb_folder_that_is_a_link() {
    let fx = Fx::plain(FLAT);
    let out = outside_folder(&fx);
    fs::create_dir_all(fx.dir.join("users")).unwrap();
    assert!(link_folder(&out, &fx.dir.join("users/sample-user")));
    let r = run(&fx.opts()).expect_err("a person folder link must be refused");
    assert_eq!(r, Refusal::WrongKind("users/sample-user".to_owned()));
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "wrote outside");
    let _ = fs::remove_dir(fx.dir.join("users/sample-user"));
    let fx = Fx::plain(FLAT);
    assert!(link_folder(&out, &fx.dir.join(".kb")));
    let r = run(&fx.opts()).expect_err("a .kb link must be refused");
    assert_eq!(r, Refusal::WrongKind(".kb".to_owned()));
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "wrote outside");
    let _ = fs::remove_dir(fx.dir.join(".kb"));
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn refuses_a_personal_folder_that_is_a_link() {
    let fx = Fx::plain(&[("preferences.md", "x\n")]);
    let out = outside_folder(&fx);
    fs::write(out.join("secret.md"), "x\n").unwrap();
    assert!(link_folder(&out, &fx.dir.join("personal")));
    let r = run(&fx.opts()).expect_err("a personal link must be refused");
    assert_eq!(r, Refusal::WrongKind("personal".to_owned()));
    assert!(out.join("secret.md").exists());
    let _ = fs::remove_dir(fx.dir.join("personal"));
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn refuses_a_personal_folder_that_is_a_file() {
    let fx = Fx::clone(&[("personal", "a file, not a folder\n")]);
    assert_eq!(
        refused(&fx, &fx.opts()),
        Refusal::WrongKind("personal".to_owned())
    );
}

#[test]
fn a_moved_personal_folder_gets_a_sensitive_marker() {
    let fx = Fx::clone(FLAT);
    let mut dry = fx.opts();
    dry.dry_run = true;
    let listed = run(&dry).expect("dry run");
    assert!(
        listed.contains(&Action::Create {
            path: "users/sample-user/personal/.sensitive".to_owned()
        }),
        "{listed:?}"
    );
    run(&fx.opts()).expect("migration");
    assert!(
        fx.dir
            .join("users/sample-user/personal/.sensitive")
            .is_file()
    );
}

#[test]
fn a_base_without_personal_gets_no_marker_and_an_existing_marker_stays() {
    let fx = Fx::clone(&[("preferences.md", "x\n")]);
    let listed = run(&fx.opts()).expect("migration");
    assert!(
        !listed
            .iter()
            .any(|a| matches!(a, Action::Create { path } if path.ends_with(".sensitive")))
    );
    assert!(!fx.dir.join("users/sample-user/personal").exists());
    let fx = Fx::clone(&[("personal/a.md", "x\n"), ("personal/.sensitive", "keep\n")]);
    let listed = run(&fx.opts()).expect("migration");
    assert!(
        !listed
            .iter()
            .any(|a| matches!(a, Action::Create { path } if path.ends_with(".sensitive")))
    );
    assert_eq!(fx.text("users/sample-user/personal/.sensitive"), "keep\n");
}

#[test]
fn a_dry_run_leaves_the_git_index_alone() {
    let fx = Fx::clone(FLAT);
    // Make every stat entry stale: same bytes, new modified time. A plain
    // `git status` would refresh and rewrite the index.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    for (p, c) in FLAT {
        fx.put(p, c);
    }
    let index = fx.dir.join(".git/index");
    let bytes = fs::read(&index).unwrap();
    let mtime = fs::metadata(&index).unwrap().modified().unwrap();
    let mut opts = fx.opts();
    opts.dry_run = true;
    run(&opts).expect("dry run");
    assert_eq!(bytes, fs::read(&index).unwrap(), "the index changed");
    assert_eq!(
        mtime,
        fs::metadata(&index).unwrap().modified().unwrap(),
        "the index was rewritten"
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

// Version 0.2 slice B: schema version 1 to 2.

const V1: &[(&str, &str)] = &[
    ("README.md", "# Router\n"),
    (".kb/schema.toml", "version = 1\n"),
    (".kb/identities.toml", "version = 1\n"),
];

#[test]
fn migrate2_adds_the_limits_file_and_nothing_else() {
    let fx = Fx::clone(V1);
    let before = fx.snapshot();
    let done = crate::run_limits(&fx.dir, false).expect("runs");
    assert_eq!(done.len(), 2);
    let after = fx.snapshot();
    let changed: Vec<&String> = after
        .keys()
        .filter(|k| before.get(*k) != after.get(*k))
        .collect();
    assert_eq!(changed, vec![".kb/limits.toml", ".kb/schema.toml"]);
    assert_eq!(fx.text(SCHEMA_PATH), "version = 2\n");
    assert_eq!(
        kb_core::limits::parse(&fx.text(crate::LIMITS_PATH)),
        Ok(kb_core::limits::DEFAULT)
    );
    assert_eq!(fx.commits(), 1, "never commits");
}

#[test]
fn migrate2_dry_run_changes_nothing() {
    let fx = Fx::clone(V1);
    let before = fx.snapshot();
    assert_eq!(crate::run_limits(&fx.dir, true).expect("plans").len(), 2);
    assert_eq!(before, fx.snapshot());
}

fn refused2(fx: &Fx) -> Refusal {
    let before = fx.snapshot();
    let r = crate::run_limits(&fx.dir, false).expect_err("the migration should refuse");
    assert_eq!(before, fx.snapshot(), "a refusal changed the folder");
    r
}

#[test]
fn migrate2_refuses_a_version_other_than_1() {
    for (v, want) in [
        ("version = 2\n", Refusal::AlreadyCurrent(2)),
        ("version = 0\n", Refusal::SchemaUnreadable),
    ] {
        let fx = Fx::clone(&[("README.md", "# Router\n"), (".kb/schema.toml", v)]);
        assert_eq!(refused2(&fx), want, "{v}");
    }
    let fx = Fx::clone(&[("README.md", "# Router\n")]);
    assert_eq!(refused2(&fx), Refusal::SchemaUnreadable);
}

#[test]
fn migrate2_refuses_an_existing_limits_file() {
    let mut files = V1.to_vec();
    files.push((".kb/limits.toml", "# mine\n"));
    let fx = Fx::clone(&files);
    assert_eq!(
        refused2(&fx),
        Refusal::TargetExists(".kb/limits.toml".to_owned())
    );
}

#[test]
fn migrate2_refuses_a_dirty_working_tree() {
    let fx = Fx::clone(V1);
    fx.put("README.md", "# Router changed\n");
    assert_eq!(refused2(&fx), Refusal::Dirty);
}

#[test]
fn migrate2_failure_is_undone() {
    for n in 1..=2 {
        let fx = Fx::clone(V1);
        let before = fx.snapshot();
        let _seam = crate::seam::fail_step(n);
        let r = crate::run_limits(&fx.dir, false).expect_err("fails");
        assert!(
            matches!(r, Refusal::ApplyFailed { undone: true, .. }),
            "{r:?}"
        );
        assert_eq!(before, fx.snapshot(), "step {n}");
    }
}

#[test]
fn migrate2_writes_the_log_limits() {
    let fx = Fx::clone(V1);
    crate::run_limits(&fx.dir, false).expect("runs");
    let text = fx.text(crate::LIMITS_PATH);
    assert!(text.contains("\nlog_warn_bytes = 65536\n"), "{text}");
    assert!(text.contains("\nlog_max_bytes = 131072\n"), "{text}");
}

// Notes that still name the old paths, and the second run.

fn dry(fx: &Fx) -> Options {
    let mut o = fx.opts();
    o.dry_run = true;
    o
}

/// `file:line from` for each old path listed.
fn named(list: &[crate::OldPath]) -> Vec<String> {
    list.iter()
        .map(|o| format!("{}:{} {}", o.file, o.line, o.from))
        .collect()
}

/// The old paths a dry run lists for one line in guide.md.
fn named_in(line: &str) -> Vec<String> {
    let mut files = FLAT.to_vec();
    files.push(("guide.md", line));
    let fx = Fx::plain(&files);
    let done = crate::migrate(&dry(&fx)).expect("dry run");
    done.old_paths.into_iter().map(|o| o.from).collect()
}

#[test]
fn old_paths_are_listed_with_file_and_line() {
    let mut files = FLAT.to_vec();
    files.push((
        "guide.md",
        "# Guide\n\nTone: [tone](preferences.md#tone).\nTools: `stack.md` and\nabout-me.md, then personal/diary.md.\n",
    ));
    files.push(("projects/boat/overview.md", "See ../../about-me.md\n"));
    files.push(("personal/plan.md", "Read stack.md\n"));
    let guide = [
        "guide.md:3 preferences.md",
        "guide.md:4 stack.md",
        "guide.md:5 about-me.md",
        "guide.md:5 personal/diary.md",
    ];
    let fx = Fx::clone(&files);
    let before = fx.snapshot();
    let listed = crate::migrate(&dry(&fx)).expect("dry run");
    let mut want = guide.to_vec();
    want.extend([
        "personal/plan.md:1 stack.md",
        "projects/boat/overview.md:1 about-me.md",
    ]);
    assert_eq!(named(&listed.old_paths), want);
    assert_eq!(before, fx.snapshot(), "the list must change nothing");
    // After the move the same places, at the paths the files have now.
    let done = crate::migrate(&fx.opts()).expect("migration");
    let mut want = guide.to_vec();
    want.extend([
        "projects/boat/overview.md:1 about-me.md",
        "users/sample-user/personal/plan.md:1 stack.md",
    ]);
    assert_eq!(named(&done.old_paths), want);
    assert_eq!(done.old_paths[3].to, "users/sample-user/personal/diary.md");
    assert!(done.unread.is_empty());
    // Listed, never rewritten.
    assert_eq!(fx.text("guide.md"), files[files.len() - 3].1);
}

#[test]
fn old_paths_are_found_in_every_form() {
    for (line, want) in [
        ("[a](stack.md)", "stack.md"),
        ("[a](<stack.md>)", "stack.md"),
        ("[a](./stack.md \"Tools\")", "stack.md"),
        ("[a](/stack.md)", "stack.md"),
        ("[a]: stack.md", "stack.md"),
        ("[[stack]]", "stack.md"),
        ("[[stack.md|tools]]", "stack.md"),
        ("![[stack#Phone]]", "stack.md"),
        ("| [[stack\\|tools]] |", "stack.md"),
        ("| [[stack.md\\|tools]] |", "stack.md"),
        ("Read __stack.md__ first", "stack.md"),
        ("Read ~~stack.md~~ never", "stack.md"),
        ("[[personal/diary]]", "personal/diary"),
        ("`stack.md`", "stack.md"),
        ("`cat stack.md`", "stack.md"),
        ("`personal`", "personal"),
        ("[a](personal/)", "personal"),
        ("Read stack.md.", "stack.md"),
        ("Read **stack.md**, then _stack.md_", "stack.md"),
        ("(stack.md)", "stack.md"),
        ("@stack.md", "stack.md"),
        ("اقرأ stack.md، ثم وstack.md", "stack.md"),
        ("Keep it in personal/ only", "personal"),
        ("Keep it in personal/diary.", "personal/diary"),
        ("Gone: personal/lost.md", "personal/lost.md"),
        ("    stack.md", "stack.md"),
        ("personal\\diary.md", "personal/diary.md"),
    ] {
        assert_eq!(named_in(line), vec![want], "{line}");
    }
    assert_eq!(named_in("```\ncat stack.md\n```"), vec!["stack.md"]);
}

#[test]
fn a_longer_path_is_not_an_old_path() {
    for line in [
        "users/sample-user/stack.md",
        "`users/sample-user/stack.md`",
        "[a](users/sample-user/personal/diary.md)",
        "[[users/sample-user/stack]]",
        "`users/<login>/stack.md` and users/<login>/personal/",
        "users/*/stack.md and users/{login}/stack.md",
        "projects/boat/stack.md",
        "my-stack.md and stack.md.bak and stack.mdx and ~/stack.md",
        "قديم/stack.md",
        "https://example.invalid/stack.md",
        "[a](https://example.invalid/personal/diary.md)",
        "../stack.md",
        "impersonal/diary.md",
    ] {
        assert_eq!(named_in(line), Vec::<String>::new(), "{line}");
    }
}

#[test]
fn ordinary_words_and_files_that_do_not_move_are_not_listed() {
    for line in [
        "A personal note about the stack, my preferences and a profile.",
        "personal/professional balance",
        "[[personal]]",
        // FLAT has no profile.md, so nothing moves from there.
        "profile.md",
        "glossary.md",
    ] {
        assert_eq!(named_in(line), Vec::<String>::new(), "{line}");
    }
}

#[test]
fn a_note_that_cannot_be_searched_is_named() {
    let fx = Fx::plain(FLAT);
    fs::write(fx.dir.join("wide.md"), [0xFF, 0xFE, b's', 0, b't', 0]).unwrap();
    fs::write(fx.dir.join("photo.png"), [0u8, 1, 2, 0xFF]).unwrap();
    let done = crate::migrate(&dry(&fx)).expect("dry run");
    assert_eq!(done.unread, vec!["wide.md"]);
}

#[test]
fn the_first_run_says_a_second_is_needed_and_the_second_works() {
    let fx = Fx::clone(FLAT);
    let says = |d: &crate::Done, dry_run| {
        crate::closing_lines(d, Path::new("my-notes"), dry_run).join("\n")
    };
    let listed = crate::migrate(&dry(&fx)).expect("dry run");
    let text = says(&listed, true);
    assert!(text.contains("second run"), "{text}");
    let done = crate::migrate(&fx.opts()).expect("first run");
    let text = says(&done, false);
    assert!(text.contains("schema version 1"), "{text}");
    assert!(text.contains("second run"), "{text}");
    assert!(text.contains("commit"), "{text}");
    assert!(text.contains("kb-migrate -- my-notes"), "{text}");
    // Why the commit stands between: the second run wants a clean clone.
    assert_eq!(
        crate::run_limits(&fx.dir, false).expect_err("dirty"),
        Refusal::Dirty
    );
    fx.commit_all();
    crate::run_limits(&fx.dir, false).expect("second run");
    assert_eq!(fx.text(SCHEMA_PATH), "version = 2\n");
}

#[test]
fn the_closing_lines_name_each_old_path() {
    let mut files = FLAT.to_vec();
    files.push(("guide.md", "x\nstack.md\n"));
    let fx = Fx::plain(&files);
    let done = crate::migrate(&fx.opts()).expect("migration");
    let text = crate::closing_lines(&done, &fx.dir, false).join("\n");
    assert!(
        text.contains("guide.md line 2: stack.md is now users/sample-user/stack.md"),
        "{text}"
    );
}

#[test]
fn control_characters_in_a_path_are_not_printed() {
    let bad = "a\u{1b}[2J\nb\u{7}.md";
    let done = crate::Done {
        actions: Vec::new(),
        old_paths: vec![crate::OldPath {
            file: bad.to_owned(),
            line: 1,
            from: bad.to_owned(),
            to: bad.to_owned(),
        }],
        unread: vec![bad.to_owned()],
    };
    let mut lines = crate::closing_lines(&done, Path::new("my\u{1b}notes"), false);
    lines.push(
        Action::Move {
            from: bad.to_owned(),
            to: bad.to_owned(),
        }
        .to_string(),
    );
    for l in &lines {
        assert!(!l.chars().any(char::is_control), "{l:?}");
    }
    assert!(lines.contains(&"  a?[2J?b?.md".to_owned()), "{lines:?}");
}
