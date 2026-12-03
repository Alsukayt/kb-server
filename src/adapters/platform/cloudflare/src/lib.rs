//! Cloudflare Workers platform adapter.
//!
//! Will receive HTTP requests, read secrets, and provide the key value store
//! for login grants. It is the only crate that may depend on the Workers
//! libraries.

// The adapters will use the core. Keep the dependency declared from the start.
use kb_core as _;

#[cfg(test)]
mod tests {
    #[test]
    fn scaffold_runs() {
        assert_eq!(2 + 2, 4);
    }
}
