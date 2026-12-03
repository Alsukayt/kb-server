//! The migration script of the template: schema version 0 to version 1.
//!
//! Version 0 is a flat base: the person's own files sit at the root and the
//! base has no `.kb/` folder. Version 1 has one folder per person under
//! `users/`, the identity map `.kb/identities.toml` and the schema version
//! file `.kb/schema.toml`.
//!
//! The script works on a local clone. It never commits and never pushes.
//! It moves files with `git mv` when the folder is a git clone, and prints
//! what it changed, so the person reviews the result and commits it. It
//! refuses, and changes nothing, when the base is already at version 1 or
//! newer, when the working tree is dirty, or when a target exists.
//!
//! Folder names stay lowercase and path names stay lowercase `.md`. A base
//! that holds capitals needs a later migration that lowercases a folder and
//! its identity entry. This one does not.

// A break_ feature removes a refusal. It compiles only in this crate's own
// unit tests (`cargo test -p kb-migrate --lib --features <f>`).
#[cfg(all(feature = "guard-removal", not(test)))]
compile_error!(
    "a break_ feature removes a guard. It compiles only under cargo test --lib, for the guard removal harness only, never in a build."
);

#[cfg(test)]
mod tests;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The schema version file, relative to the root of the notes.
pub const SCHEMA_PATH: &str = ".kb/schema.toml";

/// The identity map, relative to the root of the notes.
pub const IDENTITIES_PATH: &str = ".kb/identities.toml";

/// The schema version this script migrates to.
pub const SCHEMA_VERSION: u32 = 1;

/// The personal files of a flat base, moved into the person's folder.
pub const FLAT_FILES: [&str; 4] = ["profile.md", "preferences.md", "about-me.md", "stack.md"];

/// The private folder of a flat base, moved too.
pub const FLAT_FOLDER: &str = "personal";

/// What to migrate and for whom.
#[derive(Clone, Debug)]
pub struct Options {
    /// The local clone of the notes.
    pub folder: PathBuf,
    /// The person's folder name under users/.
    pub login: String,
    /// The identity provider, `github`.
    pub provider: String,
    /// The permanent numeric id at the provider. Not the login name.
    pub id: String,
    /// Plan only. Change nothing.
    pub dry_run: bool,
}

/// One change the script makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Moves a file or folder, paths relative to the root of the notes.
    Move { from: String, to: String },
    /// Creates a file, path relative to the root of the notes.
    Create { path: String },
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Move { from, to } => write!(f, "move {from} -> {to}"),
            Action::Create { path } => write!(f, "create {path}"),
        }
    }
}

/// Why the script did nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The folder is not a folder.
    NotAFolder,
    /// The login is not one lowercase folder name.
    BadLogin,
    /// The provider is not `github`.
    BadProvider,
    /// The id is not 1 to 20 digits.
    BadId,
    /// The schema file exists and is not `version = <number>`.
    SchemaUnreadable,
    /// The schema version is already 1 or newer.
    AlreadyCurrent(u32),
    /// A path the script would create exists.
    TargetExists(String),
    /// The working tree of the clone has uncommitted changes.
    Dirty,
    /// A file to move is not tracked by git.
    Untracked(String),
    /// A path to move is a link, or the wrong kind.
    WrongKind(String),
    /// A git command failed.
    Git(String),
    /// A file system error.
    Io(io::ErrorKind),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NotAFolder => f.write_str("the folder does not exist or is not a folder"),
            Refusal::BadLogin => f.write_str(
                "the login must be one lowercase folder name: a to z, digits and hyphens",
            ),
            Refusal::BadProvider => f.write_str("the provider must be github"),
            Refusal::BadId => f.write_str(
                "the id must be the permanent number of the account, 1 to 20 digits, not the login name",
            ),
            Refusal::SchemaUnreadable => {
                f.write_str(".kb/schema.toml is not a single line version = <number>")
            }
            Refusal::AlreadyCurrent(v) => {
                write!(f, "the schema version is already {v}, nothing to migrate")
            }
            Refusal::TargetExists(p) => write!(f, "{p} already exists, nothing was changed"),
            Refusal::Dirty => f.write_str(
                "the working tree has uncommitted changes: commit or discard them first",
            ),
            Refusal::Untracked(p) => write!(f, "{p} is not tracked by git: commit it first"),
            Refusal::WrongKind(p) => write!(f, "{p} is a link or not the expected kind"),
            Refusal::Git(c) => write!(f, "git {c} failed"),
            Refusal::Io(k) => write!(f, "file system error: {k}"),
        }
    }
}

impl From<io::Error> for Refusal {
    fn from(e: io::Error) -> Self {
        Refusal::Io(e.kind())
    }
}

/// Reads the version out of the text of a schema file. Only comments, blank
/// lines and one line `version = <digits>` are accepted.
pub fn parse_schema(text: &str) -> Option<u32> {
    let mut version = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let digits = line
            .strip_prefix("version")?
            .trim_start()
            .strip_prefix('=')?;
        let digits = digits.trim();
        if version.is_some() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        version = Some(digits.parse().ok()?);
    }
    version
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn valid_login(login: &str) -> bool {
    if cfg!(feature = "break_migrate_login") {
        return !login.is_empty();
    }
    // The same rule the server applies to a caller's folder.
    kb_core::Caller::new(login, kb_core::Scope::Read, "migrate", "migrate").is_ok()
}

fn git(folder: &Path, args: &[&str]) -> Result<String, Refusal> {
    let out = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .output()
        .map_err(|e| Refusal::Io(e.kind()))?;
    if !out.status.success() {
        return Err(Refusal::Git(args.first().copied().unwrap_or("").to_owned()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// True when the folder is a git clone (a `.git` folder, or a file for a
/// linked work tree).
fn is_clone(folder: &Path) -> bool {
    exists(&folder.join(".git"))
}

/// Checks every refusal and lists what would change. Touches nothing.
pub fn plan(opts: &Options) -> Result<Vec<Action>, Refusal> {
    let root = &opts.folder;
    if !root.is_dir() {
        return Err(Refusal::NotAFolder);
    }
    if !valid_login(&opts.login) {
        return Err(Refusal::BadLogin);
    }
    if opts.provider != "github" && !cfg!(feature = "break_migrate_provider") {
        return Err(Refusal::BadProvider);
    }
    let id_ok = (1..=20).contains(&opts.id.len()) && opts.id.bytes().all(|b| b.is_ascii_digit());
    if !id_ok && !cfg!(feature = "break_migrate_id") {
        return Err(Refusal::BadId);
    }
    match fs::read_to_string(root.join(SCHEMA_PATH)) {
        Ok(text) => match parse_schema(&text) {
            Some(v) if v >= SCHEMA_VERSION => {
                if !cfg!(feature = "break_migrate_schema_current") {
                    return Err(Refusal::AlreadyCurrent(v));
                }
            }
            Some(_) => {}
            None => {
                if !cfg!(feature = "break_migrate_schema_unreadable") {
                    return Err(Refusal::SchemaUnreadable);
                }
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let user_folder = format!("users/{}", opts.login);
    if !cfg!(feature = "break_migrate_target_exists") {
        if exists(&root.join(".kb")) {
            return Err(Refusal::TargetExists(".kb".to_owned()));
        }
        if exists(&root.join("users")) && !root.join("users").is_dir() {
            return Err(Refusal::TargetExists("users".to_owned()));
        }
        if exists(&root.join(&user_folder)) {
            return Err(Refusal::TargetExists(user_folder));
        }
    }
    let clone = is_clone(root);
    if clone && !cfg!(feature = "break_migrate_dirty") {
        let status = git(root, &["status", "--porcelain"])?;
        if !status.trim().is_empty() {
            return Err(Refusal::Dirty);
        }
    }
    let mut actions = Vec::new();
    for name in FLAT_FILES.iter().copied().chain([FLAT_FOLDER]) {
        let Ok(meta) = fs::symlink_metadata(root.join(name)) else {
            continue;
        };
        let expected = if name == FLAT_FOLDER {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        if !expected {
            return Err(Refusal::WrongKind(name.to_owned()));
        }
        if clone && !cfg!(feature = "break_migrate_untracked") {
            let tracked = git(root, &["ls-files", "--", name])?;
            if tracked.trim().is_empty() {
                return Err(Refusal::Untracked(name.to_owned()));
            }
        }
        actions.push(Action::Move {
            from: name.to_owned(),
            to: format!("{user_folder}/{name}"),
        });
    }
    for path in [
        format!("{user_folder}/README.md"),
        IDENTITIES_PATH.to_owned(),
        SCHEMA_PATH.to_owned(),
    ] {
        actions.push(Action::Create { path });
    }
    Ok(actions)
}

/// Plans, and unless this is a dry run, makes the changes. Returns what was
/// done, or what would be done on a dry run. Never commits.
pub fn run(opts: &Options) -> Result<Vec<Action>, Refusal> {
    let actions = plan(opts)?;
    if opts.dry_run && !cfg!(feature = "break_migrate_dry_run") {
        return Ok(actions);
    }
    apply(opts, &actions)?;
    Ok(actions)
}

fn apply(opts: &Options, actions: &[Action]) -> Result<(), Refusal> {
    let root = &opts.folder;
    let clone = is_clone(root);
    fs::create_dir_all(root.join(format!("users/{}", opts.login)))?;
    let mut moved = Vec::new();
    for a in actions {
        if let Action::Move { from, to } = a {
            if clone {
                git(root, &["mv", "--", from, to])?;
            } else {
                fs::rename(root.join(from), root.join(to))?;
            }
            moved.push(to.clone());
        }
    }
    fs::write(
        root.join(format!("users/{}/README.md", opts.login)),
        router_text(root, &opts.login, &moved)?,
    )?;
    fs::create_dir_all(root.join(".kb"))?;
    fs::write(root.join(IDENTITIES_PATH), identities_text(opts))?;
    // The schema file goes last: a run that stops early still reads as
    // version 0 and can be repeated after the cause is fixed.
    fs::write(
        root.join(SCHEMA_PATH),
        format!("version = {SCHEMA_VERSION}\n"),
    )?;
    Ok(())
}

/// The text of `.kb/identities.toml`, in the format the server reads.
pub fn identities_text(opts: &Options) -> String {
    format!(
        "version = 1\n\n[[person]]\naccount = \"{}:{}\"\nfolder = \"{}\"\n",
        opts.provider, opts.id, opts.login
    )
}

/// The person's new router: one line for each note moved in. It holds no
/// facts. The person adds trigger phrases by hand.
fn router_text(root: &Path, login: &str, moved: &[String]) -> Result<String, Refusal> {
    let mut notes = Vec::new();
    for m in moved {
        collect_notes(root, m, &mut notes)?;
    }
    notes.sort();
    let mut text = format!(
        "---\ntitle: {login} router\nupdated: {}\n---\n# {login} router\n\nThe router of one person. This file points. The notes hold the facts.\nAdd the words that should lead to each note.\n\n",
        today()
    );
    for n in notes {
        text.push_str(&format!("- [{n}]({n})\n"));
    }
    Ok(text)
}

fn collect_notes(root: &Path, rel: &str, out: &mut Vec<String>) -> Result<(), Refusal> {
    let full = root.join(rel);
    let meta = fs::symlink_metadata(&full)?;
    if meta.is_file() {
        if rel.ends_with(".md") {
            out.push(rel.to_owned());
        }
    } else if meta.is_dir() {
        for e in fs::read_dir(&full)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') {
                collect_notes(root, &format!("{rel}/{name}"), out)?;
            }
        }
    }
    Ok(())
}

/// Today in UTC as `YYYY-MM-DD`.
pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    day_text((secs / 86_400) as i64)
}

/// The civil date of a day count since 1970-01-01.
fn day_text(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}
