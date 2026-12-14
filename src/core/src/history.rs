//! kb_history: the commits that touched one path or one area, between two
//! dates, with the reason and the client from each commit message.
//!
//! STUB: the behaviour comes in the build commit.

use crate::caller::Caller;
use crate::path::ReadRule;
use crate::storage::{CommitId, Storage, StorageError};
use serde_json::{Value, json};
use std::fmt;

/// The commits asked for in one request. Invented.
pub const PAGE: usize = 100;

/// The most requests one listing makes. Invented.
pub const PAGES: usize = 2;

/// The most commits one answer shows. Invented.
pub const MAX_SHOWN: usize = 50;

/// The limits of one listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Commits asked for in one request.
    pub per_page: usize,
    /// The most requests.
    pub max_pages: usize,
    /// The most commits shown.
    pub max_shown: usize,
}

impl Limits {
    /// The limits the tool uses.
    pub const DEFAULT: Limits = Limits {
        per_page: PAGE,
        max_pages: PAGES,
        max_shown: MAX_SHOWN,
    };
}

/// What is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    /// A file or a folder. The empty text means the whole base.
    pub path: &'a str,
    /// The start: `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SSZ`.
    pub since: &'a str,
    /// The end, the same forms. None: no end.
    pub until: Option<&'a str>,
}

/// Why a listing was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The path breaks the folder form of the read rule.
    Path(ReadRule),
    /// since is not a date.
    Since,
    /// until is not a date.
    Until,
    /// since is after until.
    Range,
    /// The range holds too many commits.
    TooMany,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("refused")
    }
}

/// Why a listing failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryError {
    /// The request was refused.
    Refused(Refusal),
    /// The commit does not exist.
    CommitNotFound,
    /// The storage failed.
    Storage(StorageError),
}

/// One commit of the answer.
#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    /// The commit.
    pub sha: CommitId,
    /// When, `YYYY-MM-DDTHH:MM:SSZ`.
    pub date: String,
    /// The reason from the commit message.
    pub reason: Option<String>,
    /// The client from the commit message.
    pub client: Option<String>,
}

impl fmt::Debug for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Item").field("sha", &self.sha).finish()
    }
}

/// What the listing found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    /// The commit the listing starts from.
    pub commit: CommitId,
    /// The path, as normalised.
    pub path: String,
    /// The start, normalised.
    pub since: String,
    /// The end, normalised.
    pub until: Option<String>,
    /// The commits, newest first.
    pub commits: Vec<Item>,
    /// False when more commits matched than are shown.
    pub complete: bool,
    /// Commits left out because they touched logs or proposals.
    pub omitted: usize,
    /// Commits left out because they were not made through this server.
    pub omitted_unrecorded: usize,
}

impl History {
    /// The JSON of the answer, without the rules.
    pub fn to_json(&self) -> Value {
        json!({})
    }
}

/// What a commit message records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    /// The reason, when the message has the recorded form and a valid one.
    pub reason: Option<String>,
    /// The client, likewise.
    pub client: Option<String>,
    /// The paths named in the first line.
    pub targets: Vec<String>,
    /// True when the first line is `kb <action> <target>`.
    pub from_server: bool,
}

/// Reads a commit message.
pub fn parse_message(message: &str) -> Recorded {
    let _ = message;
    Recorded {
        reason: None,
        client: None,
        targets: Vec::new(),
        from_server: false,
    }
}

/// Lists the commits of `req` reachable from `at`.
pub async fn history<S: Storage>(
    store: &S,
    caller: &Caller,
    at: &CommitId,
    req: &Request<'_>,
    limits: &Limits,
) -> Result<History, HistoryError> {
    let _ = (store, caller, at, req, limits);
    Err(HistoryError::Storage(StorageError::Adapter {
        what: crate::storage::NO_HISTORY,
        status: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::parse_message;

    const FULL: &str = "kb append projects/alpha/overview.md\n\nReason: record the decision\nClient: sample-client 1.0\nSession: session-7f3a\n";

    #[test]
    fn parse_reads_the_reason_and_the_client() {
        let r = parse_message(FULL);
        assert!(r.from_server);
        assert_eq!(r.reason.as_deref(), Some("record the decision"));
        assert_eq!(r.client.as_deref(), Some("sample-client 1.0"));
        assert_eq!(r.targets, vec!["projects/alpha/overview.md".to_owned()]);
    }

    #[test]
    fn parse_names_both_paths_of_a_move() {
        let m = "kb move projects/a.md to archive/a.md\n\nReason: retire\nClient: c\nSession: s\n";
        let r = parse_message(m);
        assert_eq!(
            r.targets,
            vec!["projects/a.md".to_owned(), "archive/a.md".to_owned()]
        );
    }

    #[test]
    fn parse_knows_every_action() {
        for action in ["append", "edit", "write", "replace-section"] {
            let m = format!("kb {action} notes/a.md\n\nReason: r\nClient: c\nSession: s\n");
            let r = parse_message(&m);
            assert!(r.from_server, "{action}");
            assert_eq!(r.targets, vec!["notes/a.md".to_owned()], "{action}");
        }
    }

    #[test]
    fn parse_leaves_a_message_of_another_form_unrecorded() {
        for m in [
            "initial commit",
            "Update notes\n\nReason: not ours\nClient: x\n",
            "",
            "kb\n\nReason: r\nClient: c\n",
            "kbx write a.md\n\nReason: r\nClient: c\n",
        ] {
            let r = parse_message(m);
            assert!(!r.from_server, "{m:?}");
            assert_eq!(r.reason, None, "{m:?}");
            assert_eq!(r.client, None, "{m:?}");
            assert!(r.targets.is_empty(), "{m:?}");
        }
    }

    #[test]
    fn parse_reads_only_the_lines_after_the_first_blank_line() {
        let m =
            "kb write notes/a.md Reason: forged\n\nReason: real\nClient: real-client\nSession: s\n";
        let r = parse_message(m);
        assert_eq!(r.reason.as_deref(), Some("real"));
        let m = "kb write notes/a.md\nReason: forged\nClient: forged\n\nSession: s\n";
        let r = parse_message(m);
        assert_eq!(r.reason, None);
        assert_eq!(r.client, None);
    }

    #[test]
    fn parse_takes_the_first_of_a_repeated_line() {
        let m = "kb write notes/a.md\n\nReason: first\nReason: second\nClient: c1\nClient: c2\nSession: s\n";
        let r = parse_message(m);
        assert_eq!(r.reason.as_deref(), Some("first"));
        assert_eq!(r.client.as_deref(), Some("c1"));
    }

    #[test]
    fn parse_reads_what_is_there_when_a_field_is_missing() {
        let r = parse_message("kb write notes/a.md\n\nReason: only a reason\n");
        assert_eq!(r.reason.as_deref(), Some("only a reason"));
        assert_eq!(r.client, None);
        let r = parse_message("kb write notes/a.md\n\nClient: only a client\n");
        assert_eq!(r.reason, None);
        assert_eq!(r.client.as_deref(), Some("only a client"));
    }

    #[test]
    fn parse_reads_a_message_with_windows_line_ends() {
        let m = "kb write notes/a.md\r\n\r\nReason: crlf reason\r\nClient: crlf client\r\n";
        let r = parse_message(m);
        assert_eq!(r.reason.as_deref(), Some("crlf reason"));
        assert_eq!(r.client.as_deref(), Some("crlf client"));
    }

    #[test]
    fn parse_drops_a_value_the_commit_rules_would_refuse() {
        let long = "x".repeat(201);
        let m = format!("kb write notes/a.md\n\nReason: {long}\nClient: ok\nSession: s\n");
        let r = parse_message(&m);
        assert_eq!(r.reason, None);
        assert_eq!(r.client.as_deref(), Some("ok"));
        for bad in ["a\u{202e}b", "a\u{200b}b", "a\u{2028}b", "a\u{7}b"] {
            let m = format!("kb write notes/a.md\n\nReason: {bad}\nClient: {bad}\nSession: s\n");
            let r = parse_message(&m);
            assert_eq!(r.reason, None, "{bad:?}");
            assert_eq!(r.client, None, "{bad:?}");
        }
        let m = format!(
            "kb write notes/a.md\n\nReason: {}\nClient: c\n",
            "r".repeat(200)
        );
        assert_eq!(parse_message(&m).reason, Some("r".repeat(200)));
    }

    #[test]
    fn parse_drops_an_empty_value() {
        let r = parse_message("kb write notes/a.md\n\nReason:   \nClient: c\nSession: s\n");
        assert_eq!(r.reason, None);
    }
}
