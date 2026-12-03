//! Standing rules: which files hold them, how they are put together, and the
//! short absolute rules that ride on errors.
//!
//! The rule files form a list, organization first: `rules/org.md`, then the
//! caller's `users/<folder>/preferences.md`. A file that does not exist is
//! skipped without a word. The full block names each file and keeps the
//! order, under one fixed sentence ([`PRECEDENCE`]) saying that a personal
//! rule never overrides an organization rule.
//!
//! The short absolute rules are the lines of every section headed
//! `## Absolute rules` (case of the words ignored, level 2 exactly) in the
//! same files, in the same order, at most [`MAX_ABSOLUTE_BYTES`] in all.
//! Whole lines are kept in order until the next line would pass the cap;
//! the lines left out are counted. Error responses carry only these, never
//! the full block: a long rules block on an error was once refused by the
//! model as untrusted text.
//!
//! No type here prints rule text in its `Debug` output.

use crate::caller::Caller;
use crate::markdown;
use crate::storage::{CommitId, Storage, StorageError};
use serde_json::{Value, json};
use std::fmt;

/// The organization's rule file. Absent for one person.
pub const ORG_RULES: &str = "rules/org.md";

/// The one fixed sentence at the head of every rules block.
pub const PRECEDENCE: &str =
    "Organization rules come first. A personal rule never overrides an organization rule.";

/// The heading of the section that holds a file's absolute rules.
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
}

impl Rules {
    /// Reads every rule file of `caller` at commit `at`.
    pub async fn read<S: Storage>(
        store: &S,
        at: &CommitId,
        caller: &Caller,
    ) -> Result<Self, StorageError> {
        let mut files = Vec::new();
        for path in rule_files(caller) {
            if let Some(f) = store.read(at, &path).await? {
                files.push(RuleText {
                    path,
                    text: f.content,
                });
            }
        }
        Ok(Self { files })
    }

    /// The full block as JSON: the fixed sentence, then each file whole.
    pub fn to_json(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| json!({ "path": f.path, "content": f.text }))
            .collect();
        json!({ "precedence": PRECEDENCE, "files": files })
    }

    /// The short absolute rules of these files.
    pub fn absolute(&self) -> AbsoluteRules {
        let mut out = AbsoluteRules::default();
        let mut used = 0;
        for file in &self.files {
            if cfg!(feature = "break_error_short_rules") {
                out.files.push(file.clone());
                continue;
            }
            let mut kept: Vec<&str> = Vec::new();
            for line in absolute_lines(&file.text) {
                let cost = line.len() + 1;
                let over = used + cost > MAX_ABSOLUTE_BYTES || out.left_out_lines > 0;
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

/// The lines of every absolute rules section of one file, outer blank
/// lines removed, line ends trimmed.
fn absolute_lines(content: &str) -> Vec<&str> {
    let lines: Vec<&str> = content.split('\n').map(str::trim_end).collect();
    let headings = markdown::headings(&lines);
    let mut out = Vec::new();
    for (i, h) in headings.iter().enumerate() {
        if h.level != 2 || !h.text.eq_ignore_ascii_case(ABSOLUTE_HEADING) {
            continue;
        }
        let end = headings[i + 1..]
            .iter()
            .find(|n| n.level <= 2)
            .map_or(lines.len(), |n| n.line);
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
}

impl AbsoluteRules {
    /// As JSON.
    pub fn to_json(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| json!({ "path": f.path, "rules": f.text }))
            .collect();
        json!({ "files": files, "left_out_lines": self.left_out_lines })
    }
}
