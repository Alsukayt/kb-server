//! `kb-migrate <folder> --login <name> --provider github --id <number> [--dry-run]`
//! `kb-migrate <folder> [--dry-run]` on a base at schema version 1
//!
//! Migrates a flat notes base (schema version 0) to version 1 in a local
//! clone. On a base at version 1 it adds the size limits file and moves it
//! to version 2; the login options are not needed then. It never commits
//! and never pushes. After the first migration it lists the lines that still
//! name an old path and says that a second run is needed. Exit code 0 when it ran, 1 when it refused, 2 on a
//! usage error.

use kb_migrate::{Action, Options, Refusal, closing_lines, migrate, run_limits, schema_version};
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut folder: Option<PathBuf> = None;
    let (mut login, mut provider, mut id) = (None, None, None);
    let mut dry_run = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--login" => login = args.next(),
            "--provider" => provider = args.next(),
            "--id" => id = args.next(),
            _ if folder.is_none() && !a.starts_with("--") => folder = Some(PathBuf::from(a)),
            _ => return usage(),
        }
    }
    let Some(folder) = folder else {
        return usage();
    };
    let mut closing = Vec::new();
    let result = if matches!(schema_version(&folder), Ok(1)) {
        run_limits(&folder, dry_run)
    } else {
        let (Some(login), Some(provider), Some(id)) = (login, provider, id) else {
            // A base at version 2 or later needs nothing, and no options.
            if let Ok(v) = schema_version(&folder)
                && v >= 2
            {
                println!("{}", Refusal::AlreadyCurrent(v));
                return ExitCode::SUCCESS;
            }
            return usage();
        };
        let opts = Options {
            folder,
            login,
            provider,
            id,
            dry_run,
        };
        match migrate(&opts) {
            Ok(done) => {
                closing = closing_lines(&done, &opts.folder, dry_run);
                Ok(done.actions)
            }
            Err(r) => Err(r),
        }
    };
    let code = report(result, dry_run);
    for line in closing {
        println!("{line}");
    }
    code
}

fn report(result: Result<Vec<Action>, Refusal>, dry_run: bool) -> ExitCode {
    match result {
        Ok(actions) => {
            let verb = if dry_run { "would " } else { "" };
            for a in &actions {
                println!("{verb}{a}");
            }
            if dry_run {
                println!("dry run: nothing was changed");
            } else {
                println!("done. Nothing was committed. Review with git status, then commit.");
            }
            ExitCode::SUCCESS
        }
        Err(r) => {
            eprintln!("kb-migrate: {r}");
            ExitCode::from(1)
        }
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: kb-migrate <folder> --login <name> --provider github --id <number> [--dry-run]\n       kb-migrate <folder> [--dry-run]   (a base at schema version 1)"
    );
    ExitCode::from(2)
}
