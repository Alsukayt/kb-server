//! `kb-checks <folder> [--report <file>]`
//!
//! Runs the eleven checks on a folder that is a git clone of a notes
//! repository. The report goes to standard output and, with `--report`, to
//! the file as well. A summary goes to standard error. Exit code 0 when no
//! check that fails the push has a finding, 1 when one has, 2 on a usage or
//! read error.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut folder: Option<PathBuf> = None;
    let mut report_file: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--report" {
            match args.next() {
                Some(p) => report_file = Some(PathBuf::from(p)),
                None => return usage(),
            }
        } else if folder.is_none() && !a.starts_with("--") {
            folder = Some(PathBuf::from(a));
        } else {
            return usage();
        }
    }
    let Some(folder) = folder else {
        return usage();
    };
    let report = match kb_checks::run(&folder) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kb-checks: cannot read the folder: {}", e.kind());
            return ExitCode::from(2);
        }
    };
    let text = report.render();
    print!("{text}");
    if let Some(f) = report_file
        && std::fs::write(&f, &text).is_err()
    {
        eprintln!("kb-checks: cannot write the report file");
        return ExitCode::from(2);
    }
    let (fail, warn) = report.counts();
    eprintln!("kb-checks: {fail} fail, {warn} warn");
    if report.has_failures() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: kb-checks <folder> [--report <file>]");
    ExitCode::from(2)
}
