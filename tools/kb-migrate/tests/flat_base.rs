//! The binary on a flat base: what the person reads after the first run.

use std::fs;
use std::process::Command;

#[test]
fn the_first_run_prints_the_old_paths_and_the_second_run() {
    let dir = std::env::temp_dir().join(format!("kb-migrate-flat-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("README.md"), "# Router\n\n- Tools: stack.md\n").unwrap();
    fs::write(dir.join("stack.md"), "# Stack\n").unwrap();
    let run = |extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kb-migrate"))
            .arg(&dir)
            .args(["--login", "sample-user", "--provider", "github"])
            .args(["--id", "1000001"])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for text in [run(&["--dry-run"]), run(&[])] {
        assert!(text.contains("README.md line 3: stack.md"), "{text}");
        assert!(text.contains("second run"), "{text}");
    }
    // The second run moves the base to version 2 and asks for no third.
    let text = run(&[]);
    assert!(text.contains("create .kb/limits.toml"), "{text}");
    assert!(!text.contains("second run"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}
