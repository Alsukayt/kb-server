//! GitHub storage adapter.
//!
//! [`GitHubStore`] implements kb-core's storage interface for one branch of
//! one repository through the Git Data API: read the branch, read the
//! parent commit, create a tree, create the commit, and move the branch
//! with force set to false. See the module [`store`] for the order of the
//! requests, the checks, and the one known limit.
//!
//! The crate sends nothing itself. Requests go through the [`Transport`]
//! trait, which the platform adapter implements with its own fetch. So this
//! crate has no HTTP library and builds for wasm32 and for the host.

// A break_ feature removes a guard. It compiles only in this crate's own
// unit tests (`cargo test -p kb-storage-github --lib --features <feature>`),
// never in a build, as in kb-core.
#[cfg(all(feature = "guard-removal", not(test)))]
compile_error!(
    "a break_ feature removes a guard. It compiles only under cargo test --lib, for the guard removal harness only, never in a build."
);

// The live test runs only in this crate's own unit tests.
#[cfg(all(feature = "live-github", not(test)))]
compile_error!("live-github is for cargo test --lib only.");

// The live suite never runs with a guard removed: cargo test --all-features
// with the live settings in the environment would otherwise run it against
// a real repository with every guard off.
#[cfg(all(feature = "live-github", feature = "guard-removal"))]
compile_error!(
    "live-github and guard-removal are never on together: the live suite must not run against a real repository with a guard removed."
);

mod archive;
mod base64;
pub mod store;
pub mod transport;

pub use store::{API_VERSION, ConfigError, GitHubStore, MAX_FILE_BYTES, USER_AGENT};
pub use transport::{
    API_BASE, CappedBody, DOWNLOAD_BASE, Download, Downloaded, Method, OverCap, Request, Response,
    Transport, TransportError, download_headers,
};

#[cfg(test)]
mod archive_tests;
#[cfg(test)]
mod curl;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod sim;
#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "live-github"))]
mod live;
