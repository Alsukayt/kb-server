//! Proposals: facts the assistant proposes and the owner accepts or
//! rejects. Built in version 0.3 slice B.

use crate::commit::CommitContext;
use crate::storage::Storage;
use crate::writes::{WriteError, WriteOutcome};

/// One proposed fact.
#[derive(Clone, Copy)]
pub struct ProposeRequest<'a> {
    /// The caller's own folder under `users/`, from the identity map.
    pub folder: &'a str,
    /// Today, `YYYY-MM-DD`, from the platform.
    pub today: &'a str,
    /// The fact.
    pub fact: &'a str,
    /// Where it came from.
    pub source: &'a str,
    /// The day it was stated, `YYYY-MM-DD`.
    pub stated: &'a str,
    /// The note it should go into.
    pub target: &'a str,
}

/// What a proposal produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposed {
    /// The write.
    pub outcome: WriteOutcome,
    /// The proposal's id.
    pub id: String,
}

/// Appends one proposal. Not built yet.
pub async fn propose<S: Storage>(
    _store: &S,
    _ctx: &CommitContext,
    _req: ProposeRequest<'_>,
) -> Result<Proposed, WriteError> {
    Err(WriteError::NotFound)
}
