//! Checks 1, 2 and 5: what the notes name and what they link to.

use std::collections::HashSet;
use std::path::Path;

use crate::meta::frontmatter;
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

/// Router, line and path of every path named by a router. Used by check 11.
pub fn router_named_paths(notes: &Notes) -> Vec<(String, usize, String)> {
    named_paths(notes)
        .into_iter()
        .map(|n| (n.router, n.line, n.path))
        .collect()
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

pub const W_PLAIN: &str = "path named in plain text is not in the notes";

/// The top folders of the conventions. A word such as `projects/garden` is
/// read as a path when it starts with one of these, or with a top folder
/// that holds a note. Any other word with a slash and no `.md`, such as
/// `and/or`, is an ordinary word.
const TOP_FOLDERS: &[&str] = &[
    "archive", "logs", "orgs", "people", "projects", "rules", "skills", "users",
];

/// Check 1 in plain text. A word in a router that looks like the path of a
/// note and names nothing warns. It never fails, because a sentence may name
/// a file for another reason. Links, wikilinks and backticks are judged by
/// [`check_router_paths`]. Addresses, placeholders, code and the frontmatter
/// are not read.
pub fn check_router_plain_text(root: &Path, notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_router_plain") {
        return;
    }
    let mut top: HashSet<&str> = TOP_FOLDERS.iter().copied().collect();
    top.extend(
        notes
            .notes
            .iter()
            .filter_map(|n| n.path.split_once('/').map(|(t, _)| t)),
    );
    for n in &notes.notes {
        let (true, Some(text)) = (is_router(&n.path), n.text.as_deref()) else {
            continue;
        };
        for (line, l) in plain_lines(text) {
            let missing = plain_words(&l).any(|w| {
                // An Arabic prefix is written onto the word.
                let bare = w.trim_start_matches(|c| ('\u{600}'..='\u{6ff}').contains(&c));
                let is_missing =
                    |w| plain_path(w, &top).is_some_and(|p| !is_there(root, notes, &p));
                is_missing(w)
                    && (bare == w
                        || !bare.starts_with(|c: char| c.is_ascii_alphanumeric())
                        || is_missing(bare))
            });
            if missing {
                report.push(1, Level::Warn, &n.path, line, W_PLAIN);
            }
        }
    }
}

/// The lines of a router with everything blanked that is not plain text.
fn plain_lines(text: &str) -> Vec<(usize, String)> {
    let keep_code = cfg!(feature = "break_router_plain_code");
    let lines: Vec<(usize, &str)> = if keep_code {
        text.lines().enumerate().map(|(i, l)| (i + 1, l)).collect()
    } else {
        prose_lines(text)
    };
    let skip = frontmatter(text).and_then(|fm| fm.end_line).unwrap_or(0);
    let mut out = Vec::new();
    // A block indented by four spaces is code, but not inside a list.
    let (mut in_list, mut in_code, mut after_blank) = (false, false, true);
    for (line, l) in lines.into_iter().filter(|(line, _)| *line > skip) {
        if l.trim().is_empty() {
            after_blank = true;
            continue;
        }
        let indented = l.starts_with("    ") || l.starts_with('\t');
        in_code = indented && !in_list && (in_code || after_blank);
        if re!(r"^\s*(?:[-*+]|\d+[.)])\s").is_match(l) && !in_code {
            in_list = true;
        } else if !l.starts_with([' ', '\t']) && after_blank {
            in_list = false;
        }
        after_blank = false;
        if in_code && !keep_code {
            continue;
        }
        let mut l = l.to_string();
        for re in [
            re!(r"`[^`]*`"),
            re!(r"\[\[[^\]]*\]\]"),
            re!(r"\[[^\]]*\]\([^)]*\)"),
            re!(r"^ {0,3}\[[^\]]+\]:.*$"),
        ] {
            l = re.replace_all(&l, " ").into_owned();
        }
        if !cfg!(feature = "break_router_plain_url") {
            let address = re!(r"(?i)\b(?:[a-z][a-z0-9+.-]*://|www\.|mailto:|[a-z]:[\\/])[^\s>)|]*");
            l = address.replace_all(&l, " ").into_owned();
        }
        out.push((line, l));
    }
    out
}

/// The words of a line without the punctuation around them.
fn plain_words(l: &str) -> impl Iterator<Item = &str> {
    l.split(|c: char| c.is_whitespace() || ",;:|\"()\u{60c}\u{61b}".contains(c))
        .map(|w| {
            let w = w.trim_matches(|c: char| {
                "[]*'!?\u{2018}\u{2019}\u{201c}\u{201d}\u{ab}\u{bb}\u{61f}".contains(c)
            });
            // `overview.md's` names overview.md.
            let w = w
                .strip_suffix("'s")
                .or_else(|| w.strip_suffix("\u{2019}s"))
                .unwrap_or(w);
            let w = w.trim_end_matches('.');
            w.strip_prefix('_')
                .and_then(|w| w.strip_suffix('_'))
                .unwrap_or(w)
        })
        .filter(|w| !w.is_empty())
}

/// The path a plain word looks like, or `None` for an ordinary word.
fn plain_path(word: &str, top: &HashSet<&str>) -> Option<String> {
    let w = word.split(['#', '?']).next()?;
    let w = w.trim_start_matches("./").trim_start_matches('/');
    if !cfg!(feature = "break_router_plain_placeholder")
        && (w.contains(['<', '>', '*', '{', '}', '$', '[', ']', '%'])
            || w.contains("...")
            || w.contains('\u{2026}')
            || w.contains("YYYY"))
    {
        return None;
    }
    if w.contains(['@', '~', '\\']) {
        return None;
    }
    let first = w.split_once('/').map(|(f, _)| f);
    // `example.invalid/docs/a.md` is an address, and dot folders hold no
    // notes.
    if first.is_some_and(|f| f != ".." && f.contains('.'))
        && !cfg!(feature = "break_router_plain_url")
    {
        return None;
    }
    if w.ends_with(".md") {
        return (w.len() > 3).then(|| w.to_string());
    }
    // Without `.md` the word needs a top folder the notes know. A folder
    // written with its slash, or a file of another kind, is no note.
    let last = w.rsplit('/').next()?;
    let known = first.is_some_and(|f| top.contains(f)) && !last.is_empty() && !last.contains('.');
    (known || (first.is_some() && cfg!(feature = "break_router_plain_words")))
        .then(|| w.to_string())
}

/// True when a plain path names a note, or without `.md` also a folder.
fn is_there(root: &Path, notes: &Notes, p: &str) -> bool {
    is_clean_path(p)
        && (notes.has(p)
            || (!p.ends_with(".md") && (notes.has(&format!("{p}.md")) || root.join(p).exists())))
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
        // Proposals are not notes: no router names them.
        let proposal =
            kb_core::path::is_proposals_path(p) && !cfg!(feature = "break_check_proposals_routing");
        if in_scope && !proposal && !skipped_as_archive(p) && !is_router(p) && !named.contains(p) {
            report.push(2, Level::Warn, p, 0, "note is not named in any router");
        }
    }
}

/// The longest router line, in characters, before check 2 warns.
pub const MAX_ROUTER_LINE: usize = 300;

/// Check 2. A router line holds trigger phrases and a path, not a story. It
/// warns on a line with a date or a line longer than [`MAX_ROUTER_LINE`]
/// characters. Lines inside code fences are not looked at.
pub fn check_router_lines(notes: &Notes, report: &mut Report) {
    const MONTH: &str = "(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)";
    for n in &notes.notes {
        let (Some(text), true) = (n.text.as_deref(), is_router(&n.path)) else {
            continue;
        };
        let all: Vec<(usize, &str)> = if cfg!(feature = "break_router_line_fence") {
            text.lines().enumerate().map(|(i, l)| (i + 1, l)).collect()
        } else {
            prose_lines(text)
        };
        // The frontmatter block is not a router line.
        let skip = match frontmatter(text) {
            Some(fm) if !cfg!(feature = "break_router_line_frontmatter") => {
                fm.end_line.unwrap_or(0)
            }
            _ => 0,
        };
        let all = all.into_iter().filter(|(line, _)| *line > skip);
        let iso =
            re!(r"\b\d{4}-\d{2}-\d{2}\b|\b\d{4}/\d{2}/\d{2}\b|\b\d{1,2}[./]\d{1,2}[./]\d{4}\b");
        let spans = re!(r"`[^`]*`|\]\([^)]*\)");
        let named = regex::Regex::new(&format!(
            r"(?i)\b(?:\d{{1,2}}(?:st|nd|rd|th)?\s+)?{MONTH}\.?\s+(?:\d{{1,2}}(?:st|nd|rd|th)?,?\s+)?\d{{4}}\b"
        ))
        .expect("a fixed pattern compiles");
        for (line, l) in all {
            // A date inside a path or a link target is part of a name.
            let bare = spans.replace_all(l, " ");
            if !cfg!(feature = "break_check_router_date")
                && (iso.is_match(&bare) || named.is_match(&bare))
            {
                report.push(2, Level::Warn, &n.path, line, "router line holds a date");
            }
            if !cfg!(feature = "break_check_router_long") && l.chars().count() > MAX_ROUTER_LINE {
                report.push(
                    2,
                    Level::Warn,
                    &n.path,
                    line,
                    "router line is longer than 300 characters",
                );
            }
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
