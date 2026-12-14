//! kb_history: the commits that touched one path or one area, between two
//! dates, with the reason and the client from each commit message.
//!
//! One path: a file or a folder, from the repository root; the empty text
//! is the whole base. since is required, until is optional. Each is
//! `YYYY-MM-DD` (a whole day) or `YYYY-MM-DDTHH:MM:SSZ` in UTC
//! ([`crate::dates`]); both ends are included.
//!
//! Cost: the storage lists commits in pages of [`PAGE`], at most [`PAGES`]
//! requests ([`Storage::history`]). On GitHub that is one subrequest per
//! page, so a listing costs at most 2 of a Worker's 50, on top of the head
//! and the rules. A range that holds [`PAGE`] times [`PAGES`] commits or
//! more is refused whole ([`Refusal::TooMany`]) and the answer says how to
//! narrow it. At most [`MAX_SHOWN`] commits are shown, newest first; when
//! more matched, `complete` is false.
//!
//! Output: the commit id, its date, and the reason and the client parsed
//! from the message ([`parse_message`]). Never a file, a diff, the first
//! line of the message or the session.
//!
//! Privacy, decided from the path asked for and from the paths a commit
//! message names in its first line (`kb <action> <path>`, written by the
//! commit function, so it names every path the commit changed):
//!
//! - Another person's `users/<folder>/personal/` is answered like a path
//!   with no history: the same answer, and the commit it is read at is
//!   checked the same way as for kb_read. The storage is not asked.
//! - A commit that names another person's personal folder is left out of
//!   every listing, silently. Nothing about it is counted.
//! - A commit that names logs/ or a proposals folder is left out unless
//!   the path asked for is inside the same kind of folder. It is counted in
//!   `omitted`.
//! - A commit that was not made through this server names no path, so
//!   nothing says it did not touch another person's personal folder.
//!   Where such a folder may lie (the whole base, `users`, another
//!   person's folder), it is left out and counted in `omitted_unrecorded`.
//!   Elsewhere it is listed with no reason and no client.
//!
//! Dot paths and paths outside the base are refused by the folder form of
//! the read rule, as kb_find does.

use crate::caller::{Caller, USERS_FOLDER};
use crate::commit::{self, ContextField};
use crate::dates;
use crate::find;
use crate::path::ReadRule;
use crate::storage::{CommitId, HistoryQuery, Storage, StorageError};
use serde_json::{Value, json};
use std::fmt;

/// The commits asked for in one request. Invented. GitHub allows 100.
pub const PAGE: usize = 100;

/// The most requests one listing makes. Invented. A range with
/// [`PAGE`] times [`PAGES`] commits or more is refused.
pub const PAGES: usize = 2;

/// The most commits one answer shows. Invented. With the reason and client
/// at most 200 bytes each, an answer stays near 25 KiB.
pub const MAX_SHOWN: usize = 50;

/// The folder of a person's proposals, under `users/<folder>/`.
pub const PROPOSALS_FOLDER: &str = "proposals";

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

/// The forms of a date, for the messages.
const DATE_FORMS: &str =
    "a date, YYYY-MM-DD (the whole day) or YYYY-MM-DDTHH:MM:SSZ in UTC, from 1970 to 9999";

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
        match self {
            Refusal::Path(rule) => write!(f, "path refused: {rule}"),
            Refusal::Since => write!(f, "since must be {DATE_FORMS}"),
            Refusal::Until => write!(f, "until must be {DATE_FORMS}"),
            Refusal::Range => f.write_str("since is after until; swap them or widen the range"),
            Refusal::TooMany => write!(
                f,
                "the range holds {} commits or more, more than one answer can read; narrow it with a later since, an earlier until, or a deeper path",
                PAGE * PAGES
            ),
        }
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

impl From<StorageError> for HistoryError {
    fn from(e: StorageError) -> Self {
        HistoryError::Storage(e)
    }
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
        f.debug_struct("Item")
            .field("sha", &self.sha)
            .field("date", &self.date)
            .finish()
    }
}

/// What the listing found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    /// The commit the listing starts from.
    pub commit: CommitId,
    /// The path, as normalised (no trailing slash).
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
        let complete = self.complete || cfg!(feature = "break_history_complete_flag");
        let commits: Vec<Value> = self
            .commits
            .iter()
            .map(|c| {
                json!({
                    "sha": c.sha.as_str(),
                    "date": c.date,
                    "reason": c.reason,
                    "client": c.client,
                })
            })
            .collect();
        let mut v = json!({
            "commit": self.commit.as_str(),
            "path": self.path,
            "since": self.since,
            "until": self.until,
            "commits": commits,
            "complete": complete,
            "omitted": self.omitted,
            "omitted_unrecorded": self.omitted_unrecorded,
        });
        if let (false, Some(m)) = (complete, v.as_object_mut()) {
            m.insert(
                "stopped".to_owned(),
                json!(format!(
                    "stopped at the cap of {MAX_SHOWN} commits: more commits matched; narrow it with a later since, an earlier until, or a deeper path"
                )),
            );
        }
        v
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

const UNRECORDED: Recorded = Recorded {
    reason: None,
    client: None,
    targets: Vec::new(),
    from_server: false,
};

/// The actions the commit function writes in the first line.
const ACTIONS: [&str; 5] = ["append", "edit", "write", "replace-section", "move"];

/// A value of the message, kept only when the commit function would have
/// accepted it: non empty after trimming, at most 200 bytes, no control,
/// separator or format character.
fn value(line: &str, field: ContextField) -> Option<String> {
    let v = line.trim();
    let ok =
        commit::check_context(field, v).is_ok() || cfg!(feature = "break_history_parse_validate");
    ok.then(|| v.to_owned())
}

/// A path as the first line names it: no space, no control character.
fn target_ok(t: &str) -> bool {
    !t.is_empty() && !t.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Reads a commit message of the form [`commit`](crate::commit) writes:
///
/// ```text
/// kb <action> <target>
///
/// Reason: <reason>
/// Client: <client>
/// Session: <session>
/// ```
///
/// Only the lines after the first blank line count, and the first line of
/// each field wins. A first line of another form, or one that names a
/// path with a space in it, leaves the message unrecorded: no reason, no
/// client, no targets.
pub fn parse_message(message: &str) -> Recorded {
    let mut lines = message.lines();
    let subject = lines.next().unwrap_or("");
    let Some(rest) = subject.strip_prefix("kb ") else {
        return UNRECORDED;
    };
    let Some((action, target)) = rest.split_once(' ') else {
        return UNRECORDED;
    };
    if !ACTIONS.contains(&action) {
        return UNRECORDED;
    }
    let targets: Vec<String> = if action == "move" {
        match target.split_once(" to ") {
            Some((from, to)) => vec![from.to_owned(), to.to_owned()],
            None => return UNRECORDED,
        }
    } else {
        vec![target.to_owned()]
    };
    if !targets.iter().all(|t| target_ok(t)) {
        return UNRECORDED;
    }
    let mut trailer: Vec<&str> = lines.by_ref().skip_while(|l| !l.is_empty()).collect();
    if cfg!(feature = "break_history_parse_trailer") {
        trailer = message.lines().collect();
    }
    let mut reason = None;
    let mut client = None;
    for line in trailer {
        if reason.is_none()
            && let Some(v) = line.strip_prefix("Reason: ")
        {
            reason = Some(value(v, ContextField::Reason));
        } else if client.is_none()
            && let Some(v) = line.strip_prefix("Client: ")
        {
            client = Some(value(v, ContextField::Client));
        }
    }
    Recorded {
        reason: reason.flatten(),
        client: client.flatten(),
        targets,
        from_server: true,
    }
}

fn segments(path: &str) -> Vec<&str> {
    path.split('/').collect()
}

/// True when the first folder of `path` is the logs folder, in any letter
/// case.
fn in_logs(path: &str) -> bool {
    if cfg!(feature = "break_history_logs_case") {
        return path.split('/').next() == Some(crate::path::LOGS_FOLDER);
    }
    find::is_logs_top(path)
}

/// True when `path` is inside `users/<folder>/proposals`, in any letter
/// case, or is that folder.
fn in_proposals(path: &str) -> bool {
    let s = segments(path);
    s.len() >= 3
        && s[0].eq_ignore_ascii_case(USERS_FOLDER)
        && s[2].eq_ignore_ascii_case(PROPOSALS_FOLDER)
}

/// True when a listing of `path` may hold a commit that touched another
/// person's personal folder: the whole base, `users`, or another person's
/// folder.
fn may_hold_other_personal(caller: &Caller, path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    let s = segments(path);
    if !s[0].eq_ignore_ascii_case(USERS_FOLDER) {
        return false;
    }
    match s.len() {
        1 => true,
        2 => s[1] != caller.folder(),
        _ => false,
    }
}

/// Lists the commits of `req` reachable from `at`. See the module
/// documentation for the rules.
pub async fn history<S: Storage>(
    store: &S,
    caller: &Caller,
    at: &CommitId,
    req: &Request<'_>,
    limits: &Limits,
) -> Result<History, HistoryError> {
    let path = match find::check_area(req.path) {
        Ok(p) => p,
        Err(find::FindRefusal::Area(rule)) if !cfg!(feature = "break_history_path_rule") => {
            return Err(HistoryError::Refused(Refusal::Path(rule)));
        }
        Err(_) => req.path.to_owned(),
    };
    let since = dates::normalise_since(req.since);
    let since = match since {
        Some(s) => s,
        None if cfg!(feature = "break_history_dates") => req.since.to_owned(),
        None => return Err(HistoryError::Refused(Refusal::Since)),
    };
    let until = match req.until.map(dates::normalise_until) {
        None => None,
        Some(Some(u)) => Some(u),
        Some(None) if cfg!(feature = "break_history_dates") => req.until.map(str::to_owned),
        Some(None) => return Err(HistoryError::Refused(Refusal::Until)),
    };
    if until.as_deref().is_some_and(|u| since.as_str() > u)
        && !cfg!(feature = "break_history_range")
    {
        return Err(HistoryError::Refused(Refusal::Range));
    }
    let mut out = History {
        commit: at.clone(),
        path: path.clone(),
        since: since.clone(),
        until: until.clone(),
        commits: Vec::new(),
        complete: true,
        omitted: 0,
        omitted_unrecorded: 0,
    };
    let private = !path.is_empty()
        && !caller.may_read(&format!("{path}/x.md"))
        && !cfg!(feature = "break_history_private");
    if private {
        // The answer of a path with no history, after the same check of the
        // commit that kb_read makes. The storage is not asked for commits.
        if cfg!(feature = "break_history_private_commit") {
            return Ok(out);
        }
        return match store.list(at, "").await {
            Ok(_) => Ok(out),
            Err(StorageError::NotFound) => Err(HistoryError::CommitNotFound),
            Err(e) => Err(e.into()),
        };
    }
    let query = HistoryQuery {
        path: &path,
        since: Some(&since),
        until: until.as_deref(),
        per_page: limits.per_page,
        max_pages: limits.max_pages,
    };
    let listed = match store.history(at, &query).await {
        Ok(l) => l,
        Err(StorageError::NotFound) => return Err(HistoryError::CommitNotFound),
        Err(StorageError::OverBudget) if !cfg!(feature = "break_history_budget") => {
            return Err(HistoryError::Refused(Refusal::TooMany));
        }
        Err(e) => return Err(e.into()),
    };
    let asked_logs = in_logs(&path);
    let asked_proposals = in_proposals(&path);
    let wide = may_hold_other_personal(caller, &path);
    let mut kept = Vec::new();
    for c in listed {
        let rec = parse_message(&c.message);
        if !rec.from_server {
            if wide && !cfg!(feature = "break_history_unrecorded") {
                out.omitted_unrecorded += 1;
                continue;
            }
        } else {
            if rec.targets.iter().any(|t| !caller.may_read(t))
                && !cfg!(feature = "break_history_other_personal")
            {
                continue;
            }
            let logs = rec.targets.iter().any(|t| in_logs(t)) && !asked_logs;
            let proposals = rec.targets.iter().any(|t| in_proposals(t)) && !asked_proposals;
            if (logs && !cfg!(feature = "break_history_logs"))
                || (proposals && !cfg!(feature = "break_history_proposals"))
            {
                out.omitted += 1;
                continue;
            }
        }
        // A commit made by hand can copy the first line of a recorded
        // message. In a listing that is not wide, the reason and the client
        // are shown only when a path of that line is the path asked for or
        // is inside it.
        let named = rec.targets.iter().any(|t| {
            t == &path
                || t.strip_prefix(path.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        });
        let hide = rec.from_server
            && !wide
            && !named
            && !cfg!(feature = "break_history_subject_path");
        let (reason, client) = if hide {
            (None, None)
        } else {
            (rec.reason, rec.client)
        };
        kept.push(Item {
            sha: c.id,
            date: c.date,
            reason,
            client,
        });
    }
    if kept.len() > limits.max_shown && !cfg!(feature = "break_history_cap") {
        kept.truncate(limits.max_shown);
        out.complete = false;
    }
    out.commits = kept;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{in_logs, in_proposals, may_hold_other_personal, parse_message};
    use crate::caller::{Caller, Scope};

    #[test]
    fn logs_and_proposals_match_in_any_letter_case() {
        for p in ["logs", "Logs/runs/x.md", "LOGS/a/b.md"] {
            assert!(in_logs(p), "{p}");
        }
        for p in ["", "projects/logs/x.md", "logsx/a.md", "users/a/logs"] {
            assert!(!in_logs(p), "{p}");
        }
        for p in [
            "users/a/proposals",
            "Users/a/Proposals/2026-12.md",
            "USERS/b/PROPOSALS/x.md",
        ] {
            assert!(in_proposals(p), "{p}");
        }
        for p in ["", "users", "users/a", "users/a/personal", "proposals/x.md"] {
            assert!(!in_proposals(p), "{p}");
        }
    }

    #[test]
    fn only_wide_paths_may_hold_another_persons_personal_folder() {
        let c = Caller::new("sample-user", Scope::Read, "c", "s").expect("caller");
        for p in ["", "users", "Users", "users/other-user"] {
            assert!(may_hold_other_personal(&c, p), "{p}");
        }
        for p in [
            "users/sample-user",
            "projects",
            "users/other-user/profile.md",
            "users/other-user/notes",
            "logs",
        ] {
            assert!(!may_hold_other_personal(&c, p), "{p}");
        }
    }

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
        let m = "kb write notes/a.md\n\nReason: real\nClient: real-client\nSession: s\n\nReason: later\n";
        let r = parse_message(m);
        assert_eq!(r.reason.as_deref(), Some("real"));
        let m =
            "kb write notes/a.md Reason: forged\n\nReason: real\nClient: real-client\nSession: s\n";
        let r = parse_message(m);
        assert!(!r.from_server, "a path with a space is not a path of ours");
        assert_eq!(r.reason, None);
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
