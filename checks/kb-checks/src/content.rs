//! Checks 6, 7 and 8: what the text of a note holds.
//!
//! A finding names the kind and the position. It never quotes the match.

use std::borrow::Cow;
use std::io;
use std::ops::Range;
use std::path::Path;

use crate::notes::{Notes, Scanned, is_archive, is_router, re, scan, skipped_as_archive, user_of};
use crate::report::{Level, Report};

// ---------------------------------------------------------------- check 6

/// Words that mark a placeholder. A value is a placeholder when it is one
/// of these words, or when it is short and one of its words is one of
/// these. A word is a run of letters and digits, so a real value that
/// holds one of these inside a longer word is not a placeholder.
const PLACEHOLDER_WORDS: &[&str] = &[
    "example",
    "changeme",
    "placeholder",
    "your",
    "dummy",
    "sample",
    "redacted",
    "todo",
    "password",
    "passwd",
    "pass",
    "secret",
    "here",
    "fake",
    "none",
    "null",
    "hidden",
    "masked",
];

/// A value up to this many characters is short: one placeholder word in
/// it is enough to make it a placeholder.
const SHORT_VALUE: usize = 40;

/// Characters that mask a value when four of the same stand in a row. Dots
/// are not among them: they cut a value short, see [`is_cut_short`].
const MASK_RUN: &[char] = &['*', '\u{2022}', '#'];

/// The fewest characters a token or an assigned value needs to be reported.
const MIN_SECRET: usize = 12;

/// The fewest characters a password in an address needs to be reported.
const MIN_URL_PASSWORD: usize = 3;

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

/// The words of a value: runs of letters and digits, lower case.
fn words(v: &str) -> Vec<String> {
    v.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// A template or a reference to a value kept elsewhere: `<name>`,
/// `${NAME}`, `$NAME`, `{{ name }}`, `%NAME%`.
fn is_template(v: &str) -> bool {
    (v.starts_with('<') && v.ends_with('>'))
        || v.starts_with('$')
        || (v.starts_with("{{") && v.ends_with("}}"))
        || (v.len() > 2 && v.starts_with('%') && v.ends_with('%'))
}

/// A value cut short with three or more dots or an ellipsis character, of
/// which fewer than `usable` characters are left. Every character that is not
/// part of a cut counts, on both sides of it. So a whole token with dots
/// after it, before it or inside it is not cut short: what is left would be
/// reported without the dots too.
fn is_cut_short(v: &str, usable: usize) -> bool {
    let left = without_cuts(v);
    left.len() < v.len() && (cfg!(feature = "break_cut_length") || left.chars().count() < usable)
}

/// The value without its runs of three or more dots and its ellipses. Many
/// dots after a token would otherwise make it look less random.
fn without_cuts(v: &str) -> Cow<'_, str> {
    re!(r"\.{3,}|\u{2026}").replace_all(v, "")
}

/// The line without the bracketed notes that follow a cut at once, as in
/// `Ab1C...[truncated token]`, so that a value ends at its dots. Brackets
/// stay when they could hold or hide more of the value, see [`is_note`] and
/// [`ends_value`].
fn without_cut_notes(line: &str) -> String {
    let note = re!(r"(\.{3,}|\x{2026})(?:\[([^\[\]]*)\]|\(([^()]*)\))");
    note.replace_all(line, |c: &regex::Captures<'_>| {
        let inner = c.get(2).or_else(|| c.get(3)).map_or("", |m| m.as_str());
        let after = &line[c.get(0).map_or(line.len(), |m| m.end())..];
        let plain = is_note(inner) && ends_value(after);
        if plain || cfg!(feature = "break_cut_note") {
            // As many bytes as before, so positions stay the same.
            format!("{}{}", &c[1], " ".repeat(c[0].len() - c[1].len()))
        } else {
            c[0].to_string()
        }
    })
    .into_owned()
}

/// True for ordinary words: letters only, shorter than a secret, with no
/// capital after the first letter. A number of up to three digits may stand
/// among them (`40 chars`).
fn is_note(inner: &str) -> bool {
    let word = |w: &str| {
        w.chars().count() < MIN_SECRET
            && w.chars().all(char::is_alphabetic)
            && !w.chars().skip(1).any(char::is_uppercase)
    };
    let number = |w: &str| w.len() <= 3 && w.bytes().all(|b| b.is_ascii_digit());
    let mut words = inner
        .split([' ', ',', '\u{60c}'])
        .filter(|w| !w.is_empty())
        .peekable();
    let mut any = false;
    words.peek().is_some()
        && words.all(|w| {
            any |= word(w);
            word(w) || number(w)
        })
        && any
}

/// True when the value does not go on after the note: a space or the end of
/// the line follows, after closing punctuation at most.
fn ends_value(after: &str) -> bool {
    let closing = |c: char| "\"'`*_,;:.)]|".contains(c);
    let rest = after.trim_start_matches(closing);
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

/// A masked value: four of the same mask character in a row (`****`), or
/// words made only of x (`xxxx-xxxx`).
fn is_masked(v: &str) -> bool {
    let chars: Vec<char> = v.chars().collect();
    let run = chars
        .windows(4)
        .any(|w| MASK_RUN.contains(&w[0]) && w.iter().all(|c| *c == w[0]));
    let ws = words(v);
    run || (!ws.is_empty()
        && ws
            .iter()
            .all(|w| w.len() >= 4 && w.chars().all(|c| c == 'x')))
}

/// True when the value is a placeholder: a template, a mask, a placeholder
/// word as the whole value, or a short value with a placeholder word in it.
fn is_placeholder(v: &str) -> bool {
    if cfg!(feature = "break_placeholder_whole") {
        let l = v.to_lowercase();
        return v.starts_with('$') || PLACEHOLDER_WORDS.iter().any(|p| l.contains(p));
    }
    if is_template(v) || is_masked(v) {
        return true;
    }
    let ws = words(v);
    if v.chars().count() <= SHORT_VALUE {
        ws.iter().any(|w| PLACEHOLDER_WORDS.contains(&w.as_str()))
    } else {
        ws.len() == 1 && PLACEHOLDER_WORDS.contains(&ws[0].as_str())
    }
}

/// A value that looks random: long enough, letters and digits, and enough
/// variety between characters.
fn looks_random(v: &str) -> bool {
    v.len() >= MIN_SECRET
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars().any(|c| c.is_alphabetic())
        && entropy(v) >= 3.0
}

/// [`looks_random`] with the dots of a cut or without them. Dots can make a
/// value look more random and less random, and neither may hide it.
fn looks_random_cut(v: &str) -> bool {
    (looks_random(v) && !cfg!(feature = "break_cut_entropy")) || looks_random(&without_cuts(v))
}

/// A value found on a line, and the place of the whole match it came from.
struct Found {
    value: String,
    start: usize,
    span: Range<usize>,
}

fn found(re: &regex::Regex, line: &str) -> Vec<Found> {
    re.captures_iter(line)
        .filter_map(|c| {
            let (all, v) = (c.get(0)?, c.get(1)?);
            Some(Found {
                value: v.as_str().to_string(),
                start: v.start(),
                span: all.range(),
            })
        })
        .collect()
}

/// True when a value is cut short and nothing else on the line could be the
/// rest of it. A whole secret may stand beside its own short form.
fn is_excused(line: &str, f: &Found, usable: usize) -> bool {
    if !is_cut_short(&f.value, usable) {
        return false;
    }
    let rest = format!("{} {}", &line[..f.span.start], &line[f.span.end..]);
    cfg!(feature = "break_cut_rest_of_line") || !holds_secret_word(&rest)
}

/// True when a word of the text could be a secret. A word is judged whole
/// and in its parts, so that `(example:Zq8w...)` does not hide one. A part
/// of letters and digits that is long enough counts however few different
/// characters it has.
fn holds_secret_word(text: &str) -> bool {
    let judged =
        |w: &str| looks_random_cut(w) && !is_placeholder(w) && !is_cut_short(w, MIN_SECRET);
    let long = |p: &str| {
        p.len() >= MIN_SECRET
            && p.bytes().any(|b| b.is_ascii_digit())
            && p.bytes().any(|b| b.is_ascii_alphabetic())
    };
    text.split_whitespace().any(|w| {
        judged(w)
            || w.split(|c: char| !(c.is_alphanumeric() || "_-+/.~\u{2026}".contains(c)))
                .any(judged)
            || w.split(|c: char| !c.is_ascii_alphanumeric()).any(long)
    })
}

/// True when one of the values found on the line is a secret. A bracketed
/// note after a cut counts where the value is asked to look random, as it
/// did before notes were read. It is not part of the value otherwise.
fn holds_value(line: &str, values: Vec<Found>) -> bool {
    let unnoted = without_cut_notes(line);
    values.into_iter().any(|mut f| {
        let random = looks_random_cut(&f.value);
        // The note is blank in `unnoted`, so the value ends where it began.
        let end = f.start + f.value.len();
        f.value = unnoted[f.start..end]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        (random || looks_random_cut(&f.value))
            && !f.value.contains("://")
            && !is_placeholder(&f.value)
            && !is_excused(&unnoted, &f, MIN_SECRET)
    })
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
    let bearer = re!(r"(?i)\bbearer\s+([A-Za-z0-9._~+/-]{24,})");
    if holds_value(line, found(bearer, line)) {
        kinds.push("bearer-token");
    }
    if url_passwords(line).iter().any(|f| {
        !is_port(&f.value) && !is_placeholder(&f.value) && !is_excused(line, f, MIN_URL_PASSWORD)
    }) {
        kinds.push("url-with-password");
    }
    if holds_value(line, credential_values(line)) {
        kinds.push("credential-assignment");
    }
    kinds
}

/// The passwords of `scheme://user:password@host` forms on one line. The
/// password runs to the last `@` before the host, so a password that holds
/// `@` or `/` is found whole. The user may be empty.
fn url_passwords(line: &str) -> Vec<Found> {
    let re = if cfg!(feature = "break_url_password_span") {
        re!(r"[A-Za-z][A-Za-z0-9+.-]*://[^\s:/@]+:([^\s/@]{3,})@")
    } else {
        re!(r"[A-Za-z][A-Za-z0-9+.-]*://[^\s:/@]*:(\S{3,})@[^\s@/?#]+")
    };
    found(re, line)
}

/// `host:8443/path@x` is a port and a path, not a password.
fn is_port(p: &str) -> bool {
    re!(r"^\d{1,5}(?:[/?#]|$)").is_match(p)
}

/// The values assigned to a credential name on one line. The name may sit
/// inside a longer name joined by `_` or `-` (`GITHUB_TOKEN`,
/// `DB_PASSWORD`), in quotes, or in markdown emphasis (`**token**:`).
fn credential_values(line: &str) -> Vec<Found> {
    let re = if cfg!(feature = "break_credential_names") {
        re!(
            r#"(?i)\b(?:password|passwd|pwd|secret|api[_-]?key|apikey|access[_-]?token|auth[_-]?token|token|client[_-]?secret)\b["']?\s*[:=]\s*["']?([^\s"'`,;]{12,})"#
        )
    } else {
        re!(
            r#"(?i)(?:^|[^A-Za-z0-9])(?:(?:aws[_ -]?)?secret[_ -]?access[_ -]?key|secret[_ -]?key|private[_ -]?key|password|passwd|pwd|secret|api[_-]?key|apikey|access[_-]?token|auth[_-]?token|token|client[_-]?secret)["'*_`]*\s*[:=]\s*["'*_`]*([^\s"'`,;*]{12,})"#
        )
    };
    found(re, line)
}

/// Check 6. Fails the push. It has its own walk over every file but
/// `.git`, archive/ included, and warns for each file it could not scan or
/// had to decode, so nothing is skipped in silence.
pub fn check_secrets(root: &Path, report: &mut Report) -> io::Result<()> {
    if cfg!(feature = "break_check_secrets") {
        return Ok(());
    }
    let warn = !cfg!(feature = "break_secret_skip_warn");
    for item in scan(root)? {
        let (path, text) = match item {
            Scanned::Skipped { path, reason } => {
                if warn {
                    report.push(6, Level::Warn, &path, 0, reason);
                }
                continue;
            }
            Scanned::Text {
                path,
                text,
                warning,
            } => {
                if let Some(w) = warning {
                    if cfg!(feature = "break_secret_decoding") {
                        continue;
                    }
                    if warn {
                        report.push(6, Level::Warn, &path, 0, w);
                    }
                }
                (path, text)
            }
        };
        if cfg!(feature = "break_secrets_archive") && is_archive(&path) {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            for kind in secret_kinds(line) {
                report.push(
                    6,
                    Level::Fail,
                    &path,
                    i + 1,
                    &format!("possible secret, kind {kind}"),
                );
            }
        }
    }
    Ok(())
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

/// An encrypted file under no folder whose marker holds a key.
pub const W_SEALED_NO_KEY: &str = "encrypted file with no folder key on its path";
/// A readable note under a folder whose marker holds a key.
pub const W_PLAIN_IN_ENCRYPTED: &str = "plain note in an encrypted folder";
/// A file named like the marker that is not the marker.
pub const W_MARKER_NAME: &str =
    "file named like the .sensitive marker but not exactly .sensitive, it marks nothing";

/// Check 7, the markers of encrypted folders (review of slice 8). Warns
/// for an encrypted file whose path has no marker with a key (it was moved,
/// or its marker was deleted or emptied), for a plain note in a folder
/// whose marker holds a key (written before the folder was encrypted, or
/// by hand), and for a file named like the marker that marks nothing.
pub fn check_encrypted_folders(notes: &Notes, report: &mut Report) {
    for n in &notes.notes {
        if skipped_as_archive(&n.path) {
            continue;
        }
        let keyed = notes.in_keyed_folder(&n.path);
        if n.encrypted && !keyed && !cfg!(feature = "break_check_sealed_without_key") {
            report.push(7, Level::Warn, &n.path, 0, W_SEALED_NO_KEY);
        }
        if !n.encrypted
            && n.text.is_some()
            && keyed
            && !cfg!(feature = "break_check_plain_in_encrypted")
        {
            report.push(7, Level::Warn, &n.path, 0, W_PLAIN_IN_ENCRYPTED);
        }
    }
    if !cfg!(feature = "break_check_marker_name") {
        for p in &notes.misnamed_markers {
            report.push(7, Level::Warn, p, 0, W_MARKER_NAME);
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
