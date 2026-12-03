//! The path rule every write applies to every path it touches.
//!
//! A note path is relative to the repository root and:
//!
//! - is not empty and at most [`MAX_PATH_BYTES`] bytes long;
//! - holds only lowercase ASCII letters, digits, `-`, `_`, `.` and `/`, with
//!   one exception: the last segment may be exactly `README.md`, the name of
//!   every router;
//! - has no last segment equal to `readme.md` in any other case, because
//!   `readme.md` and `README.md` are one file on Windows and macOS;
//! - has no empty segment, so no leading slash, no trailing slash and no `//`;
//! - has no segment starting with `.`, which also rules out `.` and `..`;
//! - has no folder whose name ends in `.md`, so a file and a folder never
//!   share a path;
//! - ends in `.md`.
//!
//! A path is in the archive when any of its folders is named `archive`.

use std::fmt;

/// The longest path accepted, in bytes.
pub const MAX_PATH_BYTES: usize = 255;

/// The one file name allowed to hold capitals: the router of an area.
pub const ROUTER_NAME: &str = "README.md";

/// Which part of the path rule a path broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathRule {
    /// The path is empty or longer than [`MAX_PATH_BYTES`].
    Length,
    /// The path holds a capital letter.
    Uppercase,
    /// The path holds a character outside the allowed set.
    Character,
    /// The path has an empty segment.
    EmptySegment,
    /// A segment starts with a dot.
    DotSegment,
    /// The path does not end in `.md`.
    NotMarkdown,
    /// A folder name ends in `.md`.
    FolderMarkdown,
    /// The last segment is `readme.md` in a case other than `README.md`.
    RouterName,
}

impl fmt::Display for PathRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PathRule::Length => "a path must hold 1 to 255 bytes",
            PathRule::Uppercase => "a path must be lowercase, except a file named README.md",
            PathRule::Character => {
                "a path may hold only a to z, 0 to 9, hyphen, underscore, dot and slash"
            }
            PathRule::EmptySegment => "a path must be relative, with no empty segment",
            PathRule::DotSegment => "no path segment may start with a dot",
            PathRule::NotMarkdown => "a path must end in .md",
            PathRule::FolderMarkdown => "a folder name must not end in .md",
            PathRule::RouterName => "a router file must be named exactly README.md",
        })
    }
}

/// A path that follows the path rule.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NotePath(String);

impl NotePath {
    /// Checks `path` against the path rule.
    pub fn parse(path: &str) -> Result<Self, PathRule> {
        if path.is_empty() || (path.len() > MAX_PATH_BYTES && !cfg!(feature = "break_path_length"))
        {
            return Err(PathRule::Length);
        }
        let segments: Vec<&str> = path.split('/').collect();
        let last = segments.len() - 1;
        for (i, seg) in segments.iter().enumerate() {
            if seg.is_empty() && !cfg!(feature = "break_path_empty_segment") {
                return Err(PathRule::EmptySegment);
            }
            if seg.starts_with('.') && !cfg!(feature = "break_path_dot_segment") {
                return Err(PathRule::DotSegment);
            }
            if i == last && seg.eq_ignore_ascii_case(ROUTER_NAME) {
                if *seg == ROUTER_NAME {
                    continue;
                }
                if !cfg!(feature = "break_path_router_name") {
                    return Err(PathRule::RouterName);
                }
            }
            for c in seg.chars() {
                if c.is_ascii_uppercase() {
                    if !cfg!(feature = "break_path_uppercase") {
                        return Err(PathRule::Uppercase);
                    }
                    continue;
                }
                let allowed =
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.');
                if !allowed && !cfg!(feature = "break_path_charset") {
                    return Err(PathRule::Character);
                }
            }
        }
        if segments[..last].iter().any(|s| s.ends_with(".md"))
            && !cfg!(feature = "break_path_folder_markdown")
        {
            return Err(PathRule::FolderMarkdown);
        }
        if !path.ends_with(".md") && !cfg!(feature = "break_path_markdown") {
            return Err(PathRule::NotMarkdown);
        }
        Ok(Self(path.to_owned()))
    }

    /// Wraps a path without checking it. Used only where a break_ feature
    /// removes a path check for the guard removal harness.
    pub(crate) fn unchecked(path: &str) -> Self {
        Self(path.to_owned())
    }

    /// The path as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// True when any folder on the path is named `archive`.
    pub fn is_in_archive(&self) -> bool {
        let mut segments: Vec<&str> = self.0.split('/').collect();
        segments.pop();
        segments.contains(&"archive")
    }
}

impl fmt::Display for NotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_PATH_BYTES, NotePath, PathRule};

    fn rule(path: &str) -> Result<(), PathRule> {
        NotePath::parse(path).map(|_| ())
    }

    #[test]
    fn path_accepts_plain_paths() {
        for p in [
            "a.md",
            "glossary.md",
            "projects/alpha-one/overview.md",
            "users/sample_user/personal/2026-notes.v2.md",
            "README.md",
            "projects/README.md",
            "users/sample-user/README.md",
        ] {
            assert_eq!(rule(p), Ok(()), "{p}");
        }
    }

    #[test]
    fn path_refuses_too_long() {
        assert_eq!(rule(""), Err(PathRule::Length));
        let ok = format!("{}.md", "a".repeat(MAX_PATH_BYTES - 3));
        assert_eq!(rule(&ok), Ok(()));
        let long = format!("{}.md", "a".repeat(MAX_PATH_BYTES - 2));
        assert_eq!(rule(&long), Err(PathRule::Length));
    }

    #[test]
    fn path_refuses_uppercase() {
        assert_eq!(rule("Notes.md"), Err(PathRule::Uppercase));
        assert_eq!(rule("projects/Alpha/overview.md"), Err(PathRule::Uppercase));
        assert_eq!(rule("README.md/a.md"), Err(PathRule::Uppercase));
        assert_eq!(rule("notes.MD"), Err(PathRule::Uppercase));
    }

    #[test]
    fn path_refuses_other_characters() {
        for p in [
            "my notes.md",
            "a\\b.md",
            "c:/a.md",
            "caf\u{e9}.md",
            "a\u{0}.md",
            "a~b.md",
            "a%2e.md",
            "a?.md",
            "a\n.md",
        ] {
            assert_eq!(rule(p), Err(PathRule::Character), "{p:?}");
        }
    }

    #[test]
    fn path_refuses_empty_segment() {
        for p in ["/a.md", "a//b.md", "a/b.md/", "/"] {
            assert_eq!(rule(p), Err(PathRule::EmptySegment), "{p}");
        }
    }

    #[test]
    fn path_refuses_dot_segment() {
        for p in [
            "../a.md",
            "a/../b.md",
            "a/./b.md",
            ".hidden.md",
            "a/.md",
            ".github/a.md",
        ] {
            assert_eq!(rule(p), Err(PathRule::DotSegment), "{p}");
        }
    }

    #[test]
    fn path_refuses_non_markdown() {
        for p in ["a.txt", "a", "a.md.txt", "notes/a.mdx"] {
            assert_eq!(rule(p), Err(PathRule::NotMarkdown), "{p}");
        }
    }

    /// A folder named like a note would let a file and a folder share a
    /// path. The refusal is compared as text so the test compiles before
    /// the rule exists.
    #[test]
    fn path_refuses_folder_ending_in_md() {
        for p in [
            "notes/a.md/b.md",
            "a.md/b.md",
            "x/y.md/z/w.md",
            "readme.md/a.md",
        ] {
            assert_eq!(format!("{:?}", rule(p)), "Err(FolderMarkdown)", "{p}");
        }
        for p in ["notes/a.mdx/b.md", "md/a.md", "a.md.d/b.md"] {
            assert_eq!(rule(p), Ok(()), "{p}");
        }
    }

    /// readme.md and README.md collide on Windows and macOS, so only the
    /// exact name README.md is a router name.
    #[test]
    fn path_refuses_readme_in_other_case() {
        for p in [
            "readme.md",
            "notes/readme.md",
            "Readme.md",
            "notes/README.MD",
        ] {
            assert_eq!(format!("{:?}", rule(p)), "Err(RouterName)", "{p}");
        }
        for p in [
            "README.md",
            "notes/README.md",
            "readme-old.md",
            "notes/readmes.md",
        ] {
            assert_eq!(rule(p), Ok(()), "{p}");
        }
    }

    #[test]
    fn archive_is_any_folder_named_archive() {
        let yes = ["archive/a.md", "projects/alpha/archive/b.md"];
        let no = ["archive.md", "archives/a.md", "projects/archive-notes.md"];
        for p in yes {
            assert!(NotePath::parse(p).unwrap().is_in_archive(), "{p}");
        }
        for p in no {
            assert!(!NotePath::parse(p).unwrap().is_in_archive(), "{p}");
        }
    }
}
