//! The binary on a base that is already at schema version 2.

use std::fs;
use std::process::Command;

fn base_at_two(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kb-migrate-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(".kb")).unwrap();
    fs::write(dir.join(".kb/schema.toml"), "version = 2\n").unwrap();
    dir
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kb-migrate"))
        .arg(dir)
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn a_dry_run_on_a_base_at_schema_2_says_nothing_to_migrate_and_succeeds() {
    let dir = base_at_two("dry");
    let out = run(&dir, &["--dry-run"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("the schema version is already 2, nothing to migrate"),
        "output was: {text}"
    );
    assert!(!text.contains("usage:"), "output was: {text}");
    assert!(out.status.success(), "status was {:?}", out.status);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_run_with_login_options_says_the_same_words() {
    let dir = base_at_two("login");
    let out = run(
        &dir,
        &[
            "--login",
            "sample-user",
            "--provider",
            "github",
            "--id",
            "1",
            "--dry-run",
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("the schema version is already 2, nothing to migrate"),
        "stderr was: {err}"
    );
    let _ = fs::remove_dir_all(&dir);
}
