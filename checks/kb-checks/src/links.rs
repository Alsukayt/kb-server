//! Checks 1, 2 and 5: what the notes name and what they link to.

use std::collections::HashSet;

use crate::notes::{Notes, is_archive, is_router, prose_lines, re, skipped_as_archive, user_of};
use crate::report::{Level, Report};

/// How a reference was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    /// A markdown link `[text](path)` or a reference definition
    /// `[label]: path`.
    Link,
    /// A backticked span.
    Code,
    /// An Obsidian wikilink `[[path]]`, `[[path|alias]]` or `[[path#heading]]`.
    Wiki,
}

/// One thing in a line that can name a file.
pub struct Reference {
    pub line: usize,
    pub target: String,
    pub kind: RefKind,
}

/// Every link target, reference definition, wikilink and backticked span
/// outside fenced code blocks.
pub fn references(text: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    let forms = !cfg!(feature = "break_router_link_forms");
    for (line, l) in prose_lines(text) {
        let mut push = |target: &str, kind| {
            out.push(Reference {
                line,
                target: target.to_string(),
                kind,
            })
        };
        for c in re!(r"\]\(\s*<?([^)\s>]+)").captures_iter(l) {
            push(&c[1], RefKind::Link);
        }
        if forms {
            if let Some(c) = re!(r"^ {0,3}\[[^\]^][^\]]*\]:\s*<?([^\s>]+)").captures(l) {
                push(&c[1], RefKind::Link);
            }
            for c in re!(r"\[\[([^\]|#]+)(?:[#|][^\]]*)?\]\]").captures_iter(l) {
                push(c[1].trim(), RefKind::Wiki);
            }
        }
        for c in re!(r"`([^`\s]+)`").captures_iter(l) {
            push(&c[1], RefKind::Code);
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

/// The path a wikilink names, root relative like every router path.
/// Obsidian leaves out `.md`, so a target with no file extension names the
/// note `<target>.md`. A target with another extension (`diagram.png`)
/// names no note.
fn wiki_path(target: &str) -> Option<String> {
    if target.ends_with(".md") {
        return router_path(target);
    }
    let last = target.rsplit('/').next()?;
    let attachment = last.rsplit_once('.').is_some_and(|(_, ext)| {
        (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    if attachment {
        return None;
    }
    router_path(&format!("{target}.md"))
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

/// A path named by a router. `bare` is true for a name with no `/` that
/// was not written as a markdown link, for example `overview.md` in a
/// sentence about projects.
struct Named {
    router: String,
    line: usize,
    path: String,
    bare: bool,
}

/// Paths named by routers, with the router and line that name them.
fn named_paths(notes: &Notes) -> Vec<Named> {
    let mut out = Vec::new();
    for n in &notes.notes {
        let (true, Some(text)) = (is_router(&n.path), n.text.as_deref()) else {
            continue;
        };
        for r in references(text) {
            let path = match r.kind {
                RefKind::Wiki => wiki_path(&r.target),
                RefKind::Link | RefKind::Code => router_path(&r.target),
            };
            if let Some(path) = path {
                out.push(Named {
                    router: n.path.clone(),
                    line: r.line,
                    bare: r.kind != RefKind::Link && !path.contains('/'),
                    path,
                });
            }
        }
    }
    out
}

fn is_clean_path(p: &str) -> bool {
    p.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Check 1. A path named in a router that does not exist fails. A bare name
/// that is not a file at the root only warns, because prose often names a
/// file without its folder. A path that exists under archive/ warns.
pub fn check_router_paths(notes: &Notes, report: &mut Report) {
    for Named {
        router,
        line,
        path: p,
        bare,
    } in named_paths(notes)
    {
        if !is_clean_path(&p) || !notes.has(&p) {
            if cfg!(feature = "break_check_router_paths") {
                continue;
            }
            let (level, message) = if bare {
                (Level::Warn, "name in the router is not a file at the root")
            } else {
                (Level::Fail, "path named in the router does not exist")
            };
            report.push(1, level, &router, line, message);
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
    let named: HashSet<String> = named_paths(notes).into_iter().map(|n| n.path).collect();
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
        for r in references(text).iter().filter(|r| r.kind == RefKind::Link) {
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
