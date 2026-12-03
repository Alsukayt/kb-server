//! GitHub storage adapter.
//!
//! Will implement the core's storage interface through the Git Data API:
//! read the branch, read the parent commit, create a tree, create the commit,
//! and move the branch with force set to false.

// The adapters will use the core. Keep the dependency declared from the start.
use kb_core as _;

#[cfg(test)]
mod tests {
    #[test]
    fn scaffold_runs() {
        assert_eq!(2 + 2, 4);
    }
}
