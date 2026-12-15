//! Finds every line that still names a path the first migration moves.
//!
//! It lists and never rewrites. Links, wikilinks, backticks and plain text
//! are read, in code blocks too, because a command names a path as well. A
//! path counts from the root of the notes, the way the tools read it, and a
//! path with `..` counts from the folder of the note. A path that is only a
//! part of a longer one, such as `users/<login>/stack.md`, is another path.
//! A path with a space in it is found in a link only, not in backticks or
//! plain text, because nothing there says where it ends.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::{Action, FLAT_FOLDER, OldPath};

/// A note larger than this is not searched. It is named as unread.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

macro_rules! re {
    ($p:expr) => {{
        static R: OnceLock<Regex> = OnceLock::new();
        R.get_or_init(|| Regex::new($p).expect("a fixed pattern compiles"))
    }};
}

/// Searches the base as it is before the move. Returns the places, and the
/// notes it could not search. Both are in path order.
pub(crate) fn find(root: &Path, actions: &[Action]) -> (Vec<OldPath>, Vec<String>) {
    let moves: Vec<(&str, &str)> = actions
        .iter()
        .filter_map(|a| match a {
            Action::Move { from, to } => Some((from.as_str(), to.as_str())),
            Action::Create { .. } => None,
        })
        .collect();
    let mut unread = Vec::new();
    if moves.is_empty() || cfg!(feature = "break_migrate_old_paths") {
        return (Vec::new(), unread);
    }
    let moved = Moved {
        inside: fs::read_dir(root.join(FLAT_FOLDER))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        moves,
    };
    let mut files = Vec::new();
    walk(root, "", &mut files, &mut unread);
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let Some(text) = read(&root.join(&file)) else {
            if file.ends_with(".md") {
                unread.push(file);
            }
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            for from in moved.named_in(line, &file) {
                let Some(to) = moved.new_path(&from) else {
                    continue;
                };
                out.push(OldPath {
                    file: file.clone(),
                    line: i + 1,
                    from,
                    to,
                });
            }
        }
    }
    unread.sort();
    if cfg!(feature = "break_migrate_unread") {
        unread.clear();
    }
    (out, unread)
}

/// Where `path` is after `actions`.
pub(crate) fn after(path: &str, actions: &[Action]) -> String {
    for a in actions {
        if let Action::Move { from, to } = a
            && let Some(rest) = path.strip_prefix(from.as_str())
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return format!("{to}{rest}");
        }
    }
    path.to_owned()
}

/// Every regular file but those in `.git`. Links are not followed.
fn walk(dir: &Path, rel: &str, out: &mut Vec<String>, unread: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        unread.push(format!("{rel}/"));
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let child = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&e.path(), &child, out, unread),
            Ok(t) if t.is_file() => out.push(child),
            _ => {}
        }
    }
}

/// The text of a file, or `None` when it is too large, cannot be read or is
/// not plain text. Bytes that are not UTF-8 are replaced and the rest read.
fn read(path: &Path) -> Option<String> {
    if fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    (!bytes.contains(&0)).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// How a path was written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// The whole target of a link, or a whole backticked span.
    Whole,
    /// A word in a sentence. `personal` alone is then an ordinary word, and
    /// `personal/x` is a path only when it names a note or something there.
    Word,
}

struct Moved<'a> {
    moves: Vec<(&'a str, &'a str)>,
    /// The names directly inside the private folder.
    inside: HashSet<String>,
}

impl Moved<'_> {
    fn new_path(&self, old: &str) -> Option<String> {
        self.moves.iter().find_map(|(from, to)| {
            let rest = old.strip_prefix(from)?;
            (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
        })
    }

    /// The moved paths one line of `file` names, each once, in order.
    fn named_in(&self, line: &str, file: &str) -> Vec<String> {
        let mut hits: Vec<(usize, String)> = Vec::new();
        // What was judged is blanked, so nothing is read twice.
        let mut rest = blank(line, re!(r#"[A-Za-z][A-Za-z0-9+.-]*://[^\s)>\]"'`|]*"#));
        let wiki = re!(r"\[\[([^\]|#]+)[^\]]*\]\]");
        for c in wiki.captures_iter(&rest) {
            // In a table the bar of an alias is written `\|`.
            let target = c[1].trim().trim_end_matches('\\');
            // Obsidian leaves out `.md`. A wikilink names a note, never a
            // folder.
            let named = match self.judge(target, file, Form::Whole) {
                Some(p) if p != FLAT_FOLDER => Some(p),
                _ => self.judge(&format!("{target}.md"), file, Form::Word),
            };
            hits.extend(named.map(|p| (c.get(0).map_or(0, |m| m.start()), p)));
        }
        rest = blank(&rest, wiki);
        let link = re!(r"\]\(\s*(?:<([^>]*)>|([^)\s]+))");
        for c in link.captures_iter(&rest) {
            if let Some(t) = c.get(1).or_else(|| c.get(2))
                && let Some(p) = self.judge(t.as_str(), file, Form::Whole)
            {
                hits.push((t.start(), p));
            }
        }
        rest = blank(&rest, link);
        for c in re!(r"`([^`\s]+)`").captures_iter(&rest) {
            if let Some(p) = self.judge(&c[1], file, Form::Whole) {
                hits.push((c.get(0).map_or(0, |m| m.start()), p));
            }
        }
        for (at, word) in path_words(&rest) {
            hits.extend(self.judge(word, file, Form::Word).map(|p| (at, p)));
        }
        hits.sort();
        let mut seen = HashSet::new();
        hits.into_iter()
            .map(|(_, p)| p)
            .filter(|p| seen.insert(p.clone()))
            .collect()
    }

    /// The moved path that `target` names, from the root of the notes.
    fn judge(&self, target: &str, file: &str, form: Form) -> Option<String> {
        let target = target.split(['#', '?']).next()?.replace('\\', "/");
        let folder = target.ends_with('/');
        let mut segs: Vec<&str> = Vec::new();
        if target.split('/').any(|s| s == "..") {
            // Between two notes that move together the relative path holds.
            if self.new_path(file).is_some() {
                return None;
            }
            segs.extend(file.split('/'));
            segs.pop();
        }
        for s in target.split('/') {
            match s {
                "" | "." => {}
                ".." => {
                    segs.pop()?;
                }
                s => segs.push(s),
            }
        }
        if cfg!(feature = "break_migrate_longer_path") {
            segs = segs.split_off(segs.len().saturating_sub(1));
        }
        let path = segs.join("/");
        self.new_path(&path)?;
        let is_path = match path.strip_prefix(FLAT_FOLDER) {
            Some("") => folder || form == Form::Whole,
            Some(inner) if form == Form::Word => {
                let first = segs.get(1).copied().unwrap_or("");
                inner.ends_with(".md")
                    || self.inside.contains(first)
                    || self.inside.contains(&format!("{first}.md"))
            }
            _ => true,
        };
        is_path.then_some(path)
    }
}

/// `line` with every match replaced by as many spaces.
fn blank(line: &str, re: &Regex) -> String {
    re.replace_all(line, |c: &regex::Captures<'_>| " ".repeat(c[0].len()))
        .into_owned()
}

/// The runs of characters a path can hold, with their positions. A run that
/// follows a placeholder, as in `<login>/stack.md`, is the end of a longer
/// path and is left out.
fn path_words(line: &str) -> Vec<(usize, &str)> {
    let arabic = |c: char| ('\u{600}'..='\u{6ff}').contains(&c);
    let mut out = Vec::new();
    for m in re!(r"[\p{Alphabetic}\p{N}_\-./\\~%]+").find_iter(line) {
        let before = line[..m.start()].chars().next_back();
        if m.as_str().starts_with(['/', '\\'])
            && before.is_some_and(|c| !c.is_whitespace() && !"\"'(`[|=,".contains(c))
        {
            continue;
        }
        let mut word = m.as_str().trim_end_matches('.');
        // An Arabic prefix is written onto the word: the path starts after.
        let bare = word.trim_start_matches(arabic);
        if bare.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            word = bare;
        }
        // Emphasis on both sides: `_a.md_`, `__a.md__`, `~~a.md~~`.
        for mark in ['_', '~'] {
            while let Some(w) = word.strip_prefix(mark).and_then(|w| w.strip_suffix(mark)) {
                word = w;
            }
        }
        out.push((m.start(), word));
    }
    out
}
