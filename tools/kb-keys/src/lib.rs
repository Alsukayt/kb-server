//! The master key tool for encrypted folders, run by the owner on a
//! computer, never by the server.
//!
//! - [`new_key`]: a new random master key, in its text form.
//! - [`digest`]: the backup digest of a key: the SHA-256 the server compares
//!   with `KB_MASTER_KEY_BACKUP_SHA256` before it allows the first
//!   encrypted write. Run it on the backed up copy of the key.
//! - [`rotate`]: in a local clone of the notes, rewraps every folder's data
//!   key from the old master key to the new one and commits the changed
//!   marker files in one commit. No note is opened or changed: the data
//!   keys stay the same, so the encrypted files stay byte for byte the same.
//!   It runs only on a clean clone with an upstream branch it is not behind
//!   (pull first; it never fetches), and when a write fails it puts back
//!   every marker it already rewrote.
//!
//! What rotation does not do: git history keeps the old markers, and the
//! data keys do not change. Someone who holds the old master key and a copy
//! of the repository can still read every note. Rotation is for moving to a
//! new key while the old one is still safe, not for a leaked key.

// A break_ feature removes a guard. It compiles only in this crate's own
// unit tests, as in kb-core.
#[cfg(all(feature = "guard-removal", not(test)))]
compile_error!(
    "a break_ feature removes a guard. It compiles only under cargo test --lib, for the guard removal harness only, never in a build."
);

use kb_core::crypto::block_on;
use kb_core::crypto::{CryptoError, MasterKey, RustCipher};
use kb_core::encrypted::{EncryptionError, Rewrapped, backup_digest, rewrap_marker};
use kb_core::seal;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(test)]
mod tests;

/// Compile check, review of slice 8 finding 9: a release build of this
/// tool must not hold `RustCipher::counter`, the deterministic random
/// source for tests. When kb-core offers it, the inherent function wins
/// over the trait's one below, its type does not fit, and the release
/// build fails. It compiles only with this crate's feature release-check,
/// which only the check step "kb-keys release build" of scripts/check.ps1
/// and scripts/check.sh sets: `cargo build -p kb-keys --release --features
/// release-check`. Any `cargo test`, release or not, turns on kb-core's
/// test-support for the whole build and would fail here, so the check is
/// never on by itself.
#[cfg(feature = "release-check")]
#[allow(dead_code)]
fn release_build_has_no_test_random() {
    trait NoTestRandom {
        fn counter(_seed: u64) {}
    }
    impl NoTestRandom for RustCipher {}
    let _check: fn(u64) = RustCipher::counter;
}

/// The message of the rotation commit.
pub const COMMIT_MESSAGE: &str = "Rewrap the folder keys for a new master key";

/// How deep the walk goes.
const MAX_DEPTH: usize = 64;

/// A cipher whose random bytes come from the operating system.
pub fn os_cipher() -> RustCipher {
    RustCipher::new(os_random)
}

#[cfg(not(target_arch = "wasm32"))]
fn os_random(out: &mut [u8]) -> Result<(), CryptoError> {
    getrandom::fill(out).map_err(|_| CryptoError::Platform("no random bytes from the system"))
}

#[cfg(target_arch = "wasm32")]
fn os_random(_out: &mut [u8]) -> Result<(), CryptoError> {
    Err(CryptoError::Platform("kb-keys runs on a computer only"))
}

/// A new random master key.
pub fn new_key(cipher: &RustCipher) -> Result<MasterKey, CryptoError> {
    MasterKey::generate(cipher)
}

/// Why the tool refused. Never holds a key.
#[derive(Debug)]
pub enum Refusal {
    /// A key's text is not a master key.
    KeyText(&'static str),
    /// The old and the new key are the same.
    SameKey,
    /// The folder cannot be walked or a file cannot be written.
    Io(String),
    /// One marker could not be rewrapped. Nothing was changed.
    Marker {
        /// The marker's path in the notes.
        path: String,
        /// Why.
        error: EncryptionError,
    },
    /// The markers were rewritten but git refused the commit.
    Commit(String),
    /// The cipher failed.
    Cipher(CryptoError),
    /// The git work tree has changes that are not committed.
    DirtyTree,
    /// The branch has no upstream branch to compare with.
    NoUpstream,
    /// The branch is behind its upstream branch by this many commits.
    Behind(u64),
    /// The notes folder sits in a git clone (a .git at or above it) but
    /// git failed, so the clone cannot be checked.
    Git(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::KeyText(which) => write!(
                f,
                "{which} is not a master key: kbmk1_ followed by 43 base64url characters"
            ),
            Refusal::SameKey => f.write_str("the old and the new master key are the same"),
            Refusal::Io(what) => write!(f, "{what}"),
            Refusal::Marker { path, error } => {
                write!(f, "{path}: {error}. Nothing was changed.")
            }
            Refusal::Commit(what) => write!(
                f,
                "the markers were rewrapped but not committed: {what}. Commit every changed .sensitive file in one commit."
            ),
            Refusal::Cipher(e) => write!(f, "{e}"),
            Refusal::DirtyTree => f.write_str(
                "the notes folder has changes that are not committed; commit or remove them first. Nothing was changed.",
            ),
            Refusal::NoUpstream => f.write_str(
                "the branch has no upstream branch, so it cannot be checked against the repository; set one with git branch --set-upstream-to, then pull. Nothing was changed.",
            ),
            Refusal::Behind(n) => write!(
                f,
                "the branch is {n} commit(s) behind its upstream branch; pull first, so that every folder key is rewrapped. Nothing was changed."
            ),
            Refusal::Git(e) => write!(
                f,
                "the notes folder is in a git clone but git failed: {e}. Install git or fix what it reports (for example with git config --global --add safe.directory), then run again. Nothing was changed."
            ),
        }
    }
}

impl std::error::Error for Refusal {}

/// Reads a key's text, naming which one is wrong.
pub fn parse_key(text: &str, which: &'static str) -> Result<MasterKey, Refusal> {
    MasterKey::parse(text).map_err(|_| Refusal::KeyText(which))
}

/// The backup digest of a key's text: lowercase hex SHA-256 of the text,
/// spaces and line breaks around it removed.
pub fn digest(cipher: &RustCipher, text: &str) -> Result<String, Refusal> {
    let key = parse_key(text, "the key")?;
    block_on(backup_digest(cipher, &key)).map_err(Refusal::Cipher)
}

/// What [`rotate`] is asked to do.
pub struct RotateOptions {
    /// The notes folder, a local clone.
    pub folder: PathBuf,
    /// The master key in use now.
    pub old: MasterKey,
    /// The new master key.
    pub new: MasterKey,
    /// Commit the changed markers in one commit when the folder is in a
    /// git work tree.
    pub commit: bool,
    /// Extra `git -c` settings, for the tests only.
    pub git_config: Vec<String>,
}

/// What [`rotate`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rotation {
    /// Markers rewrapped, by path.
    pub changed: Vec<String>,
    /// Markers already wrapped by the new key.
    pub already_new: Vec<String>,
    /// Markers with no key yet.
    pub empty: Vec<String>,
    /// True when the changes were committed.
    pub committed: bool,
}

fn io_err(what: &str, path: &Path, e: &io::Error) -> Refusal {
    Refusal::Io(format!("{what} {}: {e}", path.display()))
}

/// Every marker file under `root`, as paths from the root with `/`. The
/// `.git` folder and links are skipped.
pub fn find_markers(root: &Path) -> Result<Vec<String>, Refusal> {
    let mut out = Vec::new();
    walk(root, "", 0, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) -> Result<(), Refusal> {
    if depth > MAX_DEPTH {
        return Err(Refusal::Io(format!(
            "{} is deeper than {MAX_DEPTH} folders",
            dir.display()
        )));
    }
    let entries = fs::read_dir(dir).map_err(|e| io_err("cannot read", dir, &e))?;
    for e in entries {
        let e = e.map_err(|e| io_err("cannot read", dir, &e))?;
        let name = e.file_name().to_string_lossy().into_owned();
        let child = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let kind = e
            .file_type()
            .map_err(|err| io_err("cannot read", &e.path(), &err))?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            if name != ".git" {
                walk(&e.path(), &child, depth + 1, out)?;
            }
        } else if kind.is_file() && name == seal::MARKER {
            out.push(child);
        }
    }
    Ok(())
}

// Test seam, compiled only in this crate's unit tests: makes every git
// command fail, as a missing git or a clone git calls dubious would.
#[cfg(test)]
thread_local! {
    static FAKE_GIT_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Only in tests: every git command of this thread fails while `on`.
#[cfg(test)]
fn fake_git_failure(on: bool) {
    FAKE_GIT_FAILURE.with(|f| f.set(on));
}

fn git(opts: &RotateOptions, args: &[&str]) -> Result<String, String> {
    #[cfg(test)]
    if FAKE_GIT_FAILURE.with(std::cell::Cell::get) {
        return Err("fatal: a failure made by the test seam".to_owned());
    }
    let mut c = Command::new("git");
    c.arg("-C").arg(&opts.folder);
    for setting in &opts.git_config {
        c.arg("-c").arg(setting);
    }
    let out = c
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .map_err(|e| format!("git could not run: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Refuses a clone that is not safe to rotate in: changes that are not
/// committed (untracked files included), no upstream branch, or a branch
/// behind its upstream as last fetched. A clone behind the repository
/// could miss a folder keyed since, which would stay on the old key. The
/// tool never fetches: the owner pulls first, as docs/SETUP.md says.
fn check_clone(opts: &RotateOptions) -> Result<(), Refusal> {
    let git_err = |what: &str, e: String| Refusal::Io(format!("git {what} failed: {e}"));
    if !cfg!(feature = "break_rotate_clean_tree") {
        let status = git(opts, &["status", "--porcelain", "--untracked-files=all"])
            .map_err(|e| git_err("status", e))?;
        if !status.is_empty() {
            return Err(Refusal::DirtyTree);
        }
    }
    if !cfg!(feature = "break_rotate_upstream") {
        if git(
            opts,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )
        .is_err()
        {
            return Err(Refusal::NoUpstream);
        }
        let behind = git(opts, &["rev-list", "--count", "HEAD..@{upstream}"])
            .map_err(|e| git_err("rev-list", e))?;
        let n: u64 = behind
            .parse()
            .map_err(|_| Refusal::Io("git rev-list gave no count".to_owned()))?;
        if n > 0 {
            return Err(Refusal::Behind(n));
        }
    }
    Ok(())
}

/// True when the folder is in a git work tree. A `.git` at or above the
/// folder means a clone: then git must answer, and a git that fails
/// (missing, or a clone it calls dubious) refuses the rotation rather
/// than skip the checks of [`check_clone`]. With no `.git` above, the
/// folder is a plain copy and git is not needed.
fn in_clone(opts: &RotateOptions) -> Result<bool, Refusal> {
    let start =
        fs::canonicalize(&opts.folder).map_err(|e| io_err("cannot open", &opts.folder, &e))?;
    if !start.ancestors().any(|a| a.join(".git").exists()) {
        return Ok(false);
    }
    match git(opts, &["rev-parse", "--is-inside-work-tree"]) {
        Ok(out) if out == "true" => Ok(true),
        Ok(_) => Err(Refusal::Git(
            "git says the folder is not in a work tree".to_owned(),
        )),
        Err(e) => Err(Refusal::Git(e)),
    }
}

/// Puts back the text each marker had before the rotation. Returns the
/// markers that could not be put back.
fn restore(originals: &[(PathBuf, String)]) -> Vec<String> {
    let mut failed = Vec::new();
    for (full, text) in originals {
        let same = fs::read_to_string(full).is_ok_and(|t| &t == text);
        if !same && fs::write(full, text).is_err() {
            failed.push(full.display().to_string());
        }
    }
    failed
}

/// Rewraps every keyed marker under the folder from the old master key to
/// the new one, then commits them in one commit. All or nothing: every
/// marker is rewrapped in memory first, and when one fails, no file is
/// written; when a write fails, every marker already rewritten is put back.
/// In a git work tree it runs only on a clean clone that has an upstream
/// branch and is not behind it. No note is opened.
pub fn rotate(cipher: &RustCipher, opts: &RotateOptions) -> Result<Rotation, Refusal> {
    if opts.old == opts.new {
        return Err(Refusal::SameKey);
    }
    let in_git = if cfg!(feature = "break_rotate_git_failure") {
        git(opts, &["rev-parse", "--is-inside-work-tree"]).as_deref() == Ok("true")
    } else {
        in_clone(opts)?
    };
    if in_git {
        check_clone(opts)?;
    }
    let mut done = Rotation::default();
    // Path, new text, old text.
    let mut writes: Vec<(String, String, String)> = Vec::new();
    for path in find_markers(&opts.folder)? {
        let full = opts.folder.join(&path);
        let text = fs::read_to_string(&full).map_err(|e| io_err("cannot read", &full, &e))?;
        let folder = seal::folder_of(&path);
        match block_on(rewrap_marker(cipher, folder, &text, &opts.old, &opts.new)) {
            Ok(Rewrapped::Empty) => done.empty.push(path),
            Ok(Rewrapped::AlreadyNew) => done.already_new.push(path),
            Ok(Rewrapped::Changed(t)) => {
                if cfg!(feature = "break_rotate_all_or_nothing") {
                    fs::write(&full, &t).map_err(|e| io_err("cannot write", &full, &e))?;
                }
                writes.push((path, t, text));
            }
            Err(error) => return Err(Refusal::Marker { path, error }),
        }
    }
    let mut originals: Vec<(PathBuf, String)> = Vec::new();
    for (path, text, old) in &writes {
        let full = opts.folder.join(path);
        if let Err(e) = fs::write(&full, text) {
            let what = io_err("cannot write", &full, &e);
            if cfg!(feature = "break_rotate_restore") {
                return Err(what);
            }
            originals.push((full, old.clone()));
            let failed = restore(&originals);
            return Err(Refusal::Io(if failed.is_empty() {
                format!("{what}. Every marker already rewritten was put back: nothing was changed.")
            } else {
                format!(
                    "{what}. These markers could not be put back; restore them with git checkout: {}",
                    failed.join(", ")
                )
            }));
        }
        originals.push((full, old.clone()));
        done.changed.push(path.clone());
    }
    if cfg!(feature = "break_rotate_files") {
        broken::reseal_files(cipher, opts)?;
    }
    if !opts.commit || done.changed.is_empty() {
        return Ok(done);
    }
    let inside = git(opts, &["rev-parse", "--is-inside-work-tree"]);
    if inside.as_deref() != Ok("true") {
        return Ok(done);
    }
    let mut add = vec!["add", "--"];
    add.extend(done.changed.iter().map(String::as_str));
    git(opts, &add).map_err(Refusal::Commit)?;
    if cfg!(feature = "break_rotate_one_commit") {
        for p in &done.changed {
            git(
                opts,
                &["commit", "-q", "--only", "-m", COMMIT_MESSAGE, "--", p],
            )
            .map_err(Refusal::Commit)?;
        }
    } else {
        let mut commit = vec!["commit", "-q", "--only", "-m", COMMIT_MESSAGE, "--"];
        commit.extend(done.changed.iter().map(String::as_str));
        git(opts, &commit).map_err(Refusal::Commit)?;
    }
    done.committed = true;
    Ok(done)
}

/// Only under the break_rotate_files guard removal: rotation that also
/// re-encrypts every file, which the design forbids.
mod broken {
    use super::{Refusal, RotateOptions};
    use kb_core::crypto::RustCipher;

    #[cfg(feature = "break_rotate_files")]
    pub(super) fn reseal_files(cipher: &RustCipher, opts: &RotateOptions) -> Result<(), Refusal> {
        use kb_core::crypto::block_on;
        use kb_core::encrypted::{master_id, open_text, seal_text, unwrap_key};
        use kb_core::seal::{self, FileForm, Marker};
        let id = block_on(master_id(cipher, &opts.new)).map_err(Refusal::Cipher)?;
        for marker in super::find_markers(&opts.folder)? {
            let folder = seal::folder_of(&marker).to_owned();
            let text = std::fs::read_to_string(opts.folder.join(&marker)).unwrap_or_default();
            let Marker::Keyed(w) = seal::parse_marker(&text) else {
                continue;
            };
            let key = block_on(unwrap_key(cipher, &opts.new, &id, &folder, &w)).ok();
            let Some(key) = key else { continue };
            let Ok(entries) = std::fs::read_dir(opts.folder.join(&folder)) else {
                continue;
            };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let path = format!("{folder}/{name}");
                let Ok(t) = std::fs::read_to_string(e.path()) else {
                    continue;
                };
                if let FileForm::Sealed(f) = seal::parse_file(&t)
                    && let Ok(plain) = block_on(open_text(cipher, &path, &key, &f))
                    && let Ok(again) = block_on(seal_text(cipher, &path, f.key, &key, &plain))
                {
                    let _ = std::fs::write(e.path(), again);
                }
            }
        }
        Ok(())
    }

    #[cfg(not(feature = "break_rotate_files"))]
    pub(super) fn reseal_files(_: &RustCipher, _: &RotateOptions) -> Result<(), Refusal> {
        Ok(())
    }
}
