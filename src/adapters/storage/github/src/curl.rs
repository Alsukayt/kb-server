//! The transport of the live suite: requests go through the curl program,
//! so the crate needs no HTTP library.
//!
//! Compiled in every test build of this crate, not only with live-github,
//! so that its handling of temporary files is tested without a network:
//! a test names a program that does not exist, and nothing is sent.
//!
//! The headers, the token among them, reach curl on its standard input,
//! never on its command line. A request body goes through a file in the
//! transport's own temporary folder. The files of a request are removed
//! when it ends, whichever way it ends, and the folder when the transport
//! is dropped. After each write the transport pauses one second, to stay
//! under GitHub's limit on content creating requests.

use crate::transport::{Method, Request, Response, Transport, TransportError};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static CALLS: AtomicU64 = AtomicU64::new(0);
static FOLDERS: AtomicU64 = AtomicU64::new(0);

pub struct Curl {
    dir: PathBuf,
    program: &'static str,
}

fn quote(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

impl Curl {
    /// A transport running curl, with a new temporary folder of its own.
    #[cfg_attr(not(feature = "live-github"), allow(dead_code))]
    pub fn new() -> std::io::Result<Self> {
        Self::with_program("curl")
    }

    /// A transport running `program` in place of curl.
    pub fn with_program(program: &'static str) -> std::io::Result<Self> {
        let n = FOLDERS.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kb-live-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir, program })
    }

    /// The temporary folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Curl {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The files of one request. They are removed when it goes out of scope,
/// so no early return leaves a request body behind.
struct Scratch([PathBuf; 3]);

impl Drop for Scratch {
    fn drop(&mut self) {
        for f in &self.0 {
            let _ = std::fs::remove_file(f);
        }
    }
}

impl Transport for Curl {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        let n = CALLS.fetch_add(1, Ordering::Relaxed);
        let scratch = Scratch([
            self.dir.join(format!("h{n}")),
            self.dir.join(format!("o{n}")),
            self.dir.join(format!("i{n}")),
        ]);
        let [headers_file, out_file, in_file] = &scratch.0;
        let mut config = String::new();
        for (name, value) in &request.headers {
            config.push_str(&format!("header = \"{}: {}\"\n", quote(name), quote(value)));
        }
        let mut cmd = Command::new(self.program);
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
        .arg(headers_file)
        .arg("--output")
        .arg(out_file)
        .args(["--write-out", "%{http_code}"]);
        if let Some(body) = &request.body {
            std::fs::write(in_file, body).map_err(|_| TransportError)?;
            let mut arg = std::ffi::OsString::from("@");
            arg.push(in_file);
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
        let raw_headers = std::fs::read_to_string(headers_file).unwrap_or_default();
        let body = std::fs::read_to_string(out_file).unwrap_or_default();
        drop(scratch);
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

#[cfg(test)]
mod tests {
    use super::Curl;
    use crate::transport::{Method, Request, Transport, TransportError};
    use kb_core::guard_suite::block_on;

    /// A request that fails, here because the program cannot start, leaves
    /// no file behind, and the folder goes when the transport does. No
    /// request leaves the machine: the program does not exist.
    #[test]
    fn curl_leaves_no_files_behind() {
        let curl = Curl::with_program("kb-template-no-such-program-7f3a").expect("a folder");
        let dir = curl.dir().to_path_buf();
        let request = Request {
            method: Method::Post,
            path: "/repos/o/r/git/trees".to_owned(),
            headers: vec![("Authorization".to_owned(), "Bearer t0k".to_owned())],
            body: Some("note text 5c1e\n".to_owned()),
        };
        assert_eq!(block_on(curl.send(request)), Err(TransportError));
        let left: Vec<_> = std::fs::read_dir(&dir)
            .expect("the folder")
            .map(|e| e.expect("an entry").file_name())
            .collect();
        assert!(left.is_empty(), "{left:?}");
        drop(curl);
        assert!(!dir.exists(), "{}", dir.display());
    }
}
