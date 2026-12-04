//! The two text formats of encryption: the encrypted file and the folder
//! marker. Both stay plain ASCII, so git stores them as text.
//!
//! An encrypted file:
//!
//! ```text
//! kb-sealed 1 <key id, 32 hex digits>
//! <base64 of nonce, ciphertext and tag, 76 characters a line>
//! ```
//!
//! The first line names the format, its version and the data key. The body
//! is standard base64 with padding, in lines of 76 characters, the last one
//! shorter or equal, and the file ends with a line break. The associated
//! data binds the ciphertext to its path and its key id
//! ([`file_aad`]), so a ciphertext copied or moved to another path does not
//! decrypt there. checks/kb-checks recognises exactly this format. The same
//! file with every line ending in CRLF, as a clone on Windows may hold it,
//! reads the same; mixed line endings do not.
//!
//! A folder marker, `<folder>/.sensitive`, sits in every encrypted folder,
//! that is every folder listed in KB_ENCRYPTED_FOLDERS (see
//! [`crate::encrypted`]). It is empty until the server's first encrypted
//! write into the folder, which writes the folder's data key into it,
//! wrapped by the master key:
//!
//! ```text
//! # Encrypted folder. Written by the server: do not edit.
//! version = 1
//! key = "<key id, 32 hex digits>"
//! master = "<master key id, 16 hex digits>"
//! wrapped = "<base64 of nonce, wrapped data key and tag>"
//! ```
//!
//! A marker that holds only blank lines and lines starting with `#` has no
//! key yet; a leading byte order mark and CRLF endings are ignored, and a
//! CR not followed by LF makes the marker unreadable. In a
//! folder that is not listed, such an empty marker only allows personal
//! data there (check 7). Any other text that is not exactly these four fields makes the
//! marker unreadable, and the server then refuses every encrypted write and
//! read in that folder rather than guess.

use crate::crypto::{KEY_BYTES, KeyId, NONCE_BYTES, TAG_BYTES, hex};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// The name of the marker file.
pub const MARKER: &str = ".sensitive";
/// The start of an encrypted file's first line.
pub const SEALED_MAGIC: &str = "kb-sealed ";
/// The version of both formats.
pub const VERSION: u32 = 1;
/// Characters per body line of an encrypted file.
pub const LINE: usize = 76;

/// The parts of an encrypted file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedFile {
    /// The data key that encrypted it.
    pub key: KeyId,
    /// The nonce.
    pub nonce: [u8; NONCE_BYTES],
    /// The ciphertext with the tag at its end.
    pub body: Vec<u8>,
}

/// What a file's text is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileForm {
    /// Not an encrypted file.
    Plain,
    /// An encrypted file in this format.
    Sealed(SealedFile),
    /// It starts like an encrypted file but is not one this version reads.
    Malformed,
}

/// True when `text` starts the way an encrypted file starts. Used to
/// refuse such text as the content of a write.
pub fn looks_sealed(text: &str) -> bool {
    text.starts_with(SEALED_MAGIC)
}

/// Reads the text of a file.
pub fn parse_file(text: &str) -> FileForm {
    if !looks_sealed(text) {
        return FileForm::Plain;
    }
    parse_sealed(text).map_or(FileForm::Malformed, FileForm::Sealed)
}

fn parse_sealed(text: &str) -> Option<SealedFile> {
    // A clone on Windows may end every line with CRLF: the same file. Mixed
    // line endings are not the format.
    let normalized;
    let text = if text.contains('\r') {
        let pairs = text.matches("\r\n").count();
        if pairs != text.matches('\r').count() || pairs != text.matches('\n').count() {
            return None;
        }
        normalized = text.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        text
    };
    let body = text.strip_suffix('\n')?;
    let mut lines = body.split('\n');
    let first = lines.next()?;
    let rest = first.strip_prefix(SEALED_MAGIC)?;
    let (version, key) = rest.split_once(' ')?;
    if version != VERSION.to_string() {
        return None;
    }
    let key = KeyId::from_hex(key)?;
    let body_lines: Vec<&str> = lines.collect();
    let (last, full) = body_lines.split_last()?;
    if full.iter().any(|l| l.len() != LINE) || last.is_empty() || last.len() > LINE {
        return None;
    }
    let joined: String = body_lines.concat();
    let raw = STANDARD.decode(joined.as_bytes()).ok()?;
    if raw.len() < NONCE_BYTES + TAG_BYTES {
        return None;
    }
    let (nonce, body) = raw.split_at(NONCE_BYTES);
    Some(SealedFile {
        key,
        nonce: nonce.try_into().ok()?,
        body: body.to_vec(),
    })
}

/// Writes an encrypted file's text.
pub fn format_file(f: &SealedFile) -> String {
    let mut raw = f.nonce.to_vec();
    raw.extend_from_slice(&f.body);
    let b64 = STANDARD.encode(raw);
    let mut out = format!("{SEALED_MAGIC}{VERSION} {}\n", f.key.to_hex());
    for chunk in b64.as_bytes().chunks(LINE) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out
}

/// The associated data of a file: the format, the full path from the
/// repository root and the key id. Moving the ciphertext to any other path
/// makes decryption fail.
pub fn file_aad(path: &str, key: &KeyId) -> Vec<u8> {
    let path_part = if cfg!(feature = "break_seal_path_binding") {
        ""
    } else {
        path
    };
    format!("kb-template file {VERSION}\0{path_part}\0{}", key.to_hex()).into_bytes()
}

/// The associated data of a wrapped data key: the folder it belongs to and
/// its id. `folder` is `""` for the root.
pub fn key_aad(folder: &str, key: &KeyId) -> Vec<u8> {
    format!("kb-template key {VERSION}\0{folder}\0{}", key.to_hex()).into_bytes()
}

/// The text of a folder marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    /// No key yet: the first encrypted write creates one.
    Empty,
    /// The folder's data key, wrapped by the master key.
    Keyed(WrappedKey),
    /// Text this version does not read.
    Unreadable,
}

/// A data key wrapped by a master key. Holds no secret: the key bytes are
/// AES-256-GCM encrypted under the master key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrappedKey {
    /// The data key's id.
    pub key: KeyId,
    /// The id of the master key that wrapped it.
    pub master: [u8; 8],
    /// Nonce, wrapped key and tag.
    pub nonce: [u8; NONCE_BYTES],
    /// The wrapped key and the tag.
    pub body: Vec<u8>,
}

/// Reads a marker's text.
pub fn parse_marker(text: &str) -> Marker {
    // An editor may add a UTF-8 byte order mark; CRLF endings are read by
    // lines() and trim().
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // A lone CR is not a line break here: it would put a key line behind
    // a comment, and a marker read as empty gets a new key. The rule of
    // the encrypted file: every CR is followed by LF.
    let lone_cr = text.matches('\r').count() != text.matches("\r\n").count();
    if lone_cr && !cfg!(feature = "break_marker_lone_cr") {
        return Marker::Unreadable;
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if lines.is_empty() {
        return Marker::Empty;
    }
    parse_keyed(&lines).map_or(Marker::Unreadable, Marker::Keyed)
}

fn quoted(v: &str) -> Option<&str> {
    let inner = v.strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains('"')).then_some(inner)
}

fn parse_keyed(lines: &[&str]) -> Option<WrappedKey> {
    let mut version = None;
    let mut key = None;
    let mut master = None;
    let mut wrapped = None;
    for l in lines {
        let (name, value) = l.split_once('=')?;
        let (name, value) = (name.trim(), value.trim());
        let slot = match name {
            "version" => &mut version,
            "key" => &mut key,
            "master" => &mut master,
            "wrapped" => &mut wrapped,
            _ => return None,
        };
        if slot.replace(value).is_some() {
            return None;
        }
    }
    if version? != VERSION.to_string() {
        return None;
    }
    let key = KeyId::from_hex(quoted(key?)?)?;
    let master: [u8; 8] = crate::crypto::unhex(quoted(master?)?)?.try_into().ok()?;
    let raw = STANDARD.decode(quoted(wrapped?)?).ok()?;
    if raw.len() != NONCE_BYTES + KEY_BYTES + TAG_BYTES {
        return None;
    }
    let (nonce, body) = raw.split_at(NONCE_BYTES);
    Some(WrappedKey {
        key,
        master,
        nonce: nonce.try_into().ok()?,
        body: body.to_vec(),
    })
}

/// Writes a keyed marker's text.
pub fn format_marker(w: &WrappedKey) -> String {
    let mut raw = w.nonce.to_vec();
    raw.extend_from_slice(&w.body);
    format!(
        "# Encrypted folder. Written by the server: do not edit.\n\
         # The key below is wrapped by the master key. Without the master key\n\
         # the notes in this folder cannot be read again.\n\
         version = {VERSION}\n\
         key = \"{}\"\n\
         master = \"{}\"\n\
         wrapped = \"{}\"\n",
        w.key.to_hex(),
        hex(&w.master),
        STANDARD.encode(raw)
    )
}

/// The folder a path sits in: `""` for a file at the root.
pub fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(f, _)| f)
}

/// The marker path of a folder.
pub fn marker_path(folder: &str) -> String {
    if folder.is_empty() {
        MARKER.to_owned()
    } else {
        format!("{folder}/{MARKER}")
    }
}

/// True when the last segment of `path` is the marker's name.
pub fn is_marker_path(path: &str) -> bool {
    path.rsplit('/').next() == Some(MARKER)
}

/// Every folder from the root down to `folder`, the root first:
/// `a/b` gives `""`, `a`, `a/b`.
pub fn ancestors(folder: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    if folder.is_empty() {
        return out;
    }
    let mut at = String::new();
    for seg in folder.split('/') {
        if !at.is_empty() {
            at.push('/');
        }
        at.push_str(seg);
        out.push(at.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(len: usize) -> SealedFile {
        SealedFile {
            key: KeyId([7; 16]),
            nonce: [9; NONCE_BYTES],
            body: (0..len).map(|i| i as u8).collect(),
        }
    }

    #[test]
    fn sealed_file_round_trips_in_lines_of_76() {
        for len in [16, 17, 40, 300, 2000] {
            let f = sample(len);
            let t = format_file(&f);
            assert!(t.starts_with("kb-sealed 1 07070707070707070707070707070707\n"));
            assert!(t.ends_with('\n'));
            let lines: Vec<&str> = t.trim_end().split('\n').skip(1).collect();
            let (last, full) = lines.split_last().unwrap();
            assert!(full.iter().all(|l| l.len() == LINE));
            assert!(!last.is_empty() && last.len() <= LINE);
            assert!(t.is_ascii());
            assert_eq!(parse_file(&t), FileForm::Sealed(f));
        }
    }

    #[test]
    fn sealed_file_parse_is_strict() {
        let t = format_file(&sample(100));
        assert_eq!(parse_file("# Title\n"), FileForm::Plain);
        let cases = [
            t.trim_end().to_owned(),
            t.replacen("kb-sealed 1 ", "kb-sealed 2 ", 1),
            t.replacen("07070707", "0707070G", 1),
            t.replacen("07070707", "0707070", 1),
            // Line endings mixed: only the first line is CRLF.
            t.replacen('\n', "\r\n", 1),
            format!("{t}\n"),
            format!("{t}extra\n"),
            "kb-sealed 1 07070707070707070707070707070707\nAAAA\n".to_owned(),
        ];
        for c in cases {
            assert_eq!(parse_file(&c), FileForm::Malformed, "{c:?}");
        }
    }

    // Review of slice 8, finding 8: a clone on Windows may turn LF into
    // CRLF. The same file with every line ending CRLF reads the same.
    #[test]
    fn sealed_file_with_crlf_line_endings_is_read() {
        for len in [16, 100, 2000] {
            let f = sample(len);
            let t = format_file(&f).replace('\n', "\r\n");
            assert_eq!(parse_file(&t), FileForm::Sealed(f), "{len}");
        }
    }

    // Finding 7: an editor may add a UTF-8 byte order mark.
    #[test]
    fn marker_with_byte_order_mark_is_read() {
        let w = WrappedKey {
            key: KeyId([1; 16]),
            master: [2; 8],
            nonce: [3; NONCE_BYTES],
            body: vec![4; KEY_BYTES + TAG_BYTES],
        };
        let t = format_marker(&w);
        assert_eq!(
            parse_marker(&format!("\u{feff}{t}")),
            Marker::Keyed(w.clone())
        );
        assert_eq!(
            parse_marker(&format!("\u{feff}{}", t.replace('\n', "\r\n"))),
            Marker::Keyed(w)
        );
        assert_eq!(parse_marker("\u{feff}"), Marker::Empty);
        assert_eq!(parse_marker("\u{feff}\r\n"), Marker::Empty);
        assert_eq!(parse_marker("\u{feff}# a comment\n"), Marker::Empty);
    }

    // Second review of slice 8: line breaks that are a lone CR would hide a
    // key behind a comment and read as an empty marker.
    #[test]
    fn marker_with_lone_cr_line_breaks_is_unreadable() {
        let w = WrappedKey {
            key: KeyId([1; 16]),
            master: [2; 8],
            nonce: [3; NONCE_BYTES],
            body: vec![4; KEY_BYTES + TAG_BYTES],
        };
        let t = format_marker(&w);
        assert!(t.starts_with('#'), "the marker starts with a comment");
        for bad in [
            t.replace('\n', "\r"),
            format!("# a comment\r{}", t.replace('\n', "\r\n")),
            "\r".to_owned(),
            "# only a comment\r".to_owned(),
            "\u{feff}\r".to_owned(),
        ] {
            assert_eq!(parse_marker(&bad), Marker::Unreadable, "{bad:?}");
        }
        assert_eq!(parse_marker(&t.replace('\n', "\r\n")), Marker::Keyed(w));
        assert_eq!(parse_marker("\r\n# a comment\r\n"), Marker::Empty);
    }

    #[test]
    fn marker_round_trips_and_is_strict() {
        let w = WrappedKey {
            key: KeyId([1; 16]),
            master: [2; 8],
            nonce: [3; NONCE_BYTES],
            body: vec![4; KEY_BYTES + TAG_BYTES],
        };
        let t = format_marker(&w);
        assert_eq!(parse_marker(&t), Marker::Keyed(w));
        assert_eq!(parse_marker(""), Marker::Empty);
        assert_eq!(parse_marker("\n# only a comment\n  \n"), Marker::Empty);
        assert_eq!(parse_marker("this folder is private\n"), Marker::Unreadable);
        let bad = [
            t.replace("version = 1", "version = 2"),
            t.replace("version = 1", "version = 1\nversion = 1"),
            format!("{t}extra = \"x\"\n"),
            t.replace("key = \"", "key = \"0"),
            t.replace("master = \"0202", "master = \"02"),
            t.lines()
                .filter(|l| !l.starts_with("wrapped"))
                .collect::<Vec<_>>()
                .join("\n"),
        ];
        for b in bad {
            assert_eq!(parse_marker(&b), Marker::Unreadable, "{b}");
        }
    }

    #[test]
    fn folders_and_marker_paths() {
        assert_eq!(folder_of("a.md"), "");
        assert_eq!(folder_of("a/b/c.md"), "a/b");
        assert_eq!(ancestors("a/b"), vec!["", "a", "a/b"]);
        assert_eq!(ancestors(""), vec![""]);
        assert_eq!(marker_path(""), ".sensitive");
        assert_eq!(marker_path("a/b"), "a/b/.sensitive");
        assert!(is_marker_path("a/.sensitive") && is_marker_path(".sensitive"));
        assert!(!is_marker_path("a/x.sensitive"));
    }
}
