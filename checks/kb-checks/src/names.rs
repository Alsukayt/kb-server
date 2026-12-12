//! Check 9, names and logs (version 0.2). Every finding warns.
//!
//! - A file in the top level logs/ folder is `logs/<name>/YYYY-MM.md`, with
//!   `<name>` one lowercase word and a month from 01 to 12, the rule the
//!   server's kb_append applies.
//! - A log file is at most [`LOG_SIZE_LIMIT`] bytes.
//! - A heading names a topic, not a session or a date: it holds no date and
//!   does not start with a word such as "Session" or "Meeting".
//! - Every project folder `projects/<slug>/` holds overview.md, decisions.md
//!   and open-threads.md. The folder log/ is not required: it appears with
//!   its first entry.
//!
//! Logs, archive/, skills/ and a project's log/ folder are skipped by the
//! heading rule, because a log is ordered by date on purpose. The headings
//! of projects/<slug>/decisions.md may hold a date, since each decision
//! carries one; the session words still apply there.

use crate::notes::{Notes, prose_lines, re, skipped_as_archive};
use crate::report::{Level, Report};
use std::collections::BTreeSet;

/// The largest log file that does not warn, in bytes. An invented value;
/// a later version reads it from the settings file in .kb/.
pub const LOG_SIZE_LIMIT: usize = 64 * 1024;

/// The files every project folder holds.
pub const PROJECT_FILES: [&str; 3] = ["overview.md", "decisions.md", "open-threads.md"];

/// Words that, first in a heading, name a session instead of a topic.
/// "call", "sync" and "today" are left out: they start topic headings
/// such as "Call graph", "Sync engine" and "Today view".
pub const SESSION_WORDS: [&str; 6] = [
    "session",
    "meeting",
    "standup",
    "yesterday",
    "tomorrow",
    "notes from",
];

/// A path in the top level logs/ folder.
pub fn is_log(path: &str) -> bool {
    path.starts_with("logs/")
}

/// True when `path` is exactly `logs/<name>/YYYY-MM.md`.
pub fn is_log_layout(path: &str) -> bool {
    if cfg!(feature = "break_check_log_layout") {
        return true;
    }
    re!(r"^logs/[a-z]+/[0-9]{4}-(0[1-9]|1[0-2])\.md$").is_match(path)
}

/// A project's decisions.md: each decision carries its date, so the date
/// rule does not apply to its headings.
fn is_project_decisions(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    segs.len() == 3 && segs[0] == "projects" && segs[2] == "decisions.md"
}

fn in_project_log(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    segs.len() >= 4 && segs[0] == "projects" && segs[2] == "log"
}

fn heading_text(line: &str) -> Option<&str> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    let hashes = t.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &t[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    Some(rest.trim().trim_end_matches('#').trim())
}

/// True when the heading holds a date.
pub fn holds_date(heading: &str) -> bool {
    if cfg!(feature = "break_check_heading_date") {
        return false;
    }
    re!(r"\b[0-9]{4}-[0-9]{2}(-[0-9]{2})?\b").is_match(heading)
        || re!(r"\b[0-9]{1,2}/[0-9]{1,2}/[0-9]{2,4}\b").is_match(heading)
        || re!(r"(?i)\b(jan(uary)?|feb(ruary)?|mar(ch)?|apr(il)?|may|june?|july?|aug(ust)?|sep(t(ember)?)?|oct(ober)?|nov(ember)?|dec(ember)?)\.?\s+([0-9]{1,2}(st|nd|rd|th)?,?\s+)?[0-9]{4}\b")
            .is_match(heading)
        || re!(r"(?i)\b[0-9]{1,2}(st|nd|rd|th)?\s+(jan(uary)?|feb(ruary)?|mar(ch)?|apr(il)?|may|june?|july?|aug(ust)?|sep(t(ember)?)?|oct(ober)?|nov(ember)?|dec(ember)?)\b")
            .is_match(heading)
}

/// True when the heading starts with a word that names a session.
pub fn names_session(heading: &str) -> bool {
    if cfg!(feature = "break_check_heading_session") {
        return false;
    }
    let lower = heading.to_ascii_lowercase();
    SESSION_WORDS.iter().any(|w| {
        lower
            .strip_prefix(w)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
    })
}

/// Check 9.
pub fn check_names(notes: &Notes, report: &mut Report) {
    let mut projects: BTreeSet<String> = BTreeSet::new();
    for n in &notes.notes {
        let p = n.path.as_str();
        if is_log(p) {
            if !is_log_layout(p) {
                report.push(
                    9,
                    Level::Warn,
                    p,
                    0,
                    "a log file is not logs/<name>/YYYY-MM.md",
                );
            }
            let big = n.text.as_ref().is_some_and(|t| t.len() > LOG_SIZE_LIMIT);
            if big && !cfg!(feature = "break_check_log_size") {
                report.push(
                    9,
                    Level::Warn,
                    p,
                    0,
                    "a log file is over 64 KB; start a new month file or split it",
                );
            }
            continue;
        }
        let segs: Vec<&str> = p.split('/').collect();
        if segs.len() >= 3 && segs[0] == "projects" && segs[1] != "archive" {
            projects.insert(segs[1].to_string());
        }
        if skipped_as_archive(p) || p.starts_with("skills/") || in_project_log(p) {
            continue;
        }
        let Some(text) = n.text.as_deref() else {
            continue;
        };
        let dated = is_project_decisions(p) && !cfg!(feature = "break_check_decisions_date");
        for (line, l) in prose_lines(text) {
            let Some(h) = heading_text(l) else {
                continue;
            };
            if !dated && holds_date(h) {
                report.push(
                    9,
                    Level::Warn,
                    p,
                    line,
                    "heading holds a date; name the topic instead",
                );
            } else if names_session(h) {
                report.push(
                    9,
                    Level::Warn,
                    p,
                    line,
                    "heading names a session; name the topic instead",
                );
            }
        }
    }
    if cfg!(feature = "break_check_project_files") {
        return;
    }
    for slug in projects {
        for f in PROJECT_FILES {
            let path = format!("projects/{slug}/{f}");
            if !notes.has(&path) {
                report.push(
                    9,
                    Level::Warn,
                    &path,
                    0,
                    "a project folder is missing this file",
                );
            }
        }
    }
}
