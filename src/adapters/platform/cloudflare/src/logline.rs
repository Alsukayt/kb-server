//! The one log line the Worker writes per request.
//!
//! It holds the method, the path without its query string, the status, the
//! time taken and the count of outbound requests. Never a query string
//! (authorization codes and states travel there), a header, a body, a token
//! or note content.

/// The most characters of a path that go into a log line.
const MAX_PATH_CHARS: usize = 200;

/// The path of `target` (a path or a full URL) with no query string and no
/// fragment, control characters replaced, cut to a fixed length.
pub fn path_only(target: &str) -> String {
    let without_origin = match target.find("://") {
        Some(i) => {
            let rest = &target[i + 3..];
            rest.find('/').map_or("/", |j| &rest[j..])
        }
        None => target,
    };
    let path = if cfg!(feature = "break_log_query") {
        without_origin
    } else {
        without_origin.split(['?', '#']).next().unwrap_or("")
    };
    path.chars()
        .take(MAX_PATH_CHARS)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// The log line for one request.
pub fn line(method: &str, target: &str, status: u16, millis: u64, subrequests: u32) -> String {
    let method: String = method
        .chars()
        .filter(char::is_ascii_alphabetic)
        .take(10)
        .collect();
    format!(
        "{method} {} {status} {millis}ms subrequests={subrequests}",
        path_only(target)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_line_has_no_query() {
        let l = line(
            "GET",
            "http://127.0.0.1:8787/callback?code=gho_secretcode&state=abc#frag",
            302,
            12,
            3,
        );
        assert_eq!(l, "GET /callback 302 12ms subrequests=3");
        assert!(!l.contains("secretcode"));
        let l = line("GET", "/authorize?client_id=x&code_challenge=y", 200, 1, 0);
        assert_eq!(l, "GET /authorize 200 1ms subrequests=0");
    }

    #[test]
    fn log_line_cuts_and_cleans_the_path() {
        let long = format!("/{}", "a".repeat(500));
        assert_eq!(path_only(&long).chars().count(), MAX_PATH_CHARS);
        assert_eq!(path_only("/a\nb"), "/a?b");
        assert_eq!(path_only("https://kb.example.test"), "/");
    }
}
