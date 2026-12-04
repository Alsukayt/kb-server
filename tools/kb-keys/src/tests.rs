//! Tests of the key tool. Every key is invented and made at test time.

use crate::{Refusal, RotateOptions, digest, fake_git_failure, find_markers, rotate};
use kb_core::crypto::{DataKey, KeyId, MasterKey, RustCipher, block_on, hex};
use kb_core::encrypted::{EncryptionError, master_id, open_text, seal_text, unwrap_key, wrap_key};
use kb_core::seal::{self, FileForm, Marker};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

const GIT_CONFIG: [&str; 3] = [
    "user.name=tester",
    "user.email=tester@example.invalid",
    "commit.gpgsign=false",
];

fn cipher() -> RustCipher {
    RustCipher::counter(21)
}

fn master(n: u8) -> MasterKey {
    MasterKey::from_bytes([n; 32])
}

/// A temporary notes folder, removed when dropped.
struct Fx {
    dir: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        let _ = fs::remove_dir_all(self.remote());
    }
}

impl Fx {
    fn new() -> Fx {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("kb-keys-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Fx { dir }
    }

    fn put(&self, path: &str, text: &str) {
        let full = self.dir.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn get(&self, path: &str) -> String {
        fs::read_to_string(self.dir.join(path)).unwrap()
    }

    /// An encrypted folder whose key is wrapped by `m`, holding `files`.
    fn encrypted_folder(&self, folder: &str, m: &MasterKey, n: u8, files: &[(&str, &str)]) {
        let c = cipher();
        let id = KeyId([n; 16]);
        let key = DataKey::from_bytes([n.wrapping_add(100); 32]);
        let mid = block_on(master_id(&c, m)).unwrap();
        let w = block_on(wrap_key(&c, m, &mid, folder, id, &key)).unwrap();
        self.put(&seal::marker_path(folder), &seal::format_marker(&w));
        for (name, text) in files {
            let path = format!("{folder}/{name}");
            let sealed = block_on(seal_text(&c, &path, id, &key, text)).unwrap();
            self.put(&path, &sealed);
        }
    }

    fn git(&self, args: &[&str]) -> String {
        let mut c = Command::new("git");
        c.arg("-C").arg(&self.dir);
        for s in GIT_CONFIG {
            c.arg("-c").arg(s);
        }
        let out = c.args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// A bare repository beside the notes folder, its upstream.
    fn remote(&self) -> PathBuf {
        let mut name = self.dir.file_name().unwrap().to_os_string();
        name.push("-remote.git");
        self.dir.with_file_name(name)
    }

    /// Commits everything and pushes it to the upstream, which the first
    /// call creates, so the branch is up to date with its upstream.
    fn commit_all(&self) {
        if !self.dir.join(".git").exists() {
            self.git(&["init", "-q"]);
        }
        self.git(&["-c", "core.autocrlf=false", "add", "-A"]);
        self.git(&["commit", "-q", "-m", "fixture"]);
        let remote = self.remote();
        if !remote.exists() {
            let out = Command::new("git")
                .args(["init", "-q", "--bare"])
                .arg(&remote)
                .output()
                .unwrap();
            assert!(out.status.success(), "git init --bare");
            self.git(&["remote", "add", "origin", &remote.to_string_lossy()]);
            self.git(&["push", "-q", "-u", "origin", "HEAD"]);
        } else {
            self.git(&["push", "-q", "origin", "HEAD"]);
        }
    }

    /// Every file but .git, with its bytes.
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, Vec<u8>>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let child = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                if e.file_type().unwrap().is_dir() {
                    if name != ".git" {
                        walk(&e.path(), &child, out);
                    }
                } else {
                    out.insert(child, fs::read(e.path()).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.dir, "", &mut out);
        out
    }

    fn opts(&self, old: MasterKey, new: MasterKey) -> RotateOptions {
        RotateOptions {
            folder: self.dir.clone(),
            old,
            new,
            commit: true,
            git_config: GIT_CONFIG.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

/// Decrypts `path` with the key in its folder's marker under `m`.
fn open_with(fx: &Fx, m: &MasterKey, path: &str) -> Result<String, EncryptionError> {
    let c = cipher();
    let folder = seal::folder_of(path);
    let Marker::Keyed(w) = seal::parse_marker(&fx.get(&seal::marker_path(folder))) else {
        panic!("no key in {folder}");
    };
    let mid = block_on(master_id(&c, m)).unwrap();
    let key = block_on(unwrap_key(&c, m, &mid, folder, &w))?;
    let FileForm::Sealed(f) = seal::parse_file(&fx.get(path)) else {
        panic!("{path} is not sealed");
    };
    block_on(open_text(&c, path, &key, &f))
}

fn sample() -> Fx {
    let fx = Fx::new();
    fx.put("README.md", "# Notes\n");
    fx.put("plain/note.md", "# Plain\n");
    fx.put("empty/.sensitive", "");
    fx.encrypted_folder(
        "users/ann/personal",
        &master(1),
        1,
        &[("a.md", "# A\n\nfirst 7b\n")],
    );
    fx.encrypted_folder("vault", &master(1), 2, &[("b.md", "# B\n\nsecond 7b\n")]);
    fx.commit_all();
    fx
}

#[test]
fn digest_is_sha256_of_the_key_text() {
    let m = master(9);
    let d = digest(&cipher(), &format!("{}\r\n", m.to_text())).unwrap();
    let raw = block_on(kb_core::crypto::Cipher::sha256(
        &cipher(),
        m.to_text().as_bytes(),
    ))
    .unwrap();
    assert_eq!(d, hex(&raw));
    assert!(matches!(
        digest(&cipher(), "not a key"),
        Err(Refusal::KeyText(_))
    ));
}

#[test]
fn new_keys_are_random_and_parse() {
    let c = crate::os_cipher();
    let a = crate::new_key(&c).unwrap();
    let b = crate::new_key(&c).unwrap();
    assert_ne!(a, b);
    assert_eq!(MasterKey::parse(&a.to_text()).unwrap(), a);
}

#[test]
fn rotate_rewraps_every_marker_and_leaves_files_byte_identical() {
    let fx = sample();
    let before = fx.snapshot();
    let r = rotate(&cipher(), &fx.opts(master(1), master(2))).expect("rotate");
    assert_eq!(
        r.changed,
        vec!["users/ann/personal/.sensitive", "vault/.sensitive"]
    );
    assert_eq!(r.empty, vec!["empty/.sensitive"]);
    let after = fx.snapshot();
    for (path, bytes) in &before {
        if r.changed.contains(path) {
            assert_ne!(after.get(path), Some(bytes), "{path} unchanged");
        } else {
            assert_eq!(after.get(path), Some(bytes), "{path} changed");
        }
    }
    assert_eq!(
        open_with(&fx, &master(2), "users/ann/personal/a.md").unwrap(),
        "# A\n\nfirst 7b\n"
    );
    assert_eq!(
        open_with(&fx, &master(2), "vault/b.md").unwrap(),
        "# B\n\nsecond 7b\n"
    );
    assert_eq!(
        open_with(&fx, &master(1), "vault/b.md"),
        Err(EncryptionError::WrongMasterKey)
    );
}

#[test]
fn rotate_makes_one_commit_of_the_markers() {
    let fx = sample();
    let head = fx.git(&["rev-parse", "HEAD"]);
    let r = rotate(&cipher(), &fx.opts(master(1), master(2))).expect("rotate");
    assert!(r.committed);
    assert_eq!(
        fx.git(&["rev-parse", "HEAD~1"]),
        head,
        "exactly one new commit"
    );
    let names = fx.git(&["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]);
    assert_eq!(names, "users/ann/personal/.sensitive\nvault/.sensitive");
    assert_eq!(fx.git(&["log", "-1", "--format=%s"]), crate::COMMIT_MESSAGE);
    assert_eq!(fx.git(&["status", "--porcelain"]), "");
}

#[test]
fn rotate_changes_nothing_when_one_marker_fails() {
    let fx = sample();
    fx.encrypted_folder("zz-other", &master(3), 3, &[("c.md", "# C\n")]);
    fx.commit_all();
    let before = fx.snapshot();
    let head = fx.git(&["rev-parse", "HEAD"]);
    match rotate(&cipher(), &fx.opts(master(1), master(2))) {
        Err(Refusal::Marker { path, error }) => {
            assert_eq!(path, "zz-other/.sensitive");
            assert_eq!(error, EncryptionError::WrongMasterKey);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(fx.snapshot(), before, "a file changed");
    assert_eq!(fx.git(&["rev-parse", "HEAD"]), head);
}

#[test]
fn rotate_again_is_harmless_and_same_key_is_refused() {
    let fx = sample();
    rotate(&cipher(), &fx.opts(master(1), master(2))).expect("first");
    let head = fx.git(&["rev-parse", "HEAD"]);
    let r = rotate(&cipher(), &fx.opts(master(1), master(2))).expect("again");
    assert!(r.changed.is_empty() && !r.committed);
    assert_eq!(r.already_new.len(), 2);
    assert_eq!(fx.git(&["rev-parse", "HEAD"]), head);
    assert!(matches!(
        rotate(&cipher(), &fx.opts(master(2), master(2))),
        Err(Refusal::SameKey)
    ));
}

#[test]
fn markers_in_git_folder_and_links_are_not_touched() {
    let fx = sample();
    fx.put(".git/x/.sensitive", "not a marker");
    let found = find_markers(&fx.dir).unwrap();
    assert_eq!(
        found,
        vec![
            "empty/.sensitive",
            "users/ann/personal/.sensitive",
            "vault/.sensitive"
        ]
    );
}

#[test]
fn the_checks_recognise_what_the_core_writes() {
    let fx = sample();
    for p in ["users/ann/personal/a.md", "vault/b.md"] {
        assert!(kb_checks::looks_encrypted(fx.get(p).as_bytes()), "{p}");
    }
    assert!(!kb_checks::looks_encrypted(b"# Plain\n"));
    let report = kb_checks::run(&fx.dir).unwrap().render();
    for p in ["users/ann/personal/a.md", "vault/b.md"] {
        assert!(
            report.contains(&format!(
                "6\twarn\t{p}\t-\tfile looks encrypted, not scanned"
            )),
            "{report}"
        );
    }
}

#[test]
fn every_break_feature_is_listed_in_guards_txt() {
    const CARGO: &str = include_str!("../Cargo.toml");
    const GUARDS: &str = include_str!("../../../scripts/guards.txt");
    let features: std::collections::BTreeSet<&str> = CARGO
        .lines()
        .filter(|l| l.starts_with("break_"))
        .filter_map(|l| l.split([' ', '=']).next())
        .collect();
    let listed: std::collections::BTreeSet<&str> = GUARDS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.first() == Some(&"kb-keys"))
        .filter_map(|f| f.get(1).copied())
        .collect();
    assert!(!features.is_empty());
    assert_eq!(features, listed);
    for line in CARGO.lines().filter(|l| l.starts_with("break_")) {
        assert!(line.ends_with("= [\"guard-removal\"]"), "{line}");
    }
}

// Review of slice 8, finding 5: rotation runs only on a clean clone that is
// not behind the repository, and restores what it wrote when a write fails.

/// Runs a rotation that must be refused, and checks nothing changed.
fn refused_unchanged(fx: &Fx) -> Refusal {
    let before = fx.snapshot();
    let head = fx.git(&["rev-parse", "HEAD"]);
    let got = rotate(&cipher(), &fx.opts(master(1), master(2)));
    assert_eq!(fx.snapshot(), before, "a file changed");
    assert_eq!(fx.git(&["rev-parse", "HEAD"]), head, "a commit was made");
    match got {
        Err(e) => e,
        Ok(r) => panic!("the rotation ran: {r:?}"),
    }
}

#[test]
fn rotate_refuses_a_dirty_tree() {
    let fx = sample();
    fx.put("plain/note.md", "# Plain, changed\n");
    assert!(matches!(refused_unchanged(&fx), Refusal::DirtyTree));
    let fx = sample();
    fx.put("plain/untracked.md", "# Not yet committed\n");
    assert!(matches!(refused_unchanged(&fx), Refusal::DirtyTree));
}

#[test]
fn rotate_refuses_a_branch_behind_its_upstream() {
    let fx = sample();
    fx.put("plain/more.md", "# More\n");
    fx.commit_all();
    fx.git(&["reset", "-q", "--hard", "HEAD~1"]);
    assert!(matches!(refused_unchanged(&fx), Refusal::Behind(1)));
}

#[test]
fn rotate_refuses_a_branch_without_upstream() {
    let fx = sample();
    fx.git(&["branch", "--unset-upstream"]);
    assert!(matches!(refused_unchanged(&fx), Refusal::NoUpstream));
}

#[test]
fn rotate_restores_markers_after_a_write_error() {
    let fx = sample();
    let before = fx.snapshot();
    let head = fx.git(&["rev-parse", "HEAD"]);
    // The second marker in walk order cannot be written.
    let locked = fx.dir.join("vault/.sensitive");
    let mut perms = fs::metadata(&locked).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&locked, perms.clone()).unwrap();
    let got = rotate(&cipher(), &fx.opts(master(1), master(2)));
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&locked, perms).unwrap();
    assert!(matches!(got, Err(Refusal::Io(_))), "{got:?}");
    assert_eq!(fx.snapshot(), before, "a marker stayed rewrapped");
    assert_eq!(fx.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fx.git(&["status", "--porcelain"]), "");
}

// Second review of slice 8: in a git clone, a git that fails (missing, or
// a clone it calls dubious) refuses the rotation instead of skipping the
// clean tree and upstream checks.

/// Turns the fake git failure off again when dropped, even on a panic.
struct FakeGitFailure;

impl FakeGitFailure {
    fn on() -> FakeGitFailure {
        fake_git_failure(true);
        FakeGitFailure
    }
}

impl Drop for FakeGitFailure {
    fn drop(&mut self) {
        fake_git_failure(false);
    }
}

#[test]
fn rotate_refuses_when_git_fails_in_a_clone() {
    // A dirty clone, so that skipping the checks would rotate anyway.
    let fx = sample();
    fx.put("plain/note.md", "# Plain, changed\n");
    let got = {
        let _fail = FakeGitFailure::on();
        refused_unchanged(&fx)
    };
    match got {
        Refusal::Git(e) => assert!(e.contains("test seam"), "{e}"),
        other => panic!("expected a git refusal: {other:?}"),
    }
    // A clean clone with an upstream is refused the same way.
    let fx = sample();
    let got = {
        let _fail = FakeGitFailure::on();
        refused_unchanged(&fx)
    };
    assert!(matches!(got, Refusal::Git(_)), "{got:?}");
    let msg = got.to_string();
    assert!(msg.contains("Nothing was changed"), "{msg}");
}

#[test]
fn rotate_outside_git_runs_without_git() {
    // No .git at or above the folder: git is not needed.
    let fx = Fx::new();
    let above_has_git = fx.dir.ancestors().any(|a| a.join(".git").exists());
    assert!(!above_has_git, "the temporary folder sits in a git clone");
    fx.encrypted_folder("vault", &master(1), 2, &[("b.md", "# B\n\nsecond 7b\n")]);
    let _fail = FakeGitFailure::on();
    let r = rotate(&cipher(), &fx.opts(master(1), master(2))).expect("rotation");
    assert_eq!(r.changed, vec!["vault/.sensitive".to_owned()]);
    assert!(!r.committed);
}
