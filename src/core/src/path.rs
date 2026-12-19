//! The path rule every write applies to every path it touches.
//!
//! A note path is relative to the repository root and:
//!
//! - is not empty and at most [`MAX_PATH_BYTES`] bytes long;
//! - holds only lowercase ASCII letters, digits, `-`, `_`, `.` and `/`, with
//!   one exception: the last segment may be exactly `README.md`, the name of
//!   every router, and a path may be exactly `skills/<name>/SKILL.md`, the
//!   file every skill folder needs, with `<name>` itself following the rule;
//! - has no last segment equal to `readme.md` in any other case, because
//!   `readme.md` and `README.md` are one file on Windows and macOS;
//! - has no last segment equal to `skill.md` ignoring case, except exactly
//!   `SKILL.md` at `skills/<name>/`, for the same reason;
//! - has no empty segment, so no leading slash, no trailing slash and no `//`;
//! - has no segment starting with `.`, which also rules out `.` and `..`;
//! - has no folder whose name ends in `.md`, so a file and a folder never
//!   share a path;
//! - ends in `.md`.
//!
//! A path is in the archive when any of its folders is named `archive`, in
//! any letter case.
//!
//! Reads follow a wider rule, [`ReadPath`]: phase 3 moves existing notes
//! onto the template, and those may not follow the write rule. A read path
//! is relative to the repository root and:
//!
//! - is not empty and at most [`MAX_READ_PATH_BYTES`] bytes long;
//! - has no empty segment, so no leading slash, no trailing slash and no
//!   `//`;
//! - has no segment starting with `.`, which also rules out `.` and `..`;
//! - holds no backslash, no control character (Cc), no line or paragraph
//!   separator (U+2028, U+2029) and no format character (Cf, such as bidi
//!   controls and zero width characters), the same set the commit message
//!   refuses for the client and the session, so a path never looks like
//!   another path;
//! - ends in `.md`, in lowercase, the extension every check of the notes
//!   reads.
//!
//! Capitals, spaces and letters outside ASCII are accepted.

use crate::commit;
use std::fmt;

/// The longest path accepted, in bytes.
pub const MAX_PATH_BYTES: usize = 255;

/// The longest path a read accepts, in bytes.
pub const MAX_READ_PATH_BYTES: usize = 1024;

/// The one file name allowed to hold capitals: the router of an area.
pub const ROUTER_NAME: &str = "README.md";

/// The file a skill folder needs, allowed only as `skills/<name>/SKILL.md`.
pub const SKILL_NAME: &str = "SKILL.md";

/// The folder that holds one folder per skill.
pub const SKILLS_FOLDER: &str = "skills";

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
    /// The last segment is `skill.md` ignoring case, other than exactly
    /// `SKILL.md` at `skills/<name>/`.
    SkillName,
}

impl fmt::Display for PathRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PathRule::Length => "a path must hold 1 to 255 bytes",
            PathRule::Uppercase => {
                "a path must be lowercase, except a file named README.md or skills/<name>/SKILL.md"
            }
            PathRule::Character => {
                "a path may hold only a to z, 0 to 9, hyphen, underscore, dot and slash"
            }
            PathRule::EmptySegment => "a path must be relative, with no empty segment",
            PathRule::DotSegment => "no path segment may start with a dot",
            PathRule::NotMarkdown => "a path must end in .md",
            PathRule::FolderMarkdown => "a folder name must not end in .md",
            PathRule::RouterName => "a router file must be named exactly README.md",
            PathRule::SkillName => {
                "a skill file must be named exactly SKILL.md, at skills/<name>/SKILL.md"
            }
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
            if i == last && seg.eq_ignore_ascii_case(SKILL_NAME) {
                if i == 2 && *seg == SKILL_NAME && segments[0] == SKILLS_FOLDER {
                    continue;
                }
                if !cfg!(feature = "break_path_skill_name") {
                    return Err(PathRule::SkillName);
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

    /// True when any folder on the path is named `archive`, in any letter
    /// case, so a case variant never slips past the archive guards.
    pub fn is_in_archive(&self) -> bool {
        let mut segments: Vec<&str> = self.0.split('/').collect();
        segments.pop();
        segments.iter().any(|s| {
            if cfg!(feature = "break_archive_case") {
                *s == "archive"
            } else {
                s.eq_ignore_ascii_case("archive")
            }
        })
    }
}

/// The top level folder of run logs.
pub const LOGS_FOLDER: &str = "logs";

/// The folder of proposals inside each person's folder:
/// `users/<login>/proposals/`.
pub const PROPOSALS_FOLDER: &str = "proposals";

/// True when `path` lies in a proposals folder, `users/<login>/proposals/`
/// at any depth, with `users` and `proposals` in any letter case, so a case
/// variant never slips past the proposal guards.
pub fn is_proposals_path(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    segs.len() >= 4
        && segs[0].eq_ignore_ascii_case(crate::caller::USERS_FOLDER)
        && segs[2].eq_ignore_ascii_case(PROPOSALS_FOLDER)
}

/// The proposals file of `folder` for the month of `day` (`YYYY-MM-DD`):
/// `users/<folder>/proposals/YYYY-MM.md`.
pub fn proposals_file(folder: &str, day: &str) -> String {
    let month = day.get(..7).unwrap_or(day);
    format!("users/{folder}/{PROPOSALS_FOLDER}/{month}.md")
}

/// True when `name` is a log name: one word of lowercase ASCII letters.
fn is_log_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase())
}

/// True when `file` is exactly `YYYY-MM.md` with a month from 01 to 12.
fn is_month_file(file: &str) -> bool {
    let b = file.as_bytes();
    if b.len() != 10 || &file[7..] != ".md" || b[4] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) {
        return false;
    }
    let month = (b[5] - b'0') * 10 + (b[6] - b'0');
    (1..=12).contains(&month)
}

impl NotePath {
    /// True when the path sits in the top level `logs` folder, in any
    /// letter case, so a case variant never slips past the log guards.
    pub fn is_in_logs(&self) -> bool {
        self.0
            .split_once('/')
            .is_some_and(|(top, _)| top.eq_ignore_ascii_case(LOGS_FOLDER))
    }

    /// True when the path lies in a proposals folder. See
    /// [`is_proposals_path`].
    pub fn is_in_proposals(&self) -> bool {
        is_proposals_path(&self.0)
    }

    /// For a path in the logs folder: the log name when the path is
    /// exactly `logs/<name>/YYYY-MM.md`, `<name>` one lowercase word and the
    /// month from 01 to 12. `None` for any other path.
    pub fn log_name(&self) -> Option<&str> {
        let mut segs = self.0.split('/');
        let (Some(top), Some(name), Some(file), None) =
            (segs.next(), segs.next(), segs.next(), segs.next())
        else {
            return None;
        };
        (top == LOGS_FOLDER && is_log_name(name) && is_month_file(file)).then_some(name)
    }
}

impl fmt::Display for NotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which part of the read rule a path broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadRule {
    /// The path is empty or longer than [`MAX_READ_PATH_BYTES`].
    Length,
    /// The path has an empty segment.
    EmptySegment,
    /// A segment starts with a dot.
    DotSegment,
    /// The path holds a backslash.
    Backslash,
    /// The path holds a control, line separator, paragraph separator or
    /// format character.
    Control,
    /// The path does not end in `.md`.
    NotMarkdown,
}

impl fmt::Display for ReadRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ReadRule::Length => "a path must hold 1 to 1024 bytes",
            ReadRule::EmptySegment => "a path must be relative, with no empty segment",
            ReadRule::DotSegment => "no path segment may start with a dot",
            ReadRule::Backslash => "a path separates folders with /, never a backslash",
            ReadRule::Control => "a path must not hold a control, separator or format character",
            ReadRule::NotMarkdown => "a path must end in .md",
        })
    }
}

/// A path that follows the read rule. See the module documentation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReadPath(String);

impl ReadPath {
    /// Checks `path` against the read rule.
    pub fn parse(path: &str) -> Result<Self, ReadRule> {
        if path.is_empty()
            || (path.len() > MAX_READ_PATH_BYTES && !cfg!(feature = "break_read_rule_length"))
        {
            return Err(ReadRule::Length);
        }
        if path.contains('\\') && !cfg!(feature = "break_read_rule_backslash") {
            return Err(ReadRule::Backslash);
        }
        if path.chars().any(char::is_control) && !cfg!(feature = "break_read_rule_control") {
            return Err(ReadRule::Control);
        }
        if path.chars().any(commit::is_format) && !cfg!(feature = "break_read_rule_format") {
            return Err(ReadRule::Control);
        }
        if path.chars().any(commit::is_separator) && !cfg!(feature = "break_read_rule_separator") {
            return Err(ReadRule::Control);
        }
        for seg in path.split('/') {
            if seg.is_empty() && !cfg!(feature = "break_read_rule_empty_segment") {
                return Err(ReadRule::EmptySegment);
            }
            if seg.starts_with('.') && !cfg!(feature = "break_read_rule_dot_segment") {
                return Err(ReadRule::DotSegment);
            }
        }
        let markdown = path.ends_with(".md")
            || (cfg!(feature = "break_read_rule_extension_case")
                && path.to_ascii_lowercase().ends_with(".md"));
        if !markdown && !cfg!(feature = "break_read_rule_markdown") {
            return Err(ReadRule::NotMarkdown);
        }
        Ok(Self(path.to_owned()))
    }

    /// Wraps a path without checking it. Used only where a break_ feature
    /// removes the read rule for the guard removal harness.
    pub(crate) fn unchecked(path: &str) -> Self {
        Self(path.to_owned())
    }

    /// The path as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReadPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_PATH_BYTES, MAX_READ_PATH_BYTES, NotePath, PathRule, ReadPath, ReadRule};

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
        for p in [
            "skills/Alpha/SKILL.md",
            "skills/alpha/SKILLS.md",
            "skills/alpha/SKILL.md/a.md",
        ] {
            assert_eq!(rule(p), Err(PathRule::Uppercase), "{p}");
        }
    }

    /// A skill folder needs a file named SKILL.md. Only that exact name,
    /// only as skills/<name>/SKILL.md, with the name in lowercase.
    #[test]
    fn path_accepts_skill_file() {
        for p in [
            "skills/alpha/SKILL.md",
            "skills/sample-skill/SKILL.md",
            "skills/a_1/SKILL.md",
        ] {
            assert_eq!(rule(p), Ok(()), "{p}");
        }
        assert_eq!(rule("skills/caf\u{e9}/SKILL.md"), Err(PathRule::Character));
        assert_eq!(rule("skills/.x/SKILL.md"), Err(PathRule::DotSegment));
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

    /// skill.md and SKILL.md collide on Windows and macOS, so a last segment
    /// equal to SKILL.md ignoring case is refused everywhere but exactly
    /// skills/<name>/SKILL.md.
    #[test]
    fn path_refuses_skill_name_in_other_case() {
        for p in [
            "skills/a/skill.md",
            "skills/alpha/skill.md",
            "skill.md",
            "notes/skill.md",
            "skills/alpha/Skill.md",
            "skills/alpha/SKILL.MD",
            "Skill.md",
            "notes/SKILL.MD",
            "SKILL.md",
            "notes/SKILL.md",
            "skills/SKILL.md",
            "skills/a/b/SKILL.md",
            "projects/a/SKILL.md",
        ] {
            assert_eq!(format!("{:?}", rule(p)), "Err(SkillName)", "{p}");
        }
        for p in [
            "skills/alpha/SKILL.md",
            "skills/a/skills.md",
            "notes/skill-old.md",
        ] {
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

    #[test]
    fn logs_folder_is_the_top_level_one_in_any_case() {
        for p in [
            "logs/runs/2026-12.md",
            "logs/x.md",
            "Logs/a/b.md",
            "LOGS/a.md",
        ] {
            assert!(NotePath::unchecked(p).is_in_logs(), "{p}");
        }
        for p in [
            "logs.md",
            "projects/a/logs/b.md",
            "logsx/a.md",
            "projects/a/log/2026-12.md",
        ] {
            assert!(!NotePath::unchecked(p).is_in_logs(), "{p}");
        }
    }

    #[test]
    fn log_name_accepts_only_name_and_month() {
        let ok = [
            ("logs/runs/2026-12.md", "runs"),
            ("logs/agent/2026-01.md", "agent"),
            ("logs/x/1999-10.md", "x"),
        ];
        for (p, name) in ok {
            assert_eq!(NotePath::parse(p).unwrap().log_name(), Some(name), "{p}");
        }
        let bad = [
            "logs/2026-12.md",
            "logs/runs/2026-13.md",
            "logs/runs/2026-00.md",
            "logs/runs/2026-1.md",
            "logs/runs/26-12.md",
            "logs/runs/2026_12.md",
            "logs/runs/2026-12-01.md",
            "logs/runs/notes.md",
            "logs/runs/README.md",
            "logs/run-log/2026-12.md",
            "logs/runs2/2026-12.md",
            "logs/run_log/2026-12.md",
            "logs/a/b/2026-12.md",
            "logs/README.md",
        ];
        for p in bad {
            assert_eq!(NotePath::parse(p).unwrap().log_name(), None, "{p}");
        }
        assert_eq!(NotePath::unchecked("Logs/runs/2026-12.md").log_name(), None);
    }

    #[test]
    fn archive_folder_in_any_case_counts() {
        for p in ["Archive/a.md", "projects/ARCHIVE/b.md", "x/aRcHiVe/y/z.md"] {
            assert!(NotePath::unchecked(p).is_in_archive(), "{p}");
        }
        assert!(!NotePath::unchecked("Archives/a.md").is_in_archive());
        assert!(!NotePath::unchecked("x/Archive.md").is_in_archive());
    }

    fn read_rule(path: &str) -> Result<(), ReadRule> {
        ReadPath::parse(path).map(|_| ())
    }

    /// Reads take paths the write rule refuses: capitals, spaces, other
    /// scripts, punctuation, a folder named like a note.
    #[test]
    fn read_rule_accepts_existing_note_names() {
        for p in [
            "a.md",
            "Projects/Alpha/Overview.md",
            "notes/My Old Note.md",
            "notes/\u{645}\u{644}\u{627}\u{62d}\u{638}\u{627}\u{62a}.md",
            "notes/a?b=c&d.md",
            "readme.md",
            "notes/x.md/y.md",
            "archive/old.md",
        ] {
            assert_eq!(read_rule(p), Ok(()), "{p}");
        }
        let longest = format!("{}.md", "a".repeat(MAX_READ_PATH_BYTES - 3));
        assert_eq!(read_rule(&longest), Ok(()));
    }

    #[test]
    fn read_rule_refuses_too_long() {
        assert_eq!(read_rule(""), Err(ReadRule::Length));
        let long = format!("{}.md", "a".repeat(MAX_READ_PATH_BYTES - 2));
        assert_eq!(read_rule(&long), Err(ReadRule::Length));
    }

    #[test]
    fn read_rule_refuses_empty_segment() {
        for p in ["/a.md", "a//b.md", "/", "a/b.md/"] {
            assert_eq!(read_rule(p), Err(ReadRule::EmptySegment), "{p}");
        }
    }

    #[test]
    fn read_rule_refuses_dot_segment() {
        for p in [
            "../a.md",
            "a/../b.md",
            "a/./b.md",
            ".hidden.md",
            ".github/a.md",
            "Notes/.Obsidian/a.md",
        ] {
            assert_eq!(read_rule(p), Err(ReadRule::DotSegment), "{p}");
        }
    }

    #[test]
    fn read_rule_refuses_backslash() {
        for p in ["a\\b.md", "..\\a.md", "\\a.md"] {
            assert_eq!(read_rule(p), Err(ReadRule::Backslash), "{p:?}");
        }
    }

    #[test]
    fn read_rule_refuses_control_characters() {
        for p in ["a\n.md", "a\u{0}.md", "a\tb.md", "a\u{7f}.md", "a\u{85}.md"] {
            assert_eq!(read_rule(p), Err(ReadRule::Control), "{p:?}");
        }
    }

    /// Format characters (Unicode category Cf), the set the commit message
    /// already refuses for the client and the session: bidi controls, zero
    /// width characters, the byte order mark, tag characters. A path holding
    /// one can look like another path.
    #[test]
    fn read_rule_refuses_format_characters() {
        for p in [
            "users/other-user/\u{200b}personal/x.md",
            "a\u{200d}b.md",
            "a\u{202e}b.md",
            "notes/\u{2066}a\u{2069}.md",
            "\u{feff}a.md",
            "a\u{ad}b.md",
            "a\u{61c}b.md",
            "a\u{e0041}.md",
        ] {
            assert_eq!(
                format!("{:?}", read_rule(p)),
                "Err(Control)",
                "{:?}",
                p.escape_unicode().to_string()
            );
        }
    }

    /// The line and paragraph separators U+2028 and U+2029.
    #[test]
    fn read_rule_refuses_line_separators() {
        for p in ["a\u{2028}b.md", "notes/\u{2029}a.md"] {
            assert_eq!(
                format!("{:?}", read_rule(p)),
                "Err(Control)",
                "{:?}",
                p.escape_unicode().to_string()
            );
        }
    }

    #[test]
    fn read_rule_refuses_non_markdown() {
        for p in ["a.txt", "a", "a.md.txt", "notes/a.mdx"] {
            assert_eq!(read_rule(p), Err(ReadRule::NotMarkdown), "{p}");
        }
    }

    /// Only a lowercase .md extension: the checks of the notes read .md
    /// files only, so a .MD file would reach the model unchecked.
    #[test]
    fn read_rule_refuses_extension_in_other_case() {
        for p in ["a.MD", "a.Md", "Notes/A.mD"] {
            assert_eq!(read_rule(p), Err(ReadRule::NotMarkdown), "{p}");
        }
    }
}
