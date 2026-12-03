//! Findings and the report for one run.
//!
//! One line per finding, five fields separated by one tab:
//! check id (1 to 8), level (`fail` or `warn`), path, line (`-` when the
//! finding has no line), message. The message names the kind and the
//! position of a finding. It never quotes what was found. Lines are sorted
//! by path, then line, then check id, so two runs on the same notes give
//! the same report.

/// How a finding counts. Only `Fail` fails the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Fail,
    Warn,
}

impl Level {
    fn word(self) -> &'static str {
        match self {
            Level::Fail => "fail",
            Level::Warn => "warn",
        }
    }
}

/// One finding of one check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub check: u8,
    pub level: Level,
    pub path: String,
    /// 1 based line, or 0 when the finding has no line.
    pub line: usize,
    pub message: String,
}

impl Finding {
    /// The report line, without a line break.
    pub fn to_line(&self) -> String {
        let line = if self.line == 0 {
            "-".to_string()
        } else {
            self.line.to_string()
        };
        format!(
            "{}\t{}\t{}\t{}\t{}",
            self.check,
            self.level.word(),
            clean(&self.path),
            line,
            clean(&self.message)
        )
    }
}

/// Control characters never reach the report, so a path cannot forge a line.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// All findings of one run.
#[derive(Debug, Default)]
pub struct Report {
    findings: Vec<Finding>,
}

impl Report {
    pub fn push(&mut self, check: u8, level: Level, path: &str, line: usize, message: &str) {
        self.findings.push(Finding {
            check,
            level,
            path: path.to_string(),
            line,
            message: message.to_string(),
        });
    }

    pub(crate) fn sort(&mut self) {
        self.findings
            .sort_by(|a, b| (&a.path, a.line, a.check).cmp(&(&b.path, b.line, b.check)));
        self.findings.dedup();
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// True when a check that fails the push has a finding.
    pub fn has_failures(&self) -> bool {
        !cfg!(feature = "break_exit_code") && self.findings.iter().any(|f| f.level == Level::Fail)
    }

    /// The report text: one line per finding, each ending in a line break.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for f in &self.findings {
            out.push_str(&f.to_line());
            out.push('\n');
        }
        out
    }

    /// Counts for the summary line: (fail, warn).
    pub fn counts(&self) -> (usize, usize) {
        let fail = self
            .findings
            .iter()
            .filter(|f| f.level == Level::Fail)
            .count();
        (fail, self.findings.len() - fail)
    }
}
