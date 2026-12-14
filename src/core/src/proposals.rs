//! Proposals: facts the assistant proposes, which the owner accepts or
//! rejects. Version 0.3 slice B.
//!
//! A proposal is appended to the caller's own month file,
//! `users/<login>/proposals/YYYY-MM.md`. The folder comes from the caller,
//! resolved by the platform through the identity map; the month comes from
//! the platform's clock. Neither is ever a path from the client.
//!
//! The file starts as [`new_proposals_file`] and each proposal adds one
//! entry at its end:
//!
//! ```text
//! - id: p-0123456789ab
//!   status: proposed
//!   stated: 2026-12-13
//!   proposed: 2026-12-14
//!   target: projects/alpha/decisions.md
//!   client: <client>
//!   source: <one line>
//!   fact:
//!     <each line of the fact, indented by four spaces>
//! ```
//!
//! The id is `p-` and twelve hex digits of the git blob sha of the head
//! commit and every field, so it is fixed once written and two proposals
//! never share one. The owner's procedure accepts a proposal by writing the
//! fact into the target note with the normal tools and then changing the
//! status line to `status: accepted <commit>`, or rejects it with
//! `status: rejected`, both through kb_edit. kb_edit in a proposals file
//! changes nothing else, so an entry is never deleted.
//!
//! Proposals are not notes: kb_router never reads them, kb_find skips a
//! proposals folder unless the area asked for is one, and kb-checks does not
//! ask a router to name them. They hold to the log size limits.
//!
//! Guards, in order: the folder, the dates, the target, the source, the
//! fact (carriage return, empty, heading line, a line that is only Now),
//! then at the head: carriage return in the file, the size limit, and the
//! one commit function.

use crate::commit::{self, Action, CommitContext};
use crate::path::{self, NotePath};
use crate::storage::{BlobSha, Change, Storage};
use crate::writes::{self, CrIn, WriteError, WriteOutcome};
use std::fmt;

/// The heading every proposals file holds. Entries go at its end.
pub const PROPOSALS_HEADING: &str = "## Entries";

/// The longest source accepted, in bytes, after trimming.
pub const MAX_SOURCE_BYTES: usize = 300;

/// The content of a new proposals month file.
pub fn new_proposals_file() -> String {
    format!("# Proposals\n\n{PROPOSALS_HEADING}\n")
}

/// One proposed fact. Its `Debug` output shows the folder, the dates and
/// the target, and only the lengths of the fact and the source.
#[derive(Clone, Copy)]
pub struct ProposeRequest<'a> {
    /// The caller's own folder under `users/`, from the identity map.
    pub folder: &'a str,
    /// Today, `YYYY-MM-DD` in UTC, from the platform's clock. The month
    /// names the file.
    pub today: &'a str,
    /// The fact, with LF line endings.
    pub fact: &'a str,
    /// Where it came from: the conversation or the file, in one line.
    pub source: &'a str,
    /// The day the fact was stated, `YYYY-MM-DD`, not after today.
    pub stated: &'a str,
    /// The note it should go into.
    pub target: &'a str,
}

impl fmt::Debug for ProposeRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("ProposeRequest");
        d.field("folder", &self.folder)
            .field("today", &self.today)
            .field("stated", &self.stated)
            .field("target", &self.target);
        if cfg!(feature = "break_debug_redaction") {
            d.field("fact", &self.fact).field("source", &self.source);
        } else {
            d.field("fact", &format_args!("{} bytes", self.fact.len()))
                .field("source", &format_args!("{} bytes", self.source.len()));
        }
        d.finish()
    }
}

/// What a proposal produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposed {
    /// The write: the commit, the proposals file and its new blob sha.
    pub outcome: WriteOutcome,
    /// The proposal's id.
    pub id: String,
}

/// True when `day` is `YYYY-MM-DD` with a month from 01 to 12 and a day
/// from 01 to the last day of that month.
pub fn is_day(day: &str) -> bool {
    let b = day.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !digits(0..4) {
        return false;
    }
    if !digits(5..7) || !digits(8..10) {
        return false;
    }
    let num = |r: std::ops::Range<usize>| -> u32 { day[r].parse().unwrap_or(0) };
    let (year, month, d) = (num(0..4), num(5..7), num(8..10));
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=last).contains(&d)
}

/// True when `line` would become a heading: an ATX heading, or a setext
/// underline (only `=` or only `-`, with spaces around).
fn makes_heading(line: &str) -> bool {
    if writes::is_atx_heading(line) {
        return true;
    }
    if cfg!(feature = "break_proposal_setext") {
        return false;
    }
    let t = line.trim();
    !t.is_empty() && (t.bytes().all(|c| c == b'=') || t.bytes().all(|c| c == b'-'))
}

fn check_folder(folder: &str) -> Result<NotePath, WriteError> {
    let file = path::proposals_file(folder, "0000-01-01");
    let one = !folder.is_empty() && !folder.contains('/');
    let parsed = NotePath::parse(&file).ok().filter(|p| !p.is_in_archive());
    match parsed {
        Some(p) if one => Ok(p),
        _ if cfg!(feature = "break_proposal_folder") => Ok(NotePath::unchecked(&file)),
        _ => Err(WriteError::ProposalFolder),
    }
}

fn check_dates(today: &str, stated: &str) -> Result<(), WriteError> {
    if cfg!(feature = "break_proposal_dates") {
        return Ok(());
    }
    if !is_day(today) || !is_day(stated) || stated > today {
        return Err(WriteError::ProposalDate);
    }
    Ok(())
}

fn check_target(target: &str) -> Result<(), WriteError> {
    if cfg!(feature = "break_proposal_target") {
        return Ok(());
    }
    match NotePath::parse(target) {
        Ok(p) if !p.is_in_archive() && !p.is_in_logs() && !p.is_in_proposals() => Ok(()),
        _ => Err(WriteError::ProposalTarget),
    }
}

fn check_source(source: &str) -> Result<&str, WriteError> {
    let s = source.trim();
    let plain = !source
        .chars()
        .any(|c| c.is_control() || commit::is_separator(c) || commit::is_format(c));
    let fits = !s.is_empty() && s.len() <= MAX_SOURCE_BYTES;
    if (plain && fits) || cfg!(feature = "break_proposal_source") {
        Ok(s)
    } else {
        Err(WriteError::ProposalSource)
    }
}

fn check_fact(fact: &str) -> Result<&str, WriteError> {
    writes::refuse_cr(fact, CrIn::Text, cfg!(feature = "break_proposal_crlf"))?;
    let odd =
        |c: char| (c.is_control() && c != '\n') || commit::is_separator(c) || commit::is_format(c);
    if fact.chars().any(odd) && !cfg!(feature = "break_proposal_fact_chars") {
        return Err(WriteError::ProposalFactCharacter);
    }
    let fact = fact.trim_end();
    let fact = fact.trim_start_matches(['\n', ' ']);
    if fact.trim().is_empty() && !cfg!(feature = "break_proposal_empty") {
        return Err(WriteError::EmptyText);
    }
    if fact.split('\n').any(makes_heading) && !cfg!(feature = "break_proposal_heading") {
        return Err(WriteError::ProposalHeadingInText);
    }
    let now = |l: &str| l.trim().eq_ignore_ascii_case(writes::NOW);
    if fact.split('\n').any(now) && !cfg!(feature = "break_proposal_now") {
        return Err(WriteError::ProposalNow);
    }
    Ok(fact)
}

/// Appends one proposal to the caller's month file, creating the file
/// when it is missing, and commits through the one commit function.
pub async fn propose<S: Storage>(
    store: &S,
    ctx: &CommitContext,
    req: ProposeRequest<'_>,
) -> Result<Proposed, WriteError> {
    check_folder(req.folder)?;
    check_dates(req.today, req.stated)?;
    let file_path = path::proposals_file(req.folder, req.today);
    let file_path = writes::note_path(&file_path, cfg!(feature = "break_proposal_folder"))?;
    check_target(req.target)?;
    let source = check_source(req.source)?;
    let fact = check_fact(req.fact)?;

    let head = store.head().await?;
    let old = store.read(&head, file_path.as_str()).await?;
    let file = match &old {
        Some(f) => f.content.clone(),
        None => new_proposals_file(),
    };
    writes::refuse_cr(
        &file,
        CrIn::File,
        cfg!(feature = "break_proposal_crlf_file"),
    )?;

    let client = ctx.client.trim();
    let seed = format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        head.as_str(),
        req.folder,
        req.today,
        req.stated,
        req.target,
        client,
        ctx.session.trim(),
        source,
        fact
    );
    let id = format!("p-{}", &BlobSha::of(&seed).as_str()[..12]);
    let mut entry = format!(
        "- id: {id}\n{}\n  stated: {}\n  proposed: {}\n  target: {}\n  client: {client}\n  source: {source}\n  fact:\n",
        writes::STATUS_PROPOSED,
        req.stated,
        req.today,
        req.target
    );
    for line in fact.split('\n') {
        if line.trim().is_empty() {
            entry.push('\n');
        } else {
            entry.push_str("    ");
            entry.push_str(line);
            entry.push('\n');
        }
    }
    let mut content = file.clone();
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push('\n');
    content.push_str(&entry);

    writes::refuse_too_large(
        store,
        &head,
        &file_path,
        old.as_ref().map(|f| f.content.len()),
        content.len(),
        cfg!(feature = "break_proposal_size"),
    )
    .await?;

    let sha = BlobSha::of(&content);
    let changes = vec![Change::Put {
        path: file_path.as_str().to_owned(),
        content,
    }];
    let commit = commit::commit(
        store,
        &head,
        Action::Propose(file_path.as_str()),
        changes,
        ctx,
    )
    .await?;
    Ok(Proposed {
        outcome: WriteOutcome {
            commit,
            path: file_path.as_str().to_owned(),
            sha,
        },
        id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_real_days() {
        for d in ["2026-12-14", "2024-02-29", "2000-02-29", "2026-01-31"] {
            assert!(is_day(d), "{d}");
        }
        for d in [
            "2026-02-29",
            "1900-02-29",
            "2026-04-31",
            "2026-00-10",
            "2026-13-01",
            "2026-12-00",
            "2026-12-1",
            "2026/12/14",
            "",
            "２０２6-12-14",
        ] {
            assert!(!is_day(d), "{d}");
        }
    }

    #[test]
    fn proposals_paths() {
        assert_eq!(
            path::proposals_file("sample-user", "2026-12-14"),
            "users/sample-user/proposals/2026-12.md"
        );
        assert!(path::is_proposals_path("users/a/proposals/2026-12.md"));
        assert!(path::is_proposals_path("Users/a/PROPOSALS/x/y.md"));
        assert!(!path::is_proposals_path("users/a/proposals.md"));
        assert!(!path::is_proposals_path("projects/a/proposals/x.md"));
    }
}
