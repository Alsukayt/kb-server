//! Check 10: sizes of notes and routers.
//!
//! The limits come from `.kb/limits.toml` (the same file and parser the
//! server uses, kb_core::limits). A missing file gives the defaults. A
//! malformed file fails the run, because the server refuses every write
//! until it is fixed. A note above the warn limit warns. The root router
//! above its limit, or an area router above its limit, fails. Sizes are
//! bytes as the server stores them: CRLF in a clone counts as LF. The
//! settings file is read fail closed: a folder, a link, a read error, bytes
//! that are not UTF-8 or mixed line endings fail.
//! Encrypted files and archive/ are skipped. Logs (files under `logs/`) are
//! measured by check 9 against the log limits, not here.

use std::fs;
use std::io;
use std::path::Path;

use kb_core::limits::{self, Kind, Limits};

use crate::notes::{Notes, skipped_as_archive};
use crate::report::{Level, Report};

pub const CHECK: u8 = 10;
pub const F_LIMITS: &str =
    "the settings file is not valid; the server refuses writes until it is fixed";
pub const W_NOTE: &str = "note is above the warn limit; split it into smaller notes";
pub const F_ROOT: &str = "root router is above its limit; move lines into area routers";
pub const F_AREA: &str = "area router is above its limit; split the area or shorten its lines";

/// Why the settings file cannot be used, as a reason for the report.
type Unusable = &'static str;

/// Reads the bytes of the settings file. `Ok(None)` when it is missing.
/// Fail closed: a path that is not a regular file (a folder, a link, a
/// junction) or a read that fails for any reason but "not found" is
/// unusable. A link is never followed.
fn limits_bytes(path: &Path) -> Result<Option<Vec<u8>>, Unusable> {
    let off = cfg!(feature = "break_check_limits_read");
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) if !off => return Err("it cannot be read"),
        Ok(m) if !m.file_type().is_file() && !off => return Err("it is not a regular file"),
        _ => {}
    }
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(_) if off => Ok(None),
        Err(_) => Err("it cannot be read"),
    }
}

/// The text of the settings file as the server reads it. The server
/// refuses bytes that are not UTF-8 and any CR. A clone may hold the file
/// with CRLF from git's line ending translation; that is accepted only when
/// every line ends in CRLF, and read as LF. Any other CR is unusable.
fn limits_text(bytes: Vec<u8>) -> Result<String, Unusable> {
    let off = cfg!(feature = "break_check_limits_bytes");
    if off {
        return Ok(String::from_utf8_lossy(&bytes).replace("\r\n", "\n"));
    }
    let text = String::from_utf8(bytes).map_err(|_| "it is not UTF-8")?;
    if !text.contains('\r') {
        return Ok(text);
    }
    let lf = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    let cr = text.matches('\r').count();
    if crlf == lf && crlf == cr {
        Ok(text.replace("\r\n", "\n"))
    } else {
        Err("its line endings are mixed")
    }
}

/// Reads the limits from the clone, reporting a file the server would
/// refuse. The report never quotes the file.
pub fn read_limits(root: &Path, report: &mut Report) -> Limits {
    let path = root.join(limits::LIMITS_PATH);
    let text = match limits_bytes(&path).and_then(|b| b.map(limits_text).transpose()) {
        Ok(None) => return Limits::default(),
        Ok(Some(t)) => t,
        Err(why) => {
            let msg = format!("{F_LIMITS}: {why}");
            report.push(CHECK, Level::Fail, limits::LIMITS_PATH, 0, &msg);
            return Limits::default();
        }
    };
    match limits::parse(&text) {
        Ok(l) => l,
        Err(e) => {
            if !cfg!(feature = "break_check_limits_file") {
                let msg = format!("{F_LIMITS}: {e}");
                report.push(CHECK, Level::Fail, limits::LIMITS_PATH, 0, &msg);
            }
            Limits::default()
        }
    }
}

/// Bytes of the file as the server would store it.
fn stored_bytes(root: &Path, path: &str) -> Option<usize> {
    let bytes = fs::read(root.join(path)).ok()?;
    let crlf = bytes.windows(2).filter(|w| w == b"\r\n").count();
    Some(bytes.len() - crlf)
}

pub fn check_sizes(root: &Path, notes: &Notes, l: &Limits, report: &mut Report) {
    for n in &notes.notes {
        if n.encrypted || n.text.is_none() || skipped_as_archive(&n.path) {
            continue;
        }
        let Some(size) = stored_bytes(root, &n.path) else {
            continue;
        };
        match limits::kind_of(&n.path) {
            Kind::RootRouter => {
                if size > l.root_router_max_bytes && !cfg!(feature = "break_check_root_router_size")
                {
                    report.push(CHECK, Level::Fail, &n.path, 0, F_ROOT);
                }
            }
            Kind::AreaRouter => {
                if size > l.area_router_max_bytes && !cfg!(feature = "break_check_area_router_size")
                {
                    report.push(CHECK, Level::Fail, &n.path, 0, F_AREA);
                }
            }
            Kind::Log if !cfg!(feature = "break_check_log_kind") => {}
            Kind::Log | Kind::Note => {
                if size > l.note_warn_bytes && !cfg!(feature = "break_check_note_size") {
                    report.push(CHECK, Level::Warn, &n.path, 0, W_NOTE);
                }
            }
        }
    }
}
