//! Loading the notes folder and the small helpers every check shares.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

/// One markdown file. `text` is `None` when the file cannot be read as
/// text: it is not UTF-8, or it is encrypted. Such a file still counts as
/// existing, so a router line that names it is not a broken route.
pub struct Note {
    pub path: String,
    pub text: Option<String>,
}

/// The notes of one folder, in path order.
pub struct Notes {
    pub notes: Vec<Note>,
    paths: HashSet<String>,
    sensitive: Vec<String>,
}

/// The file that marks a folder as sensitive. It may be empty.
pub const SENSITIVE_MARKER: &str = ".sensitive";

const MAX_DEPTH: usize = 64;

/// Skip point for encrypted files. Slice 8 defines how an encrypted file
/// looks. Until then no file counts as encrypted. When it does, return true
/// here and every check skips the file, because no check can read it.
fn looks_encrypted(_bytes: &[u8]) -> bool {
    false
}

fn readable_text(bytes: Vec<u8>) -> Option<String> {
    if looks_encrypted(&bytes) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

impl Notes {
    /// Reads every `.md` file under `root`. Folders whose name starts with a
    /// dot are skipped (`.git`, `.github`). Symbolic links are skipped.
    pub fn load(root: &Path) -> io::Result<Notes> {
        let mut notes = Vec::new();
        let mut sensitive = Vec::new();
        walk(root, "", 0, &mut notes, &mut sensitive)?;
        notes.sort_by(|a: &Note, b: &Note| a.path.cmp(&b.path));
        let paths = notes.iter().map(|n| n.path.clone()).collect();
        Ok(Notes {
            notes,
            paths,
            sensitive,
        })
    }

    pub fn has(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    /// True when the note sits under a folder that holds a sensitive marker.
    pub fn is_sensitive(&self, path: &str) -> bool {
        if cfg!(feature = "break_sensitive_marker") {
            return false;
        }
        self.sensitive
            .iter()
            .any(|d| d.is_empty() || path.starts_with(&format!("{d}/")))
    }
}

fn walk(
    dir: &Path,
    rel: &str,
    depth: usize,
    notes: &mut Vec<Note>,
    sensitive: &mut Vec<String>,
) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        let child = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if kind.is_dir() {
            if !name.starts_with('.') {
                walk(&e.path(), &child, depth + 1, notes, sensitive)?;
            }
        } else if kind.is_file() {
            if name == SENSITIVE_MARKER {
                sensitive.push(rel.to_string());
            } else if name.ends_with(".md") {
                let text = readable_text(fs::read(e.path())?);
                notes.push(Note { path: child, text });
            }
        }
    }
    Ok(())
}

/// A path under the top level archive/ folder.
pub fn is_archive(path: &str) -> bool {
    path.starts_with("archive/")
}

/// True when checks 2 to 8 skip this note because it is archived. Check 6
/// does not ask: secrets are checked everywhere.
pub fn skipped_as_archive(path: &str) -> bool {
    is_archive(path) && !cfg!(feature = "break_archive_skip")
}

/// The router files: the root README.md, projects/README.md and
/// users/<login>/README.md.
pub fn is_router(path: &str) -> bool {
    if path == "README.md" || path == "projects/README.md" {
        return true;
    }
    let segs: Vec<&str> = path.split('/').collect();
    segs.len() == 3 && segs[0] == "users" && segs[2] == "README.md"
}

/// The login when the path is inside users/<login>/.
pub fn user_of(path: &str) -> Option<&str> {
    let mut segs = path.split('/');
    if segs.next() != Some("users") {
        return None;
    }
    let login = segs.next()?;
    segs.next()?;
    Some(login)
}

/// Lines outside fenced code blocks, with 1 based line numbers.
pub fn prose_lines(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut fence: Option<char> = None;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        let marker = if t.starts_with("```") {
            Some('`')
        } else if t.starts_with("~~~") {
            Some('~')
        } else {
            None
        };
        match (fence, marker) {
            (None, Some(m)) => fence = Some(m),
            (Some(open), Some(m)) if open == m => fence = None,
            (None, None) => out.push((i + 1, line)),
            _ => {}
        }
    }
    out
}

/// A compiled pattern, built once.
macro_rules! re {
    ($p:expr) => {{
        static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        R.get_or_init(|| regex::Regex::new($p).expect("a fixed pattern compiles"))
    }};
}
pub(crate) use re;
