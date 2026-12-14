//! Check 11, people and organisations (version 0.3). Every finding warns.
//!
//! An entity file is `people/<slug>.md` or `orgs/<slug>.md`, directly in the
//! folder, not `README.md`. It holds a Now section and one line of aliases,
//! `Aliases: a, b, c`, with other spellings in Arabic and English.
//!
//! - Two entity files that share an alias warn, once on each file, at its
//!   aliases line. Aliases are compared without case and with runs of
//!   spaces made one space.
//! - A path named in a router under people/ or orgs/ that has no file warns.
//!   Check 1 already judges the path itself; this names the entity rule.
//!
//! archive/ is skipped. The folders are optional.

use crate::links::router_named_paths;
use crate::notes::{Notes, prose_lines, skipped_as_archive};
use crate::report::{Level, Report};
use std::collections::BTreeMap;

/// True when `path` is `people/<slug>.md` or `orgs/<slug>.md`.
pub fn is_entity(path: &str) -> bool {
    let Some((dir, name)) = path.split_once('/') else {
        return false;
    };
    if !matches!(dir, "people" | "orgs") || !name.ends_with(".md") {
        return false;
    }
    if cfg!(feature = "break_entity_layout") {
        return true;
    }
    !name.contains('/') && name != "README.md"
}

/// The aliases line and its aliases, normalised, or `None` when the file
/// has no aliases line.
fn aliases(text: &str) -> Option<(usize, Vec<String>)> {
    for (line, l) in prose_lines(text) {
        let t = l.trim();
        let Some((key, rest)) = t.split_once(':') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("aliases") {
            continue;
        }
        let list = rest
            .split([',', '،'])
            .map(normalise)
            .filter(|a| !a.is_empty())
            .collect();
        return Some((line, list));
    }
    None
}

fn normalise(alias: &str) -> String {
    if cfg!(feature = "break_entity_alias_normalise") {
        return alias.to_string();
    }
    alias
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Check 11.
pub fn check_entities(notes: &Notes, report: &mut Report) {
    // alias -> (path, line) of every entity file that holds it.
    let mut by_alias: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for n in &notes.notes {
        if skipped_as_archive(&n.path) || !is_entity(&n.path) {
            continue;
        }
        let Some((line, list)) = n.text.as_deref().and_then(aliases) else {
            continue;
        };
        for a in list {
            let holders = by_alias.entry(a).or_default();
            if !holders.iter().any(|(p, _)| *p == n.path) {
                holders.push((n.path.clone(), line));
            }
        }
    }
    // (path, line, other path), each pair reported once.
    let mut shared: BTreeMap<(String, usize, String), ()> = BTreeMap::new();
    if !cfg!(feature = "break_check_entity_alias") {
        for holders in by_alias.values() {
            for (p, line) in holders {
                for (other, _) in holders {
                    if other != p {
                        shared.insert((p.clone(), *line, other.clone()), ());
                    }
                }
            }
        }
    }
    for (p, line, other) in shared.keys() {
        report.push(11, Level::Warn, p, *line, &format!("alias shared with {other}"));
    }
    if cfg!(feature = "break_check_entity_missing") {
        return;
    }
    for (router, line, path) in router_named_paths(notes) {
        let under = path.starts_with("people/") || path.starts_with("orgs/");
        if under && !notes.has(&path) {
            report.push(11, Level::Warn, &router, line, "entity named in the router has no file");
        }
    }
}
