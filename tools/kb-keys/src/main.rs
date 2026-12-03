//! `kb-keys new`
//! `kb-keys digest` (reads the key from standard input)
//! `kb-keys rotate <folder> [--no-commit]` (reads KB_OLD_MASTER_KEY and
//! KB_NEW_MASTER_KEY from the environment)
//!
//! Keys are never taken as arguments, so they do not land in the shell
//! history or the list of running processes. Exit code 0 when it ran, 1
//! when it refused, 2 on a usage error. It never pushes.

use kb_keys::{RotateOptions, digest, new_key, os_cipher, parse_key, rotate};
use std::io::Read as _;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let cipher = os_cipher();
    match args.as_slice() {
        ["new"] => match new_key(&cipher) {
            Ok(k) => {
                println!("{}", k.to_text());
                eprintln!(
                    "This is a new master key. Store it in your password manager now, then set it as the secret KB_MASTER_KEY. Then confirm the backup: run kb-keys digest, paste the key from the password manager, and set the result as KB_MASTER_KEY_BACKUP_SHA256. Without this key the encrypted notes cannot be read again."
                );
                ExitCode::SUCCESS
            }
            Err(e) => fail(&e),
        },
        ["digest"] => {
            let mut text = String::new();
            if std::io::stdin().read_to_string(&mut text).is_err() {
                eprintln!("kb-keys: could not read the key from standard input");
                return ExitCode::from(1);
            }
            match digest(&cipher, &text) {
                Ok(d) => {
                    println!("{d}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(&e),
            }
        }
        ["rotate", folder, rest @ ..] if rest.iter().all(|a| *a == "--no-commit") => {
            let read = |name: &'static str| {
                let v = std::env::var(name).unwrap_or_default();
                parse_key(&v, name)
            };
            let (old, new) = match (read("KB_OLD_MASTER_KEY"), read("KB_NEW_MASTER_KEY")) {
                (Ok(o), Ok(n)) => (o, n),
                (Err(e), _) | (_, Err(e)) => return fail(&e),
            };
            let opts = RotateOptions {
                folder: PathBuf::from(folder),
                old,
                new,
                commit: rest.is_empty(),
                git_config: Vec::new(),
            };
            match rotate(&cipher, &opts) {
                Ok(r) => {
                    for p in &r.changed {
                        println!("rewrapped {p}");
                    }
                    for p in &r.already_new {
                        println!("already on the new key {p}");
                    }
                    for p in &r.empty {
                        println!("no key yet {p}");
                    }
                    if r.committed {
                        println!(
                            "committed in one commit. Push it, then set KB_MASTER_KEY and KB_MASTER_KEY_BACKUP_SHA256 for the new key."
                        );
                    } else if !r.changed.is_empty() {
                        println!(
                            "not committed. Commit every changed .sensitive file in one commit."
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(&e),
            }
        }
        _ => {
            eprintln!(
                "usage: kb-keys new | kb-keys digest | kb-keys rotate <folder> [--no-commit]"
            );
            ExitCode::from(2)
        }
    }
}

fn fail(e: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("kb-keys: {e}");
    ExitCode::from(1)
}
