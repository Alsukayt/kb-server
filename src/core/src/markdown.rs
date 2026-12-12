//! The little markdown the write guards need: ATX headings and sections.
//!
//! A heading is an ATX heading line: up to three spaces, one to six `#`, then
//! a space, a tab or the end of the line. Lines inside a fenced code block
//! (opened by three or more backticks or tildes) and inside a frontmatter
//! block at the top of the file (between two `---` lines) are not headings.
//! A section is a heading and every line after it up to the next heading of
//! the same or a higher level (fewer or equal `#`), or the end of the file.
//!
//! The write guards know ATX headings only. Setext headings (a paragraph
//! underlined with `=` or `-`) are found by [`setext_headings`] and used
//! only to end the absolute rules section.

/// A heading found in a file. Its `Debug` output shows the line and the
/// level, never the text.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Heading {
    /// Index of the line in the file, from 0.
    pub line: usize,
    /// Number of `#`, 1 to 6.
    pub level: usize,
    /// The line without surrounding whitespace, for example `## Decisions`.
    pub text: String,
}

impl std::fmt::Debug for Heading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("Heading");
        d.field("line", &self.line).field("level", &self.level);
        if cfg!(feature = "break_debug_redaction") {
            d.field("text", &self.text);
        }
        d.finish()
    }
}

/// The level of an ATX heading line, or `None` when it is not one.
pub(crate) fn heading_level(line: &str) -> Option<usize> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let hashes = rest.len() - rest.trim_start_matches('#').len();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    match rest[hashes..].chars().next() {
        None | Some(' ') | Some('\t') => Some(hashes),
        Some(_) => None,
    }
}

/// The fence a line opens or closes: its character and run length.
fn fence(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = t.len() - t.trim_start_matches(c).len();
    (n >= 3).then_some((c, n))
}

/// For each line, true when it is plain text: outside a frontmatter block
/// at the top and outside fenced code, and not a fence line itself.
fn plain_lines(lines: &[&str]) -> Vec<bool> {
    let mut plain = vec![true; lines.len()];
    let mut start = 0;
    if lines.first().map(|l| l.trim_end()) == Some("---")
        && let Some(end) = lines.iter().skip(1).position(|l| l.trim_end() == "---")
    {
        start = end + 2;
        plain[..start].fill(false);
    }
    let mut open: Option<(char, usize)> = None;
    for (i, line) in lines.iter().enumerate().skip(start) {
        if let Some((c, n)) = fence(line) {
            match open {
                None => open = Some((c, n)),
                Some((oc, on)) if oc == c && n >= on && line.trim().len() == n => open = None,
                Some(_) => {}
            }
            plain[i] = false;
            continue;
        }
        if open.is_some() {
            plain[i] = false;
        }
    }
    plain
}

/// Every heading of the file, in order. `lines` is the file split on `\n`.
pub(crate) fn headings(lines: &[&str]) -> Vec<Heading> {
    let plain = plain_lines(lines);
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !plain[i] {
            continue;
        }
        if let Some(level) = heading_level(line) {
            out.push(Heading {
                line: i,
                level,
                text: line.trim().to_owned(),
            });
        }
    }
    out
}

/// The lines of a file: split on `\n`, without the empty piece after a
/// final newline.
pub(crate) fn lines_of(content: &str) -> Vec<&str> {
    content
        .strip_suffix('\n')
        .unwrap_or(content)
        .split('\n')
        .collect()
}

/// The title of a heading line: the line without its `#` run, without a
/// closing run of `#` that follows a space, and without the spaces around
/// them. `## Now` and `## Now ##` give `Now`; `## C#` gives `C#`.
pub(crate) fn title(heading: &str) -> &str {
    let t = heading.trim().trim_start_matches('#').trim();
    let open = t.trim_end_matches('#');
    if open.len() < t.len() && (open.is_empty() || open.ends_with([' ', '\t'])) {
        open.trim_end()
    } else {
        t
    }
}

/// True when the lines leave a code fence open at their end, read on their
/// own from a state outside any fence.
pub(crate) fn leaves_fence_open(lines: &[&str]) -> bool {
    let mut open: Option<(char, usize)> = None;
    for line in lines {
        if let Some((c, n)) = fence(line) {
            match open {
                None => open = Some((c, n)),
                Some((oc, on)) if oc == c && n >= on && line.trim().len() == n => open = None,
                Some(_) => {}
            }
        }
    }
    open.is_some()
}

/// The line after the last line of the section that `h` opens: the next
/// heading of the same or a higher level, or the end of the file.
pub(crate) fn section_end(headings: &[Heading], h: &Heading, line_count: usize) -> usize {
    headings
        .iter()
        .find(|n| n.line > h.line && n.level <= h.level)
        .map_or(line_count, |n| n.line)
}

/// The byte offset where each line starts in `content`, plus one more entry
/// for the end of the content. `lines` comes from [`lines_of`].
pub(crate) fn line_starts(content: &str, lines: &[&str]) -> Vec<usize> {
    let mut out = Vec::with_capacity(lines.len() + 1);
    let mut at = 0;
    for l in lines {
        out.push(at);
        at += l.len() + 1;
    }
    out.push(at.min(content.len()));
    out
}

/// The result of looking for one heading line.
pub(crate) enum Found<'h> {
    /// No heading matches.
    Missing,
    /// Exactly one heading matches.
    One(&'h Heading),
    /// The heading appears this many times; the first is given.
    Repeated(usize, &'h Heading),
}

/// Looks for the heading whose whole line, trimmed, equals `wanted`
/// trimmed, as kb_append matches it.
pub(crate) fn find<'h>(headings: &'h [Heading], wanted: &str) -> Found<'h> {
    let wanted = wanted.trim();
    let all: Vec<&Heading> = headings.iter().filter(|h| h.text == wanted).collect();
    match all.as_slice() {
        [] => Found::Missing,
        [one] => Found::One(one),
        many => Found::Repeated(many.len(), many[0]),
    }
}

/// The level of a setext underline: 1 for a run of `=`, 2 for a run of `-`,
/// with up to three spaces before it and spaces after it.
fn underline_level(line: &str) -> Option<usize> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    let t = t.trim_end();
    if !t.is_empty() && t.chars().all(|c| c == '=') {
        Some(1)
    } else if !t.is_empty() && t.chars().all(|c| c == '-') {
        Some(2)
    } else {
        None
    }
}

/// True when a line starts a list item or a block quote.
fn starts_block(line: &str) -> bool {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return false;
    }
    if t.starts_with('>') {
        return true;
    }
    let marker_end = |rest: &str| rest.is_empty() || rest.starts_with([' ', '\t']);
    if let Some(rest) = t.strip_prefix(['-', '*', '+']) {
        return marker_end(rest);
    }
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if (1..=9).contains(&digits)
        && let Some(rest) = t[digits..].strip_prefix(['.', ')'])
    {
        return marker_end(rest);
    }
    false
}

/// Every setext heading of the file (a paragraph underlined with `=` or
/// `-`), in order. `line` is the first line of the paragraph, `text` its
/// lines joined by a space. A line of `-` under a list item or a quote is a
/// thematic break, not a heading. Lines in frontmatter and fenced code are
/// never part of one.
pub(crate) fn setext_headings(lines: &[&str]) -> Vec<Heading> {
    let plain = plain_lines(lines);
    let mut out = Vec::new();
    let mut used_as_underline = vec![false; lines.len()];
    for i in 1..lines.len() {
        if !plain[i] {
            continue;
        }
        let Some(level) = underline_level(lines[i]) else {
            continue;
        };
        let mut start = i;
        let mut lazy = false;
        while start > 0 {
            let prev = start - 1;
            let line = lines[prev];
            if !plain[prev]
                || line.trim().is_empty()
                || heading_level(line).is_some()
                || used_as_underline[prev]
            {
                break;
            }
            if starts_block(line) {
                lazy = true;
                break;
            }
            start = prev;
        }
        if start == i || lazy {
            continue;
        }
        used_as_underline[i] = true;
        let text: Vec<&str> = lines[start..i].iter().map(|l| l.trim()).collect();
        out.push(Heading {
            line: start,
            level,
            text: text.join(" "),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Heading, heading_level, headings, title};

    #[test]
    fn debug_of_heading_hides_text() {
        let h = Heading {
            line: 7,
            level: 2,
            text: "## distinctive note text 3a8f".to_owned(),
        };
        let d = format!("{h:?}");
        assert!(!d.contains("distinctive"), "{d}");
        assert!(d.contains('7') && d.contains('2'), "{d}");
    }

    #[test]
    fn heading_levels() {
        assert_eq!(heading_level("# A"), Some(1));
        assert_eq!(heading_level("###### A"), Some(6));
        assert_eq!(heading_level("   ## A"), Some(2));
        assert_eq!(heading_level("##"), Some(2));
        assert_eq!(heading_level("    ## A"), None);
        assert_eq!(heading_level("####### A"), None);
        assert_eq!(heading_level("#A"), None);
        assert_eq!(heading_level("text # A"), None);
    }

    #[test]
    fn headings_skip_fences_and_frontmatter() {
        let file = "---\ntitle: x\n# not a heading\n---\n# One\n```\n## Code\n```\n## Two\n~~~~\n## Code\n~~~\n## Still code\n~~~~\n";
        let lines: Vec<&str> = file.split('\n').collect();
        let found: Vec<String> = headings(&lines).into_iter().map(|h| h.text).collect();
        assert_eq!(found, vec!["# One", "## Two"]);
    }

    #[test]
    fn title_drops_a_closing_run_of_hashes() {
        assert_eq!(title("## Now"), "Now");
        assert_eq!(title("## Now ##"), "Now");
        assert_eq!(title("## Now #"), "Now");
        assert_eq!(title("  ### Now   ####  "), "Now");
        assert_eq!(title("## C#"), "C#");
        assert_eq!(title("## #"), "");
        assert_eq!(title("##"), "");
    }
}
