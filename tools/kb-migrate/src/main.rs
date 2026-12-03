//! `kb-migrate <folder> --login <name> --provider github --id <number> [--dry-run]`
//!
//! Migrates a flat notes base (schema version 0) to version 1 in a local
//! clone. It never commits and never pushes. Exit code 0 when it ran, 1 when
//! it refused, 2 on a usage error.

use kb_migrate::{Options, run};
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
    let (Some(folder), Some(login), Some(provider), Some(id)) = (folder, login, provider, id)
    else {
        return usage();
    };
    let opts = Options {
        folder,
        login,
        provider,
        id,
        dry_run,
    };
    match run(&opts) {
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
        "usage: kb-migrate <folder> --login <name> --provider github --id <number> [--dry-run]"
    );
    ExitCode::from(2)
}
