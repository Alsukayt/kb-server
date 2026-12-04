//! Loading the notes folder and the small helpers every check shares.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// One markdown file. `text` is `None` when the file cannot be read as
/// text: it is binary or encrypted. Such a file still counts as existing, so
/// a router line that names it is not a broken route.
pub struct Note {
    pub path: String,
    pub text: Option<String>,
    /// True when the file is in the server's encrypted file format.
    pub encrypted: bool,
}

/// The notes of one folder, in path order.
pub struct Notes {
    pub notes: Vec<Note>,
    paths: HashSet<String>,
    sensitive: Vec<String>,
    /// The folders whose marker holds a wrapped key: encrypted folders.
    keyed: Vec<String>,
    /// Files named like the marker, but not exactly `.sensitive`.
    pub misnamed_markers: Vec<String>,
}

/// The file that marks a folder as sensitive. It may be empty.
pub const SENSITIVE_MARKER: &str = ".sensitive";

/// True when a marker's text holds a wrapped key, the line
/// `wrapped = "..."` the server writes (src/core/src/seal.rs). Such a
/// folder is encrypted. A byte order mark and CRLF line endings are allowed.
pub fn marker_has_key(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    text.lines().any(|l| {
        l.trim()
            .strip_prefix("wrapped")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    })
}

/// True for a file name that looks like the marker but is not exactly
/// `.sensitive`: another letter case, or an extension (`.Sensitive`,
/// `.sensitive.txt`). Such a file marks nothing.
pub fn is_misnamed_marker(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name != SENSITIVE_MARKER && (lower == SENSITIVE_MARKER || lower.starts_with(".sensitive."))
}

/// How deep both walks go. A folder below this depth is not read.
const MAX_DEPTH: usize = 64;

/// Check 6 does not read a file larger than this. It warns instead.
pub const MAX_SCAN_BYTES: u64 = 4 * 1024 * 1024;

/// A NUL byte in this many first bytes marks a binary file.
const BINARY_PROBE: usize = 8192;

/// The first line of an encrypted file starts with this, then the format
/// version and the key id (src/core/src/seal.rs).
const SEALED_MAGIC: &str = "kb-sealed 1 ";
/// Characters per base64 line of an encrypted file.
const SEALED_LINE: usize = 76;
/// The fewest bytes an encrypted body holds: a 12 byte nonce and a 16 byte
/// tag.
const SEALED_MIN_BYTES: usize = 28;

/// True for a file in exactly the server's encrypted file format
/// (src/core/src/seal.rs): the line `kb-sealed 1 <32 lowercase hex>`, then
/// standard base64 with padding in lines of 76 characters, the last one 1
/// to 76, decoding to at least 28 bytes, and a final line break. Every
/// check skips such a file, because no check can read it, and check 6
/// warns for each one. Anything else is read as text, so a note cannot
/// hide from the checks by starting with the same words.
pub fn looks_encrypted(bytes: &[u8]) -> bool {
    if cfg!(feature = "break_encrypted_format") {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    // A clone on Windows may end every line with CRLF. Mixed endings are
    // not the format.
    let normalized;
    let text = if text.contains('\r') {
        let pairs = text.matches("\r\n").count();
        if pairs != text.matches('\r').count() || pairs != text.matches('\n').count() {
            return false;
        }
        normalized = text.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        text
    };
    let Some(body) = text.strip_suffix('\n') else {
        return false;
    };
    let mut lines = body.split('\n');
    let Some(key) = lines.next().and_then(|l| l.strip_prefix(SEALED_MAGIC)) else {
        return false;
    };
    if key.len() != 32 || !key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return false;
    }
    let rest: Vec<&str> = lines.collect();
    let Some((last, full)) = rest.split_last() else {
        return false;
    };
    if full.iter().any(|l| l.len() != SEALED_LINE) || last.is_empty() || last.len() > SEALED_LINE {
        return false;
    }
    let joined: String = rest.concat();
    let pad = joined.len() - joined.trim_end_matches('=').len();
    let data = &joined[..joined.len() - pad];
    let alphabet = |b: u8| b.is_ascii_alphanumeric() || b == b'+' || b == b'/';
    if !joined.len().is_multiple_of(4) || pad > 2 || !data.bytes().all(alphabet) {
        return false;
    }
    joined.len() / 4 * 3 - pad >= SEALED_MIN_BYTES
}

/// What the bytes of a file turned into.
#[derive(Debug, PartialEq, Eq)]
pub enum Decoded {
    /// UTF-8 text. A leading byte order mark is removed.
    Utf8(String),
    /// UTF-16 text with a byte order mark, decoded.
    Utf16(String),
    /// Not valid UTF-8. Each invalid sequence became U+FFFD.
    Lossy(String),
    /// A NUL byte near the start: not text.
    Binary,
    /// Encrypted: no check can read it.
    Encrypted,
}

impl Decoded {
    /// The text, when there is one.
    pub fn text(self) -> Option<String> {
        match self {
            Decoded::Utf8(t) | Decoded::Utf16(t) | Decoded::Lossy(t) => Some(t),
            Decoded::Binary | Decoded::Encrypted => None,
        }
    }
}

fn utf16(body: &[u8], little: bool) -> String {
    let units = body.as_chunks::<2>().0.iter().map(|p| {
        if little {
            u16::from_le_bytes(*p)
        } else {
            u16::from_be_bytes(*p)
        }
    });
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Turns the bytes of a file into text. A byte order mark decides UTF-16.
/// Otherwise a NUL byte near the start means binary, valid UTF-8 is read as
/// it is, and anything else is decoded with replacement characters, so the
/// text is still scanned.
pub fn decode(bytes: &[u8], encrypted: bool) -> Decoded {
    if encrypted {
        return Decoded::Encrypted;
    }
    if let Some(body) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Decoded::Utf16(utf16(body, true));
    }
    if let Some(body) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Decoded::Utf16(utf16(body, false));
    }
    let bytes = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(body) if !cfg!(feature = "break_strip_bom") => body,
        _ => bytes,
    };
    if bytes.iter().take(BINARY_PROBE).any(|b| *b == 0) {
        return Decoded::Binary;
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Decoded::Utf8(t.to_string()),
        Err(_) => Decoded::Lossy(String::from_utf8_lossy(bytes).into_owned()),
    }
}

impl Notes {
    /// Reads every `.md` file under `root`. Folders whose name starts with a
    /// dot are skipped (`.git`, `.github`). Symbolic links are skipped.
    /// Check 6 does not rely on this walk: it has its own, see [`scan`].
    pub fn load(root: &Path) -> io::Result<Notes> {
        let mut found = Found::default();
        walk(root, "", 0, &mut found)?;
        let Found {
            mut notes,
            sensitive,
            keyed,
            mut misnamed_markers,
        } = found;
        notes.sort_by(|a: &Note, b: &Note| a.path.cmp(&b.path));
        misnamed_markers.sort();
        let paths = notes.iter().map(|n| n.path.clone()).collect();
        Ok(Notes {
            notes,
            paths,
            sensitive,
            keyed,
            misnamed_markers,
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

    /// True when the note sits under a folder whose marker holds a key.
    pub fn in_keyed_folder(&self, path: &str) -> bool {
        self.keyed
            .iter()
            .any(|d| d.is_empty() || path.starts_with(&format!("{d}/")))
    }
}

/// What the walk of [`Notes::load`] collects.
#[derive(Default)]
struct Found {
    notes: Vec<Note>,
    sensitive: Vec<String>,
    keyed: Vec<String>,
    misnamed_markers: Vec<String>,
}

fn walk(dir: &Path, rel: &str, depth: usize, found: &mut Found) -> io::Result<()> {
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
        let child = join(rel, &name);
        if kind.is_dir() {
            if !name.starts_with('.') {
                walk(&e.path(), &child, depth + 1, found)?;
            }
        } else if kind.is_file() {
            if name == SENSITIVE_MARKER {
                found.sensitive.push(rel.to_string());
                if marker_has_key(&fs::read(e.path())?) {
                    found.keyed.push(rel.to_string());
                }
            } else if is_misnamed_marker(&name) {
                found.misnamed_markers.push(child);
            } else if name.ends_with(".md") {
                let bytes = fs::read(e.path())?;
                let encrypted = looks_encrypted(&bytes);
                let text = decode(&bytes, encrypted).text();
                found.notes.push(Note {
                    path: child,
                    text,
                    encrypted,
                });
            }
        }
    }
    Ok(())
}

fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{rel}/{name}")
    }
}

// ------------------------------------------------- the walk of check 6

/// What check 6 made of one file or folder.
pub enum Scanned {
    /// Text to scan. `warning` says when the text came from a fallback
    /// decoding, so that the fallback is never silent.
    Text {
        path: String,
        text: String,
        warning: Option<&'static str>,
    },
    /// Not scanned, and why. Check 6 reports each one as a warning.
    Skipped { path: String, reason: &'static str },
}

pub const W_UTF16: &str = "file is UTF-16 text, scanned after decoding";
pub const W_LOSSY: &str = "file is not UTF-8 text, scanned after lossy decoding";
pub const W_BINARY: &str = "binary file, not scanned";
pub const W_ENCRYPTED: &str = "file looks encrypted, not scanned";
pub const W_LARGE: &str = "file is larger than the scan limit, not scanned";
pub const W_SYMLINK: &str = "symbolic link, not followed";
pub const W_NAME: &str = "name is not UTF-8, not scanned";
pub const W_DEPTH: &str = "folder is deeper than the walk limit, not scanned";
pub const W_OTHER: &str = "not a regular file, not scanned";
pub const W_FILE_UNREADABLE: &str = "file cannot be read, not scanned";
pub const W_DIR_UNREADABLE: &str = "folder cannot be read, not scanned";

/// The kind of one entry of a folder, as the walk sees it. A link is never
/// followed, so its target's kind does not matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Symlink,
    Other,
}

/// One entry of a folder.
pub struct Entry {
    pub name: OsString,
    pub path: PathBuf,
    pub kind: Kind,
}

/// Lists a folder without following links.
fn list_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let kind = match e.file_type() {
            Ok(t) if t.is_symlink() => Kind::Symlink,
            Ok(t) if t.is_dir() => Kind::Dir,
            Ok(t) if t.is_file() => Kind::File,
            _ => Kind::Other,
        };
        out.push(Entry {
            name: e.file_name(),
            path: e.path(),
            kind,
        });
    }
    Ok(out)
}

/// The walk of check 6: every regular file under `root` except `.git`,
/// whatever its name or extension. Every file or folder it does not read is
/// listed with the reason. An error only when `root` itself cannot be read.
pub fn scan(root: &Path) -> io::Result<Vec<Scanned>> {
    scan_with(root, &list_dir)
}

/// [`scan`] with the folder listing passed in, so a test can hand it any
/// kind of entry.
pub fn scan_with(
    root: &Path,
    list: &dyn Fn(&Path) -> io::Result<Vec<Entry>>,
) -> io::Result<Vec<Scanned>> {
    let mut out = Vec::new();
    scan_dir(root, "", 0, list, &mut out)?;
    Ok(out)
}

fn scan_dir(
    dir: &Path,
    rel: &str,
    depth: usize,
    list: &dyn Fn(&Path) -> io::Result<Vec<Entry>>,
    out: &mut Vec<Scanned>,
) -> io::Result<()> {
    let mut entries = match list(dir) {
        Ok(e) => e,
        Err(e) if depth == 0 => return Err(e),
        Err(_) => {
            out.push(Scanned::Skipped {
                path: rel.to_string(),
                reason: W_DIR_UNREADABLE,
            });
            return Ok(());
        }
    };
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    for e in entries {
        if e.name == ".git" {
            continue;
        }
        let child = join(rel, &e.name.to_string_lossy());
        let skip = |reason| Scanned::Skipped {
            path: child.clone(),
            reason,
        };
        let Some(name) = e.name.to_str() else {
            out.push(skip(W_NAME));
            continue;
        };
        if cfg!(feature = "break_secret_scan_all_files")
            && (name.starts_with('.') || (e.kind == Kind::File && !name.ends_with(".md")))
        {
            continue;
        }
        match e.kind {
            Kind::Symlink => out.push(skip(W_SYMLINK)),
            Kind::Other => out.push(skip(W_OTHER)),
            Kind::Dir if depth + 1 > MAX_DEPTH => out.push(skip(W_DEPTH)),
            Kind::Dir => scan_dir(&e.path, &child, depth + 1, list, out)?,
            Kind::File => out.push(scan_file(&e.path, child.clone())),
        }
    }
    Ok(())
}

fn scan_file(path: &Path, rel: String) -> Scanned {
    let skip = |reason| Scanned::Skipped {
        path: rel.clone(),
        reason,
    };
    match fs::symlink_metadata(path) {
        Ok(m) if m.len() > MAX_SCAN_BYTES => return skip(W_LARGE),
        Ok(_) => {}
        Err(_) => return skip(W_FILE_UNREADABLE),
    }
    let Ok(bytes) = fs::read(path) else {
        return skip(W_FILE_UNREADABLE);
    };
    let (text, warning) = match decode(&bytes, looks_encrypted(&bytes)) {
        Decoded::Utf8(t) => (t, None),
        Decoded::Utf16(t) => (t, Some(W_UTF16)),
        Decoded::Lossy(t) => (t, Some(W_LOSSY)),
        Decoded::Binary => return skip(W_BINARY),
        Decoded::Encrypted => return skip(W_ENCRYPTED),
    };
    Scanned::Text {
        path: rel,
        text,
        warning,
    }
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
