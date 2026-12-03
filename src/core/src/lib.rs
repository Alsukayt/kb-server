//! Platform independent core of the knowledge base template.
//!
//! Routing, rules injection, the seven tools, the write guards and the login
//! logic will live here. This crate never depends on a platform or provider
//! library. `scripts/check.ps1` fails if one appears in its dependency tree.

#[cfg(test)]
mod tests {
    #[test]
    fn scaffold_runs() {
        assert_eq!(2 + 2, 4);
    }
}
