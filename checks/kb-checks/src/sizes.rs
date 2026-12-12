//! Check 9: sizes of notes and routers.
//!
//! The limits come from `.kb/limits.toml` (the same file and parser the
//! server uses, kb_core::limits). A missing file gives the defaults. A
//! malformed file fails the run, because the server refuses every write
//! until it is fixed. A note above the warn limit warns. The root router
//! above its limit, or an area router above its limit, fails. Sizes are
//! bytes as the server stores them: CRLF in a clone counts as LF.
//! Encrypted files and archive/ are skipped.

use std::fs;
use std::path::Path;

use kb_core::limits::{self, Kind, Limits};

use crate::notes::{Notes, skipped_as_archive};
use crate::report::{Level, Report};

pub const CHECK: u8 = 9;
pub const F_LIMITS: &str =
    "the settings file is not valid; the server refuses writes until it is fixed";
pub const W_NOTE: &str = "note is above the warn limit; split it into smaller notes";
pub const F_ROOT: &str = "root router is above its limit; move lines into area routers";
pub const F_AREA: &str = "area router is above its limit; split the area or shorten its lines";

/// Reads the limits from the clone, reporting a malformed file.
fn read_limits(root: &Path, report: &mut Report) -> Limits {
    let Ok(bytes) = fs::read(root.join(limits::LIMITS_PATH)) else {
        return Limits::default();
    };
    let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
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

pub fn check_sizes(root: &Path, notes: &Notes, report: &mut Report) {
    let l = read_limits(root, report);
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
            Kind::Note => {
                if size > l.note_warn_bytes && !cfg!(feature = "break_check_note_size") {
                    report.push(CHECK, Level::Warn, &n.path, 0, W_NOTE);
                }
            }
        }
    }
}
