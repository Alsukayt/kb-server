//! Refuses a build with a break_ feature unless the guard removal script
//! asked for it, and passes the build marker to the code.

fn main() {
    println!("cargo::rerun-if-env-changed=KB_GUARD_REMOVAL");
    println!("cargo::rerun-if-env-changed=KB_BUILD_COMMIT");
    let broken: Vec<String> = std::env::vars()
        .map(|(k, _)| k)
        .filter(|k| k.starts_with("CARGO_FEATURE_BREAK_"))
        .collect();
    let allowed = std::env::var("KB_GUARD_REMOVAL").is_ok_and(|v| v == "1");
    if !broken.is_empty() && !allowed {
        panic!(
            "a break_ feature removes a guard ({}). Only scripts/remove-worker-guards.ps1 builds one, with KB_GUARD_REMOVAL=1.",
            broken.join(", ")
        );
    }
    let commit = std::env::var("KB_BUILD_COMMIT").unwrap_or_else(|_| "unknown".to_owned());
    let commit: String = commit
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(40)
        .collect();
    let marker = if broken.is_empty() {
        format!(
            "{} {commit}",
            std::env::var("CARGO_PKG_VERSION").unwrap_or_default()
        )
    } else {
        format!("GUARD REMOVED {commit}")
    };
    println!("cargo::rustc-env=KB_BUILD_MARKER={marker}");
}
