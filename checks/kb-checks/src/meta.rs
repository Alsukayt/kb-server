//! Checks 3 and 4: the frontmatter of each note.

use std::path::Path;
use std::process::Command;

use crate::notes::{Notes, skipped_as_archive};
use crate::report::{Level, Report};

/// The top level fields of a frontmatter block, with line numbers.
pub struct Frontmatter {
    pub fields: Vec<(usize, String, String)>,
    pub closed: bool,
    /// The 1-based line number of the closing `---`, when there is one.
    pub end_line: Option<usize>,
}

/// Reads the block at the top of a note: a first line `---`, then fields,
/// then a closing `---`. Indented lines, comments and list items are not
/// fields. A leading byte order mark is ignored. `None` when the note has
/// no frontmatter.
pub fn frontmatter(text: &str) -> Option<Frontmatter> {
    let text = match text.strip_prefix('\u{FEFF}') {
        Some(t) if !cfg!(feature = "break_strip_bom") => t,
        _ => text,
    };
    let mut lines = text.lines().enumerate();
    let (_, first) = lines.next()?;
    if first.trim_end() != "---" {
        return None;
    }
    let mut fields = Vec::new();
    for (i, line) in lines {
        if line.trim_end() == "---" {
            return Some(Frontmatter {
                fields,
                closed: true,
                end_line: Some(i + 1),
            });
        }
        if line.starts_with([' ', '\t', '#', '-']) {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            fields.push((i + 1, k.trim().to_string(), v.trim().to_string()));
        }
    }
    Some(Frontmatter {
        fields,
        closed: false,
        end_line: None,
    })
}

/// Skills carry their own frontmatter (name, description) and are checked
/// by SkillEvaluator, not by check 4.
fn is_skill(path: &str) -> bool {
    path.starts_with("skills/")
}

/// Check 4. Frontmatter holds only title and updated.
pub fn check_frontmatter(notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_frontmatter") {
        return;
    }
    for n in &notes.notes {
        let Some(text) = n.text.as_deref() else {
            continue;
        };
        if skipped_as_archive(&n.path) || is_skill(&n.path) {
            continue;
        }
        let Some(fm) = frontmatter(text) else {
            continue;
        };
        for (line, key, _) in &fm.fields {
            if key != "title" && key != "updated" {
                report.push(
                    4,
                    Level::Warn,
                    &n.path,
                    *line,
                    "frontmatter holds a field other than title and updated",
                );
            }
        }
        if !fm.closed {
            report.push(4, Level::Warn, &n.path, 1, "frontmatter is not closed");
        }
    }
}

/// A date `YYYY-MM-DD`, quotes allowed, as a sortable string.
fn parse_day(value: &str) -> Option<String> {
    let v = value.trim().trim_matches(['"', '\'']);
    let b = v.as_bytes();
    let shape = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shape {
        return None;
    }
    let month: u32 = v[5..7].parse().ok()?;
    let day: u32 = v[8..10].parse().ok()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then(|| v.to_string())
}

/// The calendar day of the last commit that touched the file, from the git
/// command line. `Ok(None)` when git has no commit for it (a new file).
fn last_commit_day(root: &Path, path: &str) -> Result<Option<String>, ()> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["log", "-1", "--format=%cs", "--"])
        .arg(path)
        .output()
        .map_err(|_| ())?;
    if !out.status.success() {
        return Err(());
    }
    let day = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(parse_day(&day))
}

/// Check 3. The updated field is not older than the last commit of the
/// file, compared as calendar days. A note with no updated field, or no
/// commit yet, has nothing to compare. A folder that is not a git clone
/// gives one finding for the folder.
pub fn check_updated_date(root: &Path, notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_updated_date") {
        return;
    }
    let mut git_missing = false;
    for n in &notes.notes {
        let Some(text) = n.text.as_deref() else {
            continue;
        };
        if skipped_as_archive(&n.path) {
            continue;
        }
        let Some(fm) = frontmatter(text) else {
            continue;
        };
        let Some((line, _, value)) = fm.fields.iter().find(|(_, k, _)| k == "updated") else {
            continue;
        };
        let Some(updated) = parse_day(value) else {
            report.push(
                3,
                Level::Warn,
                &n.path,
                *line,
                "updated is not a date in the form YYYY-MM-DD",
            );
            continue;
        };
        match last_commit_day(root, &n.path) {
            Ok(Some(commit)) if updated < commit => report.push(
                3,
                Level::Warn,
                &n.path,
                *line,
                "updated is older than the last commit of the file",
            ),
            Ok(_) => {}
            Err(()) => git_missing = true,
        }
    }
    if git_missing {
        report.push(
            3,
            Level::Warn,
            ".",
            0,
            "git history is not available, the updated check did not run",
        );
    }
}
