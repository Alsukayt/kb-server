//! Size limits of notes, routers and logs, read from `.kb/limits.toml`.
//!
//! The file is optional. When it is missing, the defaults hold. When it is
//! present it must follow the format exactly, or every write that checks a
//! size is refused (fail closed) and kb-checks fails.
//!
//! The format: comments (`#`) and blank lines, then each of these lines once,
//! in any order. Values are whole numbers of bytes, written in digits only.
//!
//! ```text
//! version = 1
//! note_warn_bytes = 16384
//! note_max_bytes = 32768
//! root_router_max_bytes = 8192
//! area_router_max_bytes = 16384
//! log_warn_bytes = 65536
//! log_max_bytes = 131072
//! ```
//!
//! The two log keys came in version 0.2 after the others. Each may be left
//! out and then takes its default, so a file written before them still
//! parses. When given, they follow the same rules as the other keys.
//!
//! Every value is from 1 to [`MAX_VALUE`], `note_warn_bytes` is not above
//! `note_max_bytes`, and `log_warn_bytes` is not above `log_max_bytes`.
//! Error messages name the line and the kind of problem, never the text of
//! the line.

use std::fmt;

/// Where the settings file lives in a notes repository.
pub const LIMITS_PATH: &str = ".kb/limits.toml";

/// The largest value a limit may take: 16 MiB.
pub const MAX_VALUE: usize = 16 * 1024 * 1024;

/// The size limits, in bytes of plaintext.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// kb-checks warns on a note above this.
    pub note_warn_bytes: usize,
    /// The write tools refuse a note above this, unless the write makes the
    /// file smaller.
    pub note_max_bytes: usize,
    /// The root router (`README.md`). kb-checks fails above it.
    pub root_router_max_bytes: usize,
    /// An area router (`projects/README.md`, `users/<login>/README.md`).
    /// kb-checks fails above it.
    pub area_router_max_bytes: usize,
    /// kb-checks warns on a log (a file under `logs/`) above this.
    pub log_warn_bytes: usize,
    /// kb_append refuses a log above this. A log is only ever appended to.
    pub log_max_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        DEFAULT
    }
}

/// The limits when `.kb/limits.toml` is missing.
pub const DEFAULT: Limits = Limits {
    note_warn_bytes: 16 * 1024,
    note_max_bytes: 32 * 1024,
    root_router_max_bytes: 8 * 1024,
    area_router_max_bytes: 16 * 1024,
    log_warn_bytes: 64 * 1024,
    log_max_bytes: 128 * 1024,
};

/// The keys of the file, in the order the defaults text writes them.
const KEYS: [&str; 7] = [
    "version",
    "note_warn_bytes",
    "note_max_bytes",
    "root_router_max_bytes",
    "area_router_max_bytes",
    "log_warn_bytes",
    "log_max_bytes",
];

/// The keys from this index on may be left out; they take their defaults.
const FIRST_OPTIONAL: usize = 5;

/// The file a migration and a new notes base start with.
pub fn default_text() -> String {
    format!(
        "# Size limits in bytes of plain text, read by the server and kb-checks.\n\
         version = 1\n\
         note_warn_bytes = {}\n\
         note_max_bytes = {}\n\
         root_router_max_bytes = {}\n\
         area_router_max_bytes = {}\n\
         log_warn_bytes = {}\n\
         log_max_bytes = {}\n",
        DEFAULT.note_warn_bytes,
        DEFAULT.note_max_bytes,
        DEFAULT.root_router_max_bytes,
        DEFAULT.area_router_max_bytes,
        DEFAULT.log_warn_bytes,
        DEFAULT.log_max_bytes
    )
}

/// What is wrong with the settings file. `line` is 1 based; 0 means the
/// whole file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LimitsError {
    /// A line is not `key = digits`.
    Syntax { line: usize },
    /// A key that the format does not know.
    UnknownKey { line: usize },
    /// A key given twice.
    RepeatedKey { line: usize },
    /// A value of 0, or above [`MAX_VALUE`].
    OutOfRange { line: usize },
    /// The version is not 1.
    Version { line: usize },
    /// A key is missing. Holds the key, which is part of the format.
    MissingKey(&'static str),
    /// note_warn_bytes is above note_max_bytes.
    WarnAboveMax,
    /// log_warn_bytes is above log_max_bytes, the defaults counted.
    LogWarnAboveMax,
    /// A carriage return, a byte order mark or a control character.
    Characters,
}

impl fmt::Display for LimitsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{LIMITS_PATH} is not valid: ")?;
        match self {
            LimitsError::Syntax { line } => {
                write!(f, "line {line} is not of the form key = number")
            }
            LimitsError::UnknownKey { line } => write!(f, "line {line} has an unknown key"),
            LimitsError::RepeatedKey { line } => {
                write!(f, "line {line} repeats a key given before")
            }
            LimitsError::OutOfRange { line } => {
                write!(f, "line {line} has a value outside 1 to {MAX_VALUE}")
            }
            LimitsError::Version { line } => write!(f, "line {line}: version must be 1"),
            LimitsError::MissingKey(k) => write!(f, "the key {k} is missing"),
            LimitsError::WarnAboveMax => f.write_str("note_warn_bytes is above note_max_bytes"),
            LimitsError::LogWarnAboveMax => f.write_str(
                "log_warn_bytes is above log_max_bytes (a missing one takes its default)",
            ),
            LimitsError::Characters => {
                f.write_str("it holds a carriage return, a byte order mark or a control character")
            }
        }
    }
}

impl std::error::Error for LimitsError {}

/// Parses the settings file strictly.
pub fn parse(text: &str) -> Result<Limits, LimitsError> {
    let strict = !cfg!(feature = "break_limits_strict");
    if strict
        && text
            .chars()
            .any(|c| c == '\u{feff}' || (c.is_control() && c != '\n' && c != '\t'))
    {
        return Err(LimitsError::Characters);
    }
    let mut values: [Option<usize>; 7] = [None; 7];
    for (i, raw) in text.split('\n').enumerate() {
        let line = i + 1;
        let l = raw.trim_matches([' ', '\t']);
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let Some((key, value)) = l.split_once('=') else {
            if strict {
                return Err(LimitsError::Syntax { line });
            }
            continue;
        };
        let (key, value) = (
            key.trim_matches([' ', '\t']),
            value.trim_matches([' ', '\t']),
        );
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) || value.len() > 9 {
            if strict {
                return Err(LimitsError::Syntax { line });
            }
            continue;
        }
        let n: usize = value.parse().map_err(|_| LimitsError::Syntax { line })?;
        let Some(k) = KEYS.iter().position(|k| *k == key) else {
            if strict {
                return Err(LimitsError::UnknownKey { line });
            }
            continue;
        };
        if values[k].is_some() && strict {
            return Err(LimitsError::RepeatedKey { line });
        }
        if k == 0 {
            if n != 1 && strict {
                return Err(LimitsError::Version { line });
            }
        } else if (n == 0 || n > MAX_VALUE) && !cfg!(feature = "break_limits_range") {
            return Err(LimitsError::OutOfRange { line });
        }
        values[k] = Some(n);
    }
    let defaults = [
        1,
        DEFAULT.note_warn_bytes,
        DEFAULT.note_max_bytes,
        DEFAULT.root_router_max_bytes,
        DEFAULT.area_router_max_bytes,
        DEFAULT.log_warn_bytes,
        DEFAULT.log_max_bytes,
    ];
    let mut got = [0usize; 7];
    for (k, v) in values.iter().enumerate() {
        match v {
            Some(n) => got[k] = *n,
            None if k >= FIRST_OPTIONAL => got[k] = defaults[k],
            None if !cfg!(feature = "break_limits_missing_key") => {
                return Err(LimitsError::MissingKey(KEYS[k]));
            }
            None => got[k] = 0,
        }
    }
    let limits = Limits {
        note_warn_bytes: got[1],
        note_max_bytes: got[2],
        root_router_max_bytes: got[3],
        area_router_max_bytes: got[4],
        log_warn_bytes: got[5],
        log_max_bytes: got[6],
    };
    if limits.note_warn_bytes > limits.note_max_bytes && strict {
        return Err(LimitsError::WarnAboveMax);
    }
    if limits.log_warn_bytes > limits.log_max_bytes && strict {
        return Err(LimitsError::LogWarnAboveMax);
    }
    Ok(limits)
}

/// Which limit a path falls under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The root `README.md`.
    RootRouter,
    /// `projects/README.md` or `users/<login>/README.md`.
    AreaRouter,
    /// A file in the top level `logs/` folder, in any letter case, the
    /// way the log guards read it, or a file in a person's proposals
    /// folder: both are month files that only grow.
    Log,
    /// Any other note.
    Note,
}

/// The kind of a path relative to the root of the notes. The routers are
/// the ones kb_router assembles and kb-checks reads.
pub fn kind_of(path: &str) -> Kind {
    if path == "README.md" {
        return Kind::RootRouter;
    }
    if path
        .split_once('/')
        .is_some_and(|(top, _)| top.eq_ignore_ascii_case(crate::path::LOGS_FOLDER))
    {
        return Kind::Log;
    }
    if crate::path::is_proposals_path(path) && !cfg!(feature = "break_proposals_limit") {
        return Kind::Log;
    }
    if path == "projects/README.md" {
        return Kind::AreaRouter;
    }
    let segs: Vec<&str> = path.split('/').collect();
    if segs.len() == 3 && segs[0] == "users" && segs[2] == "README.md" {
        return Kind::AreaRouter;
    }
    Kind::Note
}

impl Limits {
    /// The most bytes a write may leave in the file at `path`. A router
    /// holds to its own, lower limit, so a write through the server never
    /// leaves a router that kb-checks fails. A log holds to the log limit.
    pub fn max_for(&self, path: &str) -> usize {
        match kind_of(path) {
            Kind::RootRouter => self.root_router_max_bytes,
            Kind::AreaRouter => self.area_router_max_bytes,
            Kind::Log if cfg!(feature = "break_log_limit") => self.note_max_bytes,
            Kind::Log => self.log_max_bytes,
            Kind::Note => self.note_max_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_text_parses_to_the_defaults() {
        assert_eq!(parse(&default_text()), Ok(DEFAULT));
        assert_eq!(DEFAULT.note_warn_bytes, 16384);
        assert_eq!(DEFAULT.note_max_bytes, 32768);
        assert_eq!(DEFAULT.root_router_max_bytes, 8192);
        assert_eq!(DEFAULT.area_router_max_bytes, 16384);
    }

    fn with(line: &str) -> String {
        default_text() + line + "\n"
    }

    #[test]
    fn limits_refuse_bad_syntax() {
        assert_eq!(parse(&with("oops")), Err(LimitsError::Syntax { line: 9 }));
        assert_eq!(
            parse("version = 1\nnote_max_bytes = 12kb\n"),
            Err(LimitsError::Syntax { line: 2 })
        );
        assert_eq!(
            parse("version = 1\nnote_max_bytes = -5\n"),
            Err(LimitsError::Syntax { line: 2 })
        );
        assert_eq!(
            parse("version = 1\nnote_max_bytes = \"5\"\n"),
            Err(LimitsError::Syntax { line: 2 })
        );
    }

    #[test]
    fn limits_refuse_unknown_and_repeated_keys() {
        assert_eq!(
            parse(&with("note_limit = 5")),
            Err(LimitsError::UnknownKey { line: 9 })
        );
        assert_eq!(
            parse(&with("note_max_bytes = 40000")),
            Err(LimitsError::RepeatedKey { line: 9 })
        );
    }

    #[test]
    fn limits_refuse_bad_version_and_characters() {
        let t = default_text().replace("version = 1", "version = 2");
        assert_eq!(parse(&t), Err(LimitsError::Version { line: 2 }));
        assert_eq!(
            parse(&default_text().replace('\n', "\r\n")),
            Err(LimitsError::Characters)
        );
        assert_eq!(
            parse(&format!("\u{feff}{}", default_text())),
            Err(LimitsError::Characters)
        );
    }

    #[test]
    fn limits_refuse_out_of_range() {
        let t = default_text().replace("note_max_bytes = 32768", "note_max_bytes = 0");
        assert_eq!(parse(&t), Err(LimitsError::OutOfRange { line: 4 }));
        let t = default_text().replace("note_max_bytes = 32768", "note_max_bytes = 999999999");
        assert_eq!(parse(&t), Err(LimitsError::OutOfRange { line: 4 }));
    }

    #[test]
    fn limits_refuse_missing_key() {
        let t = default_text().replace("root_router_max_bytes = 8192\n", "");
        assert_eq!(
            parse(&t),
            Err(LimitsError::MissingKey("root_router_max_bytes"))
        );
        assert_eq!(parse(""), Err(LimitsError::MissingKey("version")));
    }

    #[test]
    fn limits_refuse_warn_above_max() {
        let t = default_text().replace("note_warn_bytes = 16384", "note_warn_bytes = 40000");
        assert_eq!(parse(&t), Err(LimitsError::WarnAboveMax));
    }

    #[test]
    fn limits_error_never_quotes_the_line() {
        let e = parse(&with("secretish_word = 5")).unwrap_err();
        assert!(!e.to_string().contains("secretish"), "{e}");
    }

    /// The file version 0.2 slice B wrote: the note and router keys only.
    const WITHOUT_LOG_KEYS: &str = "# Size limits\nversion = 1\nnote_warn_bytes = 16384\n\
        note_max_bytes = 32768\nroot_router_max_bytes = 8192\narea_router_max_bytes = 16384\n";

    const LOG: &str = "logs/runs/2026-12.md";

    #[test]
    fn default_text_holds_the_log_limits() {
        let t = default_text();
        assert!(t.contains("\nlog_warn_bytes = 65536\n"), "{t}");
        assert!(t.contains("\nlog_max_bytes = 131072\n"), "{t}");
        assert_eq!(parse(&t).map(|l| l.max_for(LOG)), Ok(131072));
        assert_eq!(DEFAULT.max_for(LOG), 131072);
    }

    #[test]
    fn log_limits_default_when_missing() {
        let l = parse(WITHOUT_LOG_KEYS).expect("a file without the log keys parses");
        assert_eq!(l.max_for(LOG), 131072);
        assert_eq!(l.max_for("projects/a/overview.md"), 32768);
    }

    #[test]
    fn log_limits_are_read_from_the_file() {
        let t = format!("{WITHOUT_LOG_KEYS}log_warn_bytes = 1000\nlog_max_bytes = 2000\n");
        let l = parse(&t).expect("parses");
        assert_eq!(l.max_for(LOG), 2000);
        assert_eq!(l.max_for("projects/a/overview.md"), 32768);
    }

    #[test]
    fn log_limits_refuse_malformed_values() {
        let w = WITHOUT_LOG_KEYS;
        assert_eq!(
            parse(&format!("{w}log_max_bytes = 0\n")),
            Err(LimitsError::OutOfRange { line: 7 })
        );
        assert_eq!(
            parse(&format!("{w}log_max_bytes = 12kb\n")),
            Err(LimitsError::Syntax { line: 7 })
        );
        assert_eq!(
            parse(&format!("{w}log_max_bytes = 2000\nlog_max_bytes = 3000\n")),
            Err(LimitsError::RepeatedKey { line: 8 })
        );
    }

    #[test]
    fn log_limits_refuse_warn_above_max() {
        let t = format!("{WITHOUT_LOG_KEYS}log_warn_bytes = 3000\nlog_max_bytes = 2000\n");
        let e = parse(&t).expect_err("warn above max is refused");
        assert!(e.to_string().contains("log_warn_bytes"), "{e}");
        // Only one of the two given: the other takes its default.
        let t = format!("{WITHOUT_LOG_KEYS}log_warn_bytes = 200000\n");
        let e = parse(&t).expect_err("warn above the default max is refused");
        assert!(e.to_string().contains("log_warn_bytes"), "{e}");
    }

    #[test]
    fn proposals_hold_to_the_log_limits() {
        for p in [
            "users/sample-user/proposals/2026-12.md",
            "users/other/proposals/x.md",
            "Users/a/Proposals/2026-12.md",
        ] {
            assert_eq!(kind_of(p), Kind::Log, "{p}");
            assert_eq!(Limits::default().max_for(p), DEFAULT.log_max_bytes, "{p}");
        }
        for p in [
            "users/sample-user/proposals.md",
            "projects/proposals/a.md",
            "proposals/a.md",
        ] {
            assert_eq!(kind_of(p), Kind::Note, "{p}");
        }
    }

    #[test]
    fn kinds_of_paths() {
        assert_eq!(kind_of("README.md"), Kind::RootRouter);
        assert_eq!(kind_of("projects/README.md"), Kind::AreaRouter);
        assert_eq!(kind_of("users/sample-user/README.md"), Kind::AreaRouter);
        assert_eq!(kind_of("users/sample-user/notes.md"), Kind::Note);
        assert_eq!(kind_of("projects/a/README.md"), Kind::Note);
        assert_eq!(DEFAULT.max_for("README.md"), 8192);
        assert_eq!(DEFAULT.max_for("projects/README.md"), 16384);
        assert_eq!(DEFAULT.max_for("projects/a/overview.md"), 32768);
    }
}
