//! The eleven checks that run on a notes repository.
//!
//! The checks read a local folder that is a git clone of the notes. They
//! write one line per finding (see [`report`]) and the run fails only when a
//! check that fails the push has a finding. The rules are listed in
//! checks/README.md. This crate is not the core: it may use ordinary
//! crates, and it never opens a network connection.

// A break_ feature removes a guard of a check. It compiles only in this
// crate's own unit tests (`cargo test -p kb-checks --lib --features <f>`).
#[cfg(all(feature = "guard-removal", not(test)))]
compile_error!(
    "a break_ feature removes a guard. It compiles only under cargo test --lib, for the guard removal harness only, never in a build."
);

mod content;
mod entities;
mod links;
mod meta;
mod names;
mod notes;
pub mod report;
mod sizes;
#[cfg(test)]
mod tests;

use std::io;
use std::path::Path;

pub use notes::{SENSITIVE_MARKER, looks_encrypted};
pub use report::{Finding, Level, Report};

/// Runs the eleven checks on the notes in `root` and returns the report.
pub fn run(root: &Path) -> io::Result<Report> {
    let notes = notes::Notes::load(root)?;
    let mut report = Report::default();
    links::check_router_paths(&notes, &mut report);
    links::check_router_plain_text(root, &notes, &mut report);
    links::check_unnamed_notes(&notes, &mut report);
    links::check_router_lines(&notes, &mut report);
    meta::check_updated_date(root, &notes, &mut report);
    meta::check_frontmatter(&notes, &mut report);
    links::check_personal_links(&notes, &mut report);
    content::check_secrets(root, &mut report)?;
    content::check_personal_data(&notes, &mut report);
    content::check_encrypted_folders(&notes, &mut report);
    content::check_instructions(&notes, &mut report);
    let limits = sizes::read_limits(root, &mut report);
    sizes::check_sizes(root, &notes, &limits, &mut report);
    names::check_names(&notes, &limits, &mut report);
    entities::check_entities(&notes, &mut report);
    report.sort();
    Ok(report)
}
