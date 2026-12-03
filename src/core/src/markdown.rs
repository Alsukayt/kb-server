//! The little markdown the write guards need: ATX headings and sections.
//!
//! A heading is an ATX heading line: up to three spaces, one to six `#`, then
//! a space, a tab or the end of the line. Lines inside a fenced code block
//! (opened by three or more backticks or tildes) and inside a frontmatter
//! block at the top of the file (between two `---` lines) are not headings.
//! A section is a heading and every line after it up to the next heading of
//! the same or a higher level (fewer or equal `#`), or the end of the file.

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

/// Every heading of the file, in order. `lines` is the file split on `\n`.
pub(crate) fn headings(lines: &[&str]) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut start = 0;
    if lines.first().map(|l| l.trim_end()) == Some("---")
        && let Some(end) = lines.iter().skip(1).position(|l| l.trim_end() == "---")
    {
        start = end + 2;
    }
    let mut open: Option<(char, usize)> = None;
    for (i, line) in lines.iter().enumerate().skip(start) {
        if let Some((c, n)) = fence(line) {
            match open {
                None => {
                    open = Some((c, n));
                    continue;
                }
                Some((oc, on)) if oc == c && n >= on && line.trim().len() == n => {
                    open = None;
                    continue;
                }
                Some(_) => continue,
            }
        }
        if open.is_some() {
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

#[cfg(test)]
mod tests {
    use super::{Heading, heading_level, headings};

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
}
