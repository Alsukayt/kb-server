//! The migration script of the template: schema version 0 to version 1,
//! and version 1 to version 2 (the size limits file, see [`run_limits`]).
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
//! newer, when the working tree is dirty, when a target exists, when the
//! folder sits inside another repository, or when a path it would touch is
//! a link. A run that fails halfway undoes what it did, in reverse order,
//! and says whether the undo worked. If the undo fails too, it prints the
//! exact commands that restore the base by hand.
//!
//! Notes may still name the old paths after the move. The first migration
//! lists each file and line that does, and never rewrites one.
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

mod old_paths;
#[cfg(test)]
mod tests;

/// The failure seam: tests make the Nth step of `apply`, or the undo, fail.
#[cfg(test)]
pub(crate) mod seam {
    use std::cell::Cell;
    use std::io;

    thread_local! {
        static FAIL_AT: Cell<Option<usize>> = const { Cell::new(None) };
        static COUNT: Cell<usize> = const { Cell::new(0) };
        static FAIL_UNDO: Cell<bool> = const { Cell::new(false) };
    }

    /// Resets what it set when dropped.
    pub(crate) struct Seam(bool);

    impl Drop for Seam {
        fn drop(&mut self) {
            if self.0 {
                FAIL_UNDO.with(|c| c.set(false));
            } else {
                FAIL_AT.with(|c| c.set(None));
            }
        }
    }

    pub(crate) fn fail_step(n: usize) -> Seam {
        COUNT.with(|c| c.set(0));
        FAIL_AT.with(|c| c.set(Some(n)));
        Seam(false)
    }

    pub(crate) fn fail_undo() -> Seam {
        FAIL_UNDO.with(|c| c.set(true));
        Seam(true)
    }

    pub(crate) fn step() -> io::Result<()> {
        let n = COUNT.with(|c| {
            c.set(c.get() + 1);
            c.get()
        });
        if FAIL_AT.with(Cell::get) == Some(n) {
            return Err(io::Error::other("injected failure"));
        }
        Ok(())
    }

    pub(crate) fn undo_step() -> io::Result<()> {
        if FAIL_UNDO.with(Cell::get) {
            return Err(io::Error::other("injected undo failure"));
        }
        Ok(())
    }
}

#[cfg(not(test))]
mod seam {
    use std::io;
    pub(crate) fn step() -> io::Result<()> {
        Ok(())
    }
    pub(crate) fn undo_step() -> io::Result<()> {
        Ok(())
    }
}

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
            Action::Move { from, to } => write!(f, "move {} -> {}", clean(from), clean(to)),
            Action::Create { path } => write!(f, "create {}", clean(path)),
        }
    }
}

/// Control characters never reach the output, so a file name cannot forge a
/// line or steer the terminal. kb-checks does the same in its report.
fn clean(s: &str) -> String {
    if cfg!(feature = "break_migrate_control") {
        return s.to_owned();
    }
    s.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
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
    /// The folder is inside a git repository but is not its top level.
    NestedRepo,
    /// A step failed and the changes were undone or could not be.
    ApplyFailed {
        /// What went wrong.
        cause: String,
        /// True when the base is back as it was.
        undone: bool,
        /// When the undo failed: the lines that restore the base by hand.
        restore: Vec<String>,
    },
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
            Refusal::NestedRepo => f.write_str(
                "the folder is inside a git repository but is not its top level: run kb-migrate in the notes repository itself, at its top level",
            ),
            Refusal::ApplyFailed {
                cause,
                undone,
                restore,
            } => {
                if *undone {
                    write!(
                        f,
                        "the migration failed: {cause}. The changes were undone and the base is as it was. Fix the cause and run it again."
                    )
                } else {
                    write!(
                        f,
                        "the migration failed: {cause}. The changes could not be undone. Restore the base by hand:"
                    )?;
                    for line in restore {
                        write!(f, "\n  {line}")?;
                    }
                    Ok(())
                }
            }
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

fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// Runs git. Every call reads only, except `mv`, so optional locks are off:
/// a dry run must not rewrite the index.
fn git(folder: &Path, args: &[&str]) -> Result<String, Refusal> {
    let out = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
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

/// True when the folder lies inside a git repository whose top level is a
/// different folder.
fn inside_other_repository(folder: &Path) -> bool {
    if exists(&folder.join(".git")) {
        return false;
    }
    let Ok(out) = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "--show-toplevel"])
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let top = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    match (fs::canonicalize(&top), fs::canonicalize(folder)) {
        (Ok(a), Ok(b)) => a != b,
        _ => true,
    }
}

/// True when `.kb` holds only a schema file (already read as version 0).
fn kb_holds_only_schema(kb: &Path) -> bool {
    let Ok(entries) = fs::read_dir(kb) else {
        return false;
    };
    let names: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.file_name())
        .collect();
    names.len() == 1 && names[0] == "schema.toml"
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
    if inside_other_repository(root) && !cfg!(feature = "break_migrate_nested") {
        return Err(Refusal::NestedRepo);
    }
    let mut schema_v0 = false;
    match fs::read_to_string(root.join(SCHEMA_PATH)) {
        Ok(text) => match parse_schema(&text) {
            Some(v) if v >= SCHEMA_VERSION => {
                if !cfg!(feature = "break_migrate_schema_current") {
                    return Err(Refusal::AlreadyCurrent(v));
                }
            }
            Some(_) => schema_v0 = true,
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
    if !cfg!(feature = "break_migrate_link") {
        for p in ["users", user_folder.as_str(), ".kb"] {
            if is_link(&root.join(p)) {
                return Err(Refusal::WrongKind(p.to_owned()));
            }
        }
    }
    if !cfg!(feature = "break_migrate_target_exists") {
        if exists(&root.join(".kb")) && !(schema_v0 && kb_holds_only_schema(&root.join(".kb"))) {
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
        let expected = !meta.file_type().is_symlink()
            && if name == FLAT_FOLDER {
                meta.is_dir()
            } else {
                meta.is_file()
            };
        if !expected && !cfg!(feature = "break_migrate_wrong_kind") {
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
    if actions
        .iter()
        .any(|a| matches!(a, Action::Move { from, .. } if from == FLAT_FOLDER))
        && !exists(&root.join(FLAT_FOLDER).join(".sensitive"))
    {
        actions.push(Action::Create {
            path: format!("{user_folder}/{FLAT_FOLDER}/.sensitive"),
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

/// One place in the base that names a path the migration moves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldPath {
    /// The file that names it: where it is now, or on a dry run still is.
    pub file: String,
    /// The line, counted from 1.
    pub line: usize,
    /// The old path as it is named, relative to the root of the notes.
    pub from: String,
    /// The path that takes its place.
    pub to: String,
}

/// What a run did, or on a dry run would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    /// The changes.
    pub actions: Vec<Action>,
    /// Every place that still names a moved path. Listed, never rewritten.
    pub old_paths: Vec<OldPath>,
    /// Notes that could not be searched for old paths.
    pub unread: Vec<String>,
}

/// Plans, and unless this is a dry run, makes the changes. Returns what was
/// done, or what would be done on a dry run. Never commits.
pub fn migrate(opts: &Options) -> Result<Done, Refusal> {
    let actions = plan(opts)?;
    // Searched before the move, so the router the tool writes is not in it.
    let (mut old_paths, mut unread) = old_paths::find(&opts.folder, &actions);
    if !opts.dry_run || cfg!(feature = "break_migrate_dry_run") {
        apply(opts, &actions)?;
        for o in &mut old_paths {
            o.file = old_paths::after(&o.file, &actions);
        }
        old_paths.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
        for u in &mut unread {
            *u = old_paths::after(u, &actions);
        }
    }
    Ok(Done {
        actions,
        old_paths,
        unread,
    })
}

/// The changes of [`migrate`] alone.
pub fn run(opts: &Options) -> Result<Vec<Action>, Refusal> {
    migrate(opts).map(|d| d.actions)
}

/// The lines the tool prints after the changes of the first migration: the
/// places that name an old path, then the second run that has to follow.
pub fn closing_lines(done: &Done, folder: &Path, dry_run: bool) -> Vec<String> {
    let mut out = Vec::new();
    if !done.old_paths.is_empty() {
        out.push("these lines name a path that moves. The tool does not change them:".to_owned());
        let verb = if dry_run { "would move to" } else { "is now" };
        for o in &done.old_paths {
            out.push(format!(
                "  {} line {}: {} {verb} {}",
                clean(&o.file),
                o.line,
                clean(&o.from),
                clean(&o.to)
            ));
        }
    }
    if !done.unread.is_empty() {
        out.push("these could not be searched for old paths. Look at them by hand:".to_owned());
        out.extend(done.unread.iter().map(|u| format!("  {}", clean(u))));
    }
    if cfg!(feature = "break_migrate_second_run") {
        return out;
    }
    let state = if dry_run { "would be" } else { "is now" };
    out.push(format!(
        "the base {state} at schema version {SCHEMA_VERSION}. A second run is needed to reach version {LIMITS_SCHEMA_VERSION}:"
    ));
    out.push("  1. fix the lines listed above, if any".to_owned());
    out.push("  2. review with git status, then commit".to_owned());
    let folder = clean(&folder.display().to_string());
    let quote = if folder.contains(' ') { "\"" } else { "" };
    out.push(format!(
        "  3. cargo run -p kb-migrate -- {quote}{folder}{quote}"
    ));
    out
}

/// What `apply` did so far, so that it can be undone.
#[derive(Default)]
struct Trail {
    users_new: bool,
    user_dir_new: bool,
    kb_new: bool,
    old_schema: Option<Vec<u8>>,
    moves: Vec<(String, String)>,
    files: Vec<PathBuf>,
}

fn apply(opts: &Options, actions: &[Action]) -> Result<(), Refusal> {
    let mut trail = Trail::default();
    match apply_steps(opts, actions, &mut trail) {
        Ok(()) => Ok(()),
        Err(cause) => {
            let cause = cause.to_string();
            if cfg!(feature = "break_migrate_undo") {
                return Err(Refusal::ApplyFailed {
                    cause,
                    undone: true,
                    restore: Vec::new(),
                });
            }
            match undo(opts, &mut trail) {
                Ok(()) => Err(Refusal::ApplyFailed {
                    cause,
                    undone: true,
                    restore: Vec::new(),
                }),
                Err(why) => Err(Refusal::ApplyFailed {
                    cause: format!("{cause}; the undo failed too: {why}"),
                    undone: false,
                    restore: restore_lines(opts, &trail),
                }),
            }
        }
    }
}

fn apply_steps(opts: &Options, actions: &[Action], trail: &mut Trail) -> Result<(), Refusal> {
    let root = &opts.folder;
    let clone = is_clone(root);
    let users = root.join("users");
    let user_dir = root.join(format!("users/{}", opts.login));
    let kb = root.join(".kb");
    trail.users_new = !exists(&users);
    trail.user_dir_new = !exists(&user_dir);
    trail.kb_new = !exists(&kb);
    trail.old_schema = fs::read(root.join(SCHEMA_PATH)).ok();
    fs::create_dir_all(&user_dir)?;
    fs::create_dir_all(&kb)?;
    let mut moved = Vec::new();
    for a in actions {
        seam::step()?;
        match a {
            Action::Move { from, to } => {
                if clone {
                    git(root, &["mv", "--", from, to])?;
                } else {
                    fs::rename(root.join(from), root.join(to))?;
                }
                trail.moves.push((from.clone(), to.clone()));
                moved.push(to.clone());
            }
            Action::Create { path } => {
                let full = root.join(path);
                // The schema file goes last in the list: a run that stops
                // early still reads as version 0.
                let text = if path == SCHEMA_PATH {
                    format!("version = {SCHEMA_VERSION}\n")
                } else if path == IDENTITIES_PATH {
                    identities_text(opts)
                } else if path.ends_with("/README.md") {
                    router_text(root, &opts.login, &moved)?
                } else {
                    String::new()
                };
                if path != SCHEMA_PATH {
                    trail.files.push(full.clone());
                }
                fs::write(full, text)?;
            }
        }
    }
    Ok(())
}

/// Undoes `apply_steps` in reverse order. Stops at the first failure.
fn undo(opts: &Options, trail: &mut Trail) -> Result<(), Refusal> {
    let root = &opts.folder;
    let clone = is_clone(root);
    while let Some(f) = trail.files.pop() {
        seam::undo_step()?;
        match fs::remove_file(&f) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                trail.files.push(f);
                return Err(e.into());
            }
        }
    }
    // The schema file is restored from its old bytes, or removed.
    seam::undo_step()?;
    match &trail.old_schema {
        Some(bytes) => fs::write(root.join(SCHEMA_PATH), bytes)?,
        None => match fs::remove_file(root.join(SCHEMA_PATH)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        },
    }
    while let Some((from, to)) = trail.moves.pop() {
        let step = seam::undo_step().map_err(Refusal::from).and_then(|()| {
            if !exists(&root.join(&to)) {
                return Ok(());
            }
            if clone {
                git(root, &["mv", "--", &to, &from]).map(|_| ())
            } else {
                fs::rename(root.join(&to), root.join(&from)).map_err(Refusal::from)
            }
        });
        if let Err(e) = step {
            trail.moves.push((from, to));
            return Err(e);
        }
    }
    seam::undo_step()?;
    let mut dirs = Vec::new();
    if trail.user_dir_new {
        dirs.push(format!("users/{}", opts.login));
    }
    if trail.users_new {
        dirs.push("users".to_owned());
    }
    if trail.kb_new {
        dirs.push(".kb".to_owned());
    }
    for d in dirs {
        match fs::remove_dir(root.join(&d)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// The exact lines that put the base back by hand after a failed undo.
fn restore_lines(opts: &Options, trail: &Trail) -> Vec<String> {
    let mut lines = Vec::new();
    if is_clone(&opts.folder) {
        lines.push("git restore --staged .".to_owned());
        lines.push("git restore .".to_owned());
    } else {
        for (from, to) in trail.moves.iter().rev() {
            lines.push(format!("move {to} back to {from}"));
        }
    }
    for f in trail.files.iter().rev() {
        lines.push(format!("delete {}", f.display()));
    }
    if trail.old_schema.is_some() {
        lines.push(format!("put the old {SCHEMA_PATH} (version = 0) back"));
    } else {
        lines.push(format!("delete {SCHEMA_PATH} if it exists"));
    }
    lines.push(format!(
        "delete the new folders users/{} and .kb when they are empty or new",
        opts.login
    ));
    lines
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

// Schema version 1 to version 2: the size limits file.

/// The size limits file, relative to the root of the notes.
pub const LIMITS_PATH: &str = kb_core::limits::LIMITS_PATH;

/// The schema version the second migration moves to.
pub const LIMITS_SCHEMA_VERSION: u32 = 2;

/// The schema version of a base: 0 when the schema file is missing.
pub fn schema_version(folder: &Path) -> Result<u32, Refusal> {
    match fs::read_to_string(folder.join(SCHEMA_PATH)) {
        Ok(text) => parse_schema(&text).ok_or(Refusal::SchemaUnreadable),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e.into()),
    }
}

/// Checks every refusal of the migration from version 1 to 2 and lists
/// what would change. Touches nothing. The migration adds
/// `.kb/limits.toml` with the default limits, then sets the schema
/// version to 2. Nothing else changes.
pub fn plan_limits(folder: &Path) -> Result<Vec<Action>, Refusal> {
    if !folder.is_dir() {
        return Err(Refusal::NotAFolder);
    }
    if inside_other_repository(folder) && !cfg!(feature = "break_migrate_nested") {
        return Err(Refusal::NestedRepo);
    }
    let v = schema_version(folder)?;
    if v != SCHEMA_VERSION && !cfg!(feature = "break_migrate2_version") {
        return Err(if v > SCHEMA_VERSION {
            Refusal::AlreadyCurrent(v)
        } else {
            Refusal::SchemaUnreadable
        });
    }
    if is_link(&folder.join(".kb")) && !cfg!(feature = "break_migrate_link") {
        return Err(Refusal::WrongKind(".kb".to_owned()));
    }
    if exists(&folder.join(LIMITS_PATH)) && !cfg!(feature = "break_migrate2_target_exists") {
        return Err(Refusal::TargetExists(LIMITS_PATH.to_owned()));
    }
    if is_clone(folder) && !cfg!(feature = "break_migrate2_dirty") {
        let status = git(folder, &["status", "--porcelain"])?;
        if !status.trim().is_empty() {
            return Err(Refusal::Dirty);
        }
    }
    Ok(vec![
        Action::Create {
            path: LIMITS_PATH.to_owned(),
        },
        Action::Create {
            path: SCHEMA_PATH.to_owned(),
        },
    ])
}

/// Plans, and unless this is a dry run, runs the migration from version 1
/// to 2. A failure undoes what was done. Never commits.
pub fn run_limits(folder: &Path, dry_run: bool) -> Result<Vec<Action>, Refusal> {
    let actions = plan_limits(folder)?;
    if dry_run && !cfg!(feature = "break_migrate2_dry_run") {
        return Ok(actions);
    }
    let old_schema = fs::read(folder.join(SCHEMA_PATH))?;
    let limits = folder.join(LIMITS_PATH);
    let steps = || -> io::Result<()> {
        seam::step()?;
        fs::write(&limits, kb_core::limits::default_text())?;
        seam::step()?;
        // The schema file goes last: a run that stops early still reads as
        // version 1.
        fs::write(
            folder.join(SCHEMA_PATH),
            format!("version = {LIMITS_SCHEMA_VERSION}\n"),
        )
    };
    let Err(cause) = steps() else {
        return Ok(actions);
    };
    let cause = cause.to_string();
    let undo = || -> io::Result<()> {
        seam::undo_step()?;
        if cfg!(feature = "break_migrate2_undo") {
            return Ok(());
        }
        fs::write(folder.join(SCHEMA_PATH), &old_schema)?;
        match fs::remove_file(&limits) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    };
    match undo() {
        Ok(()) => Err(Refusal::ApplyFailed {
            cause,
            undone: true,
            restore: Vec::new(),
        }),
        Err(why) => Err(Refusal::ApplyFailed {
            cause: format!("{cause}; the undo failed too: {why}"),
            undone: false,
            restore: vec![
                format!("delete {LIMITS_PATH}"),
                format!("put {SCHEMA_PATH} back to version = {SCHEMA_VERSION}"),
            ],
        }),
    }
}
