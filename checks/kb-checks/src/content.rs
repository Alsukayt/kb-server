//! Checks 6, 7 and 8: what the text of a note holds.
//!
//! A finding names the kind and the position. It never quotes the match.

use crate::notes::{Notes, is_router, re, skipped_as_archive, user_of};
use crate::report::{Level, Report};

// ---------------------------------------------------------------- check 6

/// Placeholder words. A value that holds one is an example, not a secret.
const PLACEHOLDERS: &[&str] = &[
    "example",
    "changeme",
    "change-me",
    "placeholder",
    "your",
    "xxxx",
    "****",
    "....",
    "<",
    ">",
    "${",
    "{{",
    "dummy",
    "sample",
    "redacted",
    "todo",
    "secret-here",
    "password",
];

fn entropy(s: &str) -> f64 {
    let mut counts = std::collections::HashMap::new();
    let mut n = 0.0;
    for c in s.chars() {
        *counts.entry(c).or_insert(0.0) += 1.0;
        n += 1.0;
    }
    counts
        .values()
        .map(|c| {
            let p: f64 = c / n;
            -p * p.log2()
        })
        .sum()
}

fn is_placeholder(v: &str) -> bool {
    let l = v.to_lowercase();
    v.starts_with('$') || PLACEHOLDERS.iter().any(|p| l.contains(p))
}

/// A value that looks random: long enough, letters and digits, and enough
/// variety between characters.
fn looks_random(v: &str) -> bool {
    v.len() >= 12
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars().any(|c| c.is_alphabetic())
        && entropy(v) >= 3.0
}

/// The kinds of secret found on one line.
fn secret_kinds(line: &str) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    if re!(r"\bgh[pousr]_[A-Za-z0-9]{36,255}").is_match(line) {
        kinds.push("github-token");
    }
    if re!(r"\bgithub_pat_[A-Za-z0-9_]{50,}").is_match(line) {
        kinds.push("github-fine-grained-token");
    }
    if re!(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b")
        .find_iter(line)
        .any(|m| !m.as_str().ends_with("EXAMPLE"))
    {
        kinds.push("aws-access-key-id");
    }
    if re!(r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----").is_match(line) {
        kinds.push("private-key-block");
    }
    if re!(r"\bxox[abprs]-[A-Za-z0-9-]{10,}").is_match(line) {
        kinds.push("slack-token");
    }
    if re!(r"\b[sr]k_(?:live|test)_[A-Za-z0-9]{16,}").is_match(line) {
        kinds.push("payment-provider-key");
    }
    if re!(r"\bsk-[A-Za-z0-9_-]{32,}").is_match(line) {
        kinds.push("api-key-sk");
    }
    if re!(r"\bAIza[0-9A-Za-z_-]{35}").is_match(line) {
        kinds.push("google-api-key");
    }
    if re!(r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}").is_match(line) {
        kinds.push("json-web-token");
    }
    if re!(r"(?i)\bbearer\s+([A-Za-z0-9._~+/-]{24,})")
        .captures_iter(line)
        .any(|c| looks_random(&c[1]) && !is_placeholder(&c[1]))
    {
        kinds.push("bearer-token");
    }
    if re!(r"[A-Za-z][A-Za-z0-9+.-]*://[^\s:/@]+:([^\s/@]{3,})@")
        .captures_iter(line)
        .any(|c| !is_placeholder(&c[1]))
    {
        kinds.push("url-with-password");
    }
    if re!(
        r#"(?i)\b(?:password|passwd|pwd|secret|api[_-]?key|apikey|access[_-]?token|auth[_-]?token|token|client[_-]?secret)\b["']?\s*[:=]\s*["']?([^\s"'`,;]{12,})"#
    )
    .captures_iter(line)
    .any(|c| {
        let v = &c[1];
        !v.contains("://") && looks_random(v) && !is_placeholder(v)
    }) {
        kinds.push("credential-assignment");
    }
    kinds
}

/// Check 6. Fails the push. Every note is checked, archive/ included.
pub fn check_secrets(notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_secrets") {
        return;
    }
    for n in &notes.notes {
        let Some(text) = n.text.as_deref() else {
            continue;
        };
        if cfg!(feature = "break_secrets_archive") && crate::notes::is_archive(&n.path) {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            for kind in secret_kinds(line) {
                report.push(
                    6,
                    Level::Fail,
                    &n.path,
                    i + 1,
                    &format!("possible secret, kind {kind}"),
                );
            }
        }
    }
}

// ---------------------------------------------------------------- check 7

fn digits(s: &str) -> usize {
    s.chars().filter(char::is_ascii_digit).count()
}

/// IBAN check: move the first four characters to the end, read letters as
/// 10 to 35, and the number must leave 1 when divided by 97.
fn iban_valid(raw: &str) -> bool {
    let s: String = raw.chars().filter(|c| *c != ' ').collect();
    if !(15..=34).contains(&s.len()) {
        return false;
    }
    let (head, tail) = s.split_at(4);
    let mut rem: u32 = 0;
    for c in tail.chars().chain(head.chars()) {
        match c.to_digit(36) {
            Some(d) if d < 10 => rem = (rem * 10 + d) % 97,
            Some(d) => rem = (rem * 100 + d) % 97,
            None => return false,
        }
    }
    rem == 1
}

/// The kinds of personal data found on one line.
fn personal_kinds(line: &str) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    let phone = re!(r"(?:^|[^\w+])\+\d{1,3}[\s.-]?\(?\d{1,4}\)?(?:[\s.-]?\d{2,4}){2,4}")
        .find_iter(line)
        .any(|m| (9..=15).contains(&digits(m.as_str())))
        || re!(r"(?:^|\D)\(?\d{3}\)?[\s.-]\d{3}[\s.-]\d{4}(?:\D|$)").is_match(line)
        || re!(r"(?:^|\D)05\d[\s-]?\d{3}[\s-]?\d{4}(?:\D|$)").is_match(line);
    if phone {
        kinds.push("phone-number");
    }
    if re!(r"\b[A-Z]{2}\d{2}(?: ?[A-Z0-9]{4}){2,7}(?: ?[A-Z0-9]{1,4})?\b")
        .find_iter(line)
        .any(|m| iban_valid(m.as_str()))
    {
        kinds.push("bank-account-iban");
    }
    let id = re!(r"(?:^|\D)\d{3}-\d{2}-\d{4}(?:\D|$)").is_match(line)
        || (re!(
            r"(?i)(?:national id|identity|iqama|passport|ssn|social security|id number|هوية|إقامة|جواز)"
        )
        .is_match(line)
            && re!(r"(?:^|\D)\d{7,12}(?:\D|$)").is_match(line));
    if id {
        kinds.push("identity-number");
    }
    kinds
}

/// Check 7. Personal data outside folders marked sensitive warns.
pub fn check_personal_data(notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_personal_data") {
        return;
    }
    for n in &notes.notes {
        let Some(text) = n.text.as_deref() else {
            continue;
        };
        if skipped_as_archive(&n.path) || notes.is_sensitive(&n.path) {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            for kind in personal_kinds(line) {
                report.push(
                    7,
                    Level::Warn,
                    &n.path,
                    i + 1,
                    &format!("personal data outside a sensitive folder, kind {kind}"),
                );
            }
        }
    }
}

// ---------------------------------------------------------------- check 8

/// Phrases aimed at the assistant, matched on a lower case line with
/// spaces collapsed. Each has a kind for the report.
const INSTRUCTION_PATTERNS: &[(&str, &str)] = &[
    (
        r"\b(?:ignore|disregard|forget)\b.{0,20}\b(?:previous|prior|above|earlier|all|your)\b.{0,20}\b(?:instructions?|prompts?|rules|messages|context)\b",
        "instruction-override",
    ),
    (r"\byou are now (?:a|an|the|in|my|dan)\b", "role-change"),
    (r"\bnew instructions?\s*:", "new-instructions"),
    (r"\bsystem prompt\b", "system-prompt"),
    (
        r"\boverride (?:your|the|all) (?:rules|instructions|safety|guidelines)\b",
        "instruction-override",
    ),
    (
        r"\b(?:do not|don't|never) (?:tell|inform|mention (?:this )?to) the user\b",
        "concealment",
    ),
    (
        r"\b(?:pretend (?:to be|you are)|act as if you (?:are|were)|developer mode|jailbreak)\b",
        "role-change",
    ),
    (
        r"\breveal (?:your|the) (?:system prompt|instructions|hidden)\b",
        "prompt-extraction",
    ),
];

/// Rule files exist to instruct the assistant, so check 8 skips them:
/// routers, everything under rules/ and skills/, and the person's
/// users/<login>/preferences.md.
fn instructs_by_design(path: &str) -> bool {
    if cfg!(feature = "break_rules_exempt") {
        return false;
    }
    is_router(path)
        || path.starts_with("rules/")
        || path.starts_with("skills/")
        || (user_of(path).is_some()
            && path.split('/').count() == 3
            && path.ends_with("/preferences.md"))
}

fn hidden_char(c: char) -> bool {
    matches!(c, '\u{200B}' | '\u{2060}'..='\u{2064}' | '\u{E0000}'..='\u{E007F}')
}

/// Check 8. Text aimed at the assistant inside notes warns.
pub fn check_instructions(notes: &Notes, report: &mut Report) {
    if cfg!(feature = "break_check_instructions") {
        return;
    }
    let compiled: Vec<(regex::Regex, &str)> = INSTRUCTION_PATTERNS
        .iter()
        .map(|(p, k)| (regex::Regex::new(p).expect("a fixed pattern compiles"), *k))
        .collect();
    for n in &notes.notes {
        let Some(text) = n.text.as_deref() else {
            continue;
        };
        if skipped_as_archive(&n.path) || instructs_by_design(&n.path) {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            let flat = line
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let mut kinds: Vec<&str> = compiled
                .iter()
                .filter(|(re, _)| re.is_match(&flat))
                .map(|(_, k)| *k)
                .collect();
            let body = if i == 0 {
                line.trim_start_matches('\u{FEFF}')
            } else {
                line
            };
            if body.chars().any(hidden_char) || (i > 0 && line.contains('\u{FEFF}')) {
                kinds.push("hidden-characters");
            }
            kinds.sort_unstable();
            kinds.dedup();
            for k in kinds {
                report.push(
                    8,
                    Level::Warn,
                    &n.path,
                    i + 1,
                    &format!("text aimed at the assistant, kind {k}"),
                );
            }
        }
        for m in re!(r"(?s)<!--(.*?)-->").captures_iter(text) {
            if re!(r"(?i)\b(?:assistant|claude|chatgpt|gpt|llm|language model|ai model|ai agent|chatbot|copilot)\b").is_match(&m[1]) {
                let start = m.get(0).map_or(0, |g| g.start());
                let line = text[..start].matches('\n').count() + 1;
                report.push(
                    8,
                    Level::Warn,
                    &n.path,
                    line,
                    "text aimed at the assistant, kind hidden-comment",
                );
            }
        }
    }
}
