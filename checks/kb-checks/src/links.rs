//! Checks 1, 2 and 5: what the notes name and what they link to.

use std::collections::HashSet;

use crate::notes::{Notes, is_archive, is_router, prose_lines, re, skipped_as_archive, user_of};
use crate::report::{Level, Report};

/// One thing in a line that can name a file: the target of a markdown link
/// or the text of a backticked span.
pub struct Reference {
    pub line: usize,
    pub target: String,
    pub is_link: bool,
}

/// Every link target and backticked span outside fenced code blocks.
pub fn references(text: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    for (line, l) in prose_lines(text) {
        for c in re!(r"\]\(\s*<?([^)\s>]+)").captures_iter(l) {
            out.push(Reference {
                line,
                target: c[1].to_string(),
                is_link: true,
            });
        }
        for c in re!(r"`([^`\s]+)`").captures_iter(l) {
            out.push(Reference {
                line,
                target: c[1].to_string(),
                is_link: false,
            });
        }
    }
    out
}

/// The path a router reference names, or `None` when it names none.
/// A path is recognised when, after cutting a `#fragment` or `?query`, it
/// ends in `.md`, has no scheme, and holds none of `< > * { } $` (those mark
/// a placeholder or a pattern such as `users/<login>/README.md`). A leading
/// `./` or `/` is dropped. Paths are relative to the root of the notes, the
/// same way the tools read them.
pub fn router_path(target: &str) -> Option<String> {
    let t = target.split(['#', '?']).next()?;
    if t.contains("://") || t.starts_with("mailto:") || t.contains(['<', '>', '*', '{', '}', '$']) {
        return None;
    }
    let t = t.trim_start_matches("./").trim_start_matches('/');
    (t.ends_with(".md") && t.len() > 3).then(|| t.to_string())
}

/// Joins a link target to the folder of the note that holds it and removes
/// `.` and `..` segments. `None` when the result leaves the root.
fn resolve(from: &str, target: &str) -> Option<String> {
    let t = target.split(['#', '?']).next()?;
    if t.contains("://") || t.starts_with("mailto:") {
        return None;
    }
    let mut segs: Vec<&str> = match from.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').collect(),
        None => Vec::new(),
    };
    for s in t.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop()?;
            }
            other => segs.push(other),
        }
    }
    Some(segs.join("/"))
}

/// Paths named by routers, with the router and line that name them.
fn named_paths(notes: &Notes) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for n in &notes.notes {
        let (true, Some(text)) = (is_router(&n.path), n.text.as_deref()) else {
            continue;
        };
        for r in references(text) {
            if let Some(p) = router_path(&r.target) {
                out.push((n.path.clone(), r.line, p));
            }
        }
    }
    out
}

fn is_clean_path(p: &str) -> bool {
    p.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Check 1. A path named in a router that does not exist fails. A path that
/// exists under archive/ warns.
pub fn check_router_paths(notes: &Notes, report: &mut Report) {
    for (router, line, p) in named_paths(notes) {
        if !is_clean_path(&p) || !notes.has(&p) {
            if !cfg!(feature = "break_check_router_paths") {
                report.push(
                    1,
                    Level::Fail,
                    &router,
                    line,
                    "path named in the router does not exist",
                );
            }
        } else if is_archive(&p) && !cfg!(feature = "break_check_router_archive") {
            report.push(1, Level::Warn, &router, line, "router points into archive/");
        }
    }
}

/// Check 2. Every note under projects/ and users/ is named by a router.
pub fn check_unnamed_notes(notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_unnamed_notes") {
        return;
    }
    let named: HashSet<String> = named_paths(notes).into_iter().map(|(_, _, p)| p).collect();
    for n in &notes.notes {
        let p = n.path.as_str();
        let in_scope = p.starts_with("projects/") || p.starts_with("users/");
        if in_scope && !skipped_as_archive(p) && !is_router(p) && !named.contains(p) {
            report.push(2, Level::Warn, p, 0, "note is not named in any router");
        }
    }
}

/// Check 5. A note outside a person's own folder must not point into that
/// person's personal/ folder. It points when its text holds the path
/// `users/<login>/personal` (root relative, in any form) or a markdown link
/// that resolves to it from the note's own folder.
pub fn check_personal_links(notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_personal_links") {
        return;
    }
    for n in &notes.notes {
        let Some(text) = n.text.as_deref() else {
            continue;
        };
        if skipped_as_archive(&n.path) {
            continue;
        }
        let own = user_of(&n.path);
        let mut lines: Vec<usize> = Vec::new();
        for (line, l) in prose_lines(text) {
            let hit = re!(r"users/([a-z0-9_-]+)/personal(?:/|[^A-Za-z0-9_-]|$)")
                .captures_iter(l)
                .any(|c| Some(&c[1]) != own);
            if hit {
                lines.push(line);
            }
        }
        for r in references(text).iter().filter(|r| r.is_link) {
            let Some(full) = resolve(&n.path, &r.target) else {
                continue;
            };
            let mut segs = full.split('/');
            if let (Some("users"), Some(login), Some("personal")) =
                (segs.next(), segs.next(), segs.next())
                && Some(login) != own
            {
                lines.push(r.line);
            }
        }
        lines.sort_unstable();
        lines.dedup();
        for line in lines {
            report.push(
                5,
                Level::Warn,
                &n.path,
                line,
                "shared note points into a personal folder",
            );
        }
    }
}
