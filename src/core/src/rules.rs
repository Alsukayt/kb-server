//! Standing rules: which files hold them, how they are put together, and the
//! short absolute rules that ride on errors.
//!
//! The rule files form a list, organization first: `rules/org.md`, then the
//! caller's `users/<folder>/preferences.md`. A file that does not exist is
//! skipped without a word. One that is a link or a submodule is not read: the
//! full block lists it under `unreadable` with its path and a fixed reason,
//! never content, and so do the short absolute rules on an error. Any other
//! failure to read a rule file fails the read of the rules. The write tools
//! check the rule files themselves before writing; see the tools module.
//! The full block names each file and keeps the
//! order, under one fixed sentence ([`PRECEDENCE`]) saying that a personal
//! rule never overrides an organization rule.
//!
//! The short absolute rules are the lines of every absolute rules section in
//! the same files, in the same order, at most [`MAX_ABSOLUTE_BYTES`] in all.
//! A rule file with text but no absolute rules section fails closed: its
//! first section of level 2 stands in, or without one its body, so the
//! short block is never empty while a rule file has text.
//! Whole lines are kept in order until the next line would pass the cap;
//! from then on every line is left out, the personal file's too, so a short
//! personal line never takes the place of an organization line. The lines
//! left out are counted. Every response but kb_router's carries only these,
//! errors included, never the full block: a long rules block on an error was
//! once refused by the model as untrusted text, and a long block on every
//! answer drowned the reply in the language of the rules. The owner's order
//! is kept, so the rule broken most often belongs on the last line of the
//! section, read last before a reply.
//!
//! The accepted heading: an ATX heading of level 2 (exactly two `#`) whose
//! words are `Absolute rules`, in any case, with any run of spaces or tabs
//! between and around the words, and at most one colon at the end. So
//! `## Absolute rules`, `##  absolute  RULES` and `## Absolute rules:` all
//! open a section; `### Absolute rules`, `## Absolute rules::` and a setext
//! heading do not. Headings in frontmatter and in fenced code are ignored.
//!
//! The section ends at the next ATX heading of level 1 or 2, at the next
//! setext heading (a paragraph underlined with `=` or `-`, both level 1 or
//! 2), or at the end of the file. A fence that is never closed hides every
//! heading after it, so the section then runs to the end of the file; the
//! cap still applies to it.
//!
//! No type here prints rule text in its `Debug` output.

use crate::caller::Caller;
use crate::markdown;
use crate::storage::{CommitId, NOT_A_FILE, Storage, StorageError};
use serde_json::{Value, json};
use std::fmt;

/// The organization's rule file. Absent for one person.
pub const ORG_RULES: &str = "rules/org.md";

/// The one fixed sentence at the head of every rules block.
pub const PRECEDENCE: &str =
    "Organization rules come first. A personal rule never overrides an organization rule.";

/// The usual heading of the section that holds a file's absolute rules.
/// Other spacing, any case and one trailing colon are accepted too.
pub const ABSOLUTE_HEADING: &str = "## Absolute rules";

/// The most bytes of absolute rules an error carries.
pub const MAX_ABSOLUTE_BYTES: usize = 1000;

/// The rule files for a caller, in the order they apply.
pub fn rule_files(caller: &Caller) -> Vec<String> {
    // An organization adds layers here later, widest first: the
    // organization, then a team, then the person.
    let mut files = vec![ORG_RULES.to_owned(), caller.preferences_path()];
    if cfg!(feature = "break_rules_order") {
        files.reverse();
    }
    files
}

/// One rule file, or one file's absolute rules. Its `Debug` output shows
/// the path and the length only.
#[derive(Clone, PartialEq, Eq)]
pub struct RuleText {
    /// The file.
    pub path: String,
    /// The whole file, or its absolute rules.
    pub text: String,
}

impl fmt::Debug for RuleText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("RuleText");
        d.field("path", &self.path).field("bytes", &self.text.len());
        if cfg!(feature = "break_debug_redaction") {
            d.field("text", &self.text);
        }
        d.finish()
    }
}

/// The standing rules read at one commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// The rule files that exist, in the order they apply.
    pub files: Vec<RuleText>,
    /// Rule files that exist but are a link or a submodule, so they are
    /// not read. Only the path and the fixed reason are kept.
    pub unreadable: Vec<UnreadableRule>,
}

/// A rule file that could not be read as a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadableRule {
    /// The file.
    pub path: String,
    /// The fixed reason, never the link target.
    pub reason: &'static str,
}

impl Rules {
    /// Reads every rule file of `caller` at commit `at`.
    pub async fn read<S: Storage>(
        store: &S,
        at: &CommitId,
        caller: &Caller,
    ) -> Result<Self, StorageError> {
        let mut files = Vec::new();
        let mut unreadable = Vec::new();
        for path in rule_files(caller) {
            match store.read(at, &path).await {
                Ok(Some(f)) => files.push(RuleText {
                    path,
                    text: f.content,
                }),
                Ok(None) => {}
                Err(StorageError::NotAFile) if !cfg!(feature = "break_rules_not_a_file") => {
                    unreadable.push(UnreadableRule {
                        path,
                        reason: NOT_A_FILE,
                    });
                }
                Err(_) if cfg!(feature = "break_rules_swallow") => {
                    unreadable.push(UnreadableRule {
                        path,
                        reason: NOT_A_FILE,
                    });
                }
                Err(e) => return Err(e),
            }
        }
        Ok(Self { files, unreadable })
    }

    /// The full block as JSON: the fixed sentence, then each file whole.
    pub fn to_json(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| json!({ "path": f.path, "content": f.text }))
            .collect();
        let mut v = json!({ "precedence": PRECEDENCE, "files": files });
        if !self.unreadable.is_empty() {
            v["unreadable"] = unreadable_json(&self.unreadable);
        }
        v
    }

    /// The short absolute rules of these files.
    pub fn absolute(&self) -> AbsoluteRules {
        let mut out = AbsoluteRules::default();
        if !cfg!(feature = "break_absolute_unreadable") {
            out.unreadable.clone_from(&self.unreadable);
        }
        let mut used = 0;
        for file in &self.files {
            if cfg!(feature = "break_error_short_rules") {
                out.files.push(file.clone());
                continue;
            }
            let mut kept: Vec<&str> = Vec::new();
            for line in absolute_lines(&file.text) {
                let cost = line.len() + 1;
                let sticky = out.left_out_lines > 0 && !cfg!(feature = "break_absolute_sticky");
                let over = used + cost > MAX_ABSOLUTE_BYTES || sticky;
                if over && !cfg!(feature = "break_absolute_cap") {
                    if !line.trim().is_empty() {
                        out.left_out_lines += 1;
                    }
                    continue;
                }
                used += cost;
                kept.push(line);
            }
            while kept.last().is_some_and(|l| l.trim().is_empty()) {
                kept.pop();
            }
            if !kept.is_empty() {
                out.files.push(RuleText {
                    path: file.path.clone(),
                    text: kept.join("\n") + "\n",
                });
            }
        }
        out
    }
}

/// The unreadable rule files as JSON: path, `missing` and the fixed
/// reason, never content.
fn unreadable_json(list: &[UnreadableRule]) -> Value {
    let missing: Vec<Value> = list
        .iter()
        .map(|u| {
            if cfg!(feature = "break_rules_reason") {
                json!({ "path": u.path, "missing": true })
            } else {
                json!({ "path": u.path, "missing": true, "reason": u.reason })
            }
        })
        .collect();
    Value::Array(missing)
}

/// True when an ATX heading line opens an absolute rules section. See the
/// module documentation for the accepted form.
fn is_absolute_heading(h: &markdown::Heading) -> bool {
    if h.level != 2 {
        return false;
    }
    if cfg!(feature = "break_absolute_heading_form") {
        return h.text.eq_ignore_ascii_case(ABSOLUTE_HEADING);
    }
    let words: Vec<&str> = h.text.trim_start_matches('#').split_whitespace().collect();
    let joined = words.join(" ");
    let name = joined.strip_suffix(':').unwrap_or(&joined).trim_end();
    name.eq_ignore_ascii_case("absolute rules")
}

/// The lines of every absolute rules section of one file, outer blank
/// lines removed, line ends trimmed. A file with no such section fails
/// closed to its first section instead; see [`first_section_lines`].
fn absolute_lines(content: &str) -> Vec<&str> {
    let out = section_lines(content, true);
    if !out.is_empty() || cfg!(feature = "break_short_rules_fallback") {
        return out;
    }
    first_section_lines(content)
}

/// The fallback of a rule file with no absolute rules section, so the
/// short block is never empty while the file has text: the first section
/// of level 2; without one, every line after the frontmatter and the first
/// heading.
fn first_section_lines(content: &str) -> Vec<&str> {
    let first = section_lines(content, false);
    if !first.is_empty() {
        return first;
    }
    let lines: Vec<&str> = content.split('\n').map(str::trim_end).collect();
    let mut start = 0;
    if lines.first() == Some(&"---")
        && let Some(end) = lines.iter().skip(1).position(|l| *l == "---")
    {
        start = end + 2;
    }
    if let Some(h) = markdown::headings(&lines).first() {
        start = start.max(h.line + 1);
    }
    let mut body: &[&str] = lines.get(start..).unwrap_or(&[]);
    while body.first().is_some_and(|l| l.trim().is_empty()) {
        body = &body[1..];
    }
    while body.last().is_some_and(|l| l.trim().is_empty()) {
        body = &body[..body.len() - 1];
    }
    body.to_vec()
}

/// The lines of the sections of one file: with `absolute`, every absolute
/// rules section; without, the first section of level 2 only.
fn section_lines(content: &str, absolute: bool) -> Vec<&str> {
    let lines: Vec<&str> = content.split('\n').map(str::trim_end).collect();
    let headings = markdown::headings(&lines);
    let setext = if cfg!(feature = "break_absolute_setext") {
        Vec::new()
    } else {
        markdown::setext_headings(&lines)
    };
    let mut out = Vec::new();
    for (i, h) in headings.iter().enumerate() {
        if absolute && !is_absolute_heading(h) {
            continue;
        }
        if !absolute && h.level != 2 {
            continue;
        }
        let atx_end = headings[i + 1..]
            .iter()
            .find(|n| n.level <= 2)
            .map_or(lines.len(), |n| n.line);
        let setext_end = setext
            .iter()
            .find(|n| n.line > h.line)
            .map_or(lines.len(), |n| n.line);
        let end = atx_end.min(setext_end);
        let mut section = &lines[h.line + 1..end];
        while section.first().is_some_and(|l| l.trim().is_empty()) {
            section = &section[1..];
        }
        while section.last().is_some_and(|l| l.trim().is_empty()) {
            section = &section[..section.len() - 1];
        }
        if !out.is_empty() && !section.is_empty() {
            out.push("");
        }
        out.extend_from_slice(section);
        if !absolute {
            break;
        }
    }
    out
}

/// The short absolute rules that ride on an error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AbsoluteRules {
    /// Each file's absolute rules, in the order the files apply. A file
    /// with none is not listed.
    pub files: Vec<RuleText>,
    /// Lines left out because the cap was reached.
    pub left_out_lines: usize,
    /// Rule files that exist but are a link or a submodule, as in
    /// [`Rules::unreadable`].
    pub unreadable: Vec<UnreadableRule>,
}

impl AbsoluteRules {
    /// As JSON.
    pub fn to_json(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| json!({ "path": f.path, "rules": f.text }))
            .collect();
        let mut v = json!({ "files": files, "left_out_lines": self.left_out_lines });
        if !self.unreadable.is_empty() {
            v["unreadable"] = unreadable_json(&self.unreadable);
        }
        v
    }
}
