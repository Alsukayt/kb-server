//! The guard suite against a real GitHub repository.
//!
//! Compiled only with the feature live-github, and only in this crate's
//! unit tests. The settings come from environment variables at run time,
//! never from a file:
//!
//! - `KB_LIVE_REPO`: `owner/repository` of a throwaway test repository
//!   that already has at least one commit on the branch;
//! - `KB_LIVE_BRANCH`: the branch to write to;
//! - `KB_LIVE_TOKEN`: a fine grained token for that repository only, with
//!   Contents read and write.
//!
//! Every test writes under its own folder `guard-suite/run-<seconds>/<test>`,
//! so the run needs `--test-threads=1` and leaves those folders behind in
//! the throwaway repository.
//!
//! Requests go through the curl program, so the crate needs no HTTP
//! library. The headers, the token among them, reach curl on its standard
//! input, never on its command line. After each write the run pauses one
//! second, to stay under GitHub's limit on content creating requests.

use crate::store::GitHubStore;
use crate::transport::{Method, Request, Response, Transport, TransportError};
use kb_core::Secret;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static CALLS: AtomicU64 = AtomicU64::new(0);

pub struct Curl {
    dir: PathBuf,
}

fn quote(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

impl Transport for Curl {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        let n = CALLS.fetch_add(1, Ordering::Relaxed);
        let headers_file = self.dir.join(format!("h{n}"));
        let out_file = self.dir.join(format!("o{n}"));
        let in_file = self.dir.join(format!("i{n}"));
        let mut config = String::new();
        for (name, value) in &request.headers {
            config.push_str(&format!("header = \"{}: {}\"\n", quote(name), quote(value)));
        }
        let mut cmd = Command::new("curl");
        cmd.args([
            "--silent",
            "--show-error",
            "--max-time",
            "60",
            "--config",
            "-",
        ])
        .args(["--request", request.method.as_str()])
        .arg("--dump-header")
        .arg(&headers_file)
        .arg("--output")
        .arg(&out_file)
        .args(["--write-out", "%{http_code}"]);
        if let Some(body) = &request.body {
            std::fs::write(&in_file, body).map_err(|_| TransportError)?;
            let mut arg = std::ffi::OsString::from("@");
            arg.push(&in_file);
            cmd.arg("--data-binary").arg(arg);
        }
        cmd.arg(request.url())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|_| TransportError)?;
        child
            .stdin
            .take()
            .ok_or(TransportError)?
            .write_all(config.as_bytes())
            .map_err(|_| TransportError)?;
        let out = child.wait_with_output().map_err(|_| TransportError)?;
        let status: u16 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .map_err(|_| TransportError)?;
        let raw_headers = std::fs::read_to_string(&headers_file).unwrap_or_default();
        let body = std::fs::read_to_string(&out_file).unwrap_or_default();
        for f in [&headers_file, &out_file, &in_file] {
            let _ = std::fs::remove_file(f);
        }
        if status == 0 {
            return Err(TransportError);
        }
        let headers = raw_headers
            .lines()
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        if request.method != Method::Get {
            std::thread::sleep(Duration::from_secs(1));
        }
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        panic!(
            "the live test needs KB_LIVE_REPO, KB_LIVE_BRANCH and KB_LIVE_TOKEN; {name} is not set"
        )
    })
}

fn run_id() -> &'static str {
    static RUN: OnceLock<String> = OnceLock::new();
    RUN.get_or_init(|| {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("run-{secs}")
    })
}

pub fn live_store() -> GitHubStore<Curl> {
    let repo = setting("KB_LIVE_REPO");
    let (owner, name) = repo
        .split_once('/')
        .expect("KB_LIVE_REPO is owner/repository");
    let dir = std::env::temp_dir().join(format!("kb-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    GitHubStore::new(
        Curl { dir },
        owner,
        name,
        &setting("KB_LIVE_BRANCH"),
        Secret::new(setting("KB_LIVE_TOKEN")),
    )
    .expect("valid live settings")
}

mod guard_suite_live {
    kb_core::guard_suite!(|test: &str| (
        super::live_store(),
        format!("guard-suite/{}/{test}", super::run_id())
    ));
}
