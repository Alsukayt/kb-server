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

/// Where a scheduled search sync failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Reading notes or blobs from storage.
    Read,
    /// A Workers AI embedding call.
    Embed,
    /// A Vectorize upsert.
    Upsert,
    /// A Vectorize deleteByIds.
    Delete,
    /// Loading the index state.
    StateLoad,
    /// Saving the index state.
    StateSave,
}

/// The class of an error: the error name, cut to ASCII letters and digits,
/// and a code made only of the first run of three to six digits in the
/// message, `0` when there is none. No other character of the message is
/// ever kept: it may echo note text.
pub fn error_class(name: &str, message: &str) -> String {
    let name: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(24)
        .collect();
    let name = if name.is_empty() { "Unknown".to_owned() } else { name };
    if cfg!(feature = "break_log_error_text") {
        return format!("{name}-{message}");
    }
    let code = message
        .split(|c: char| !c.is_ascii_digit())
        .find(|run| (3..=6).contains(&run.len()))
        .unwrap_or("0");
    format!("{name}-{code}")
}

/// The class of a storage error. Stub, replaced in the next commit.
pub fn storage_class(e: &kb_core::storage::StorageError) -> String {
    error_class("Storage", &format!("{e:?}"))
}

/// The failure of one sync run. Stub, replaced in the next commit.
#[derive(Debug, Default)]
pub struct SyncFail {
    field: Option<String>,
}

impl SyncFail {
    /// Starts a sync run.
    pub fn begin(&mut self) {
        self.field = None;
    }
    /// Records a failed call.
    pub fn record(&mut self, stage: Stage, items: usize, bytes: usize, class: &str) {
        if self.field.is_none() {
            self.field = Some(fail_field(stage, items, bytes, class));
        }
    }
    /// Ends the sync run and returns its field.
    pub fn finish(&mut self) -> Option<String> {
        self.field.take()
    }
}

/// The `fail=` field of a failed sync: stage, item count, byte count and
/// error class, comma separated, no spaces.
pub fn fail_field(stage: Stage, items: usize, bytes: usize, class: &str) -> String {
    let stage = match stage {
        Stage::Read => "read",
        Stage::Embed => "embed",
        Stage::Upsert => "upsert",
        Stage::Delete => "delete",
        Stage::StateLoad => "state_load",
        Stage::StateSave => "state_save",
    };
    format!("fail={stage},items={items},bytes={bytes},class={class}")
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

    #[test]
    fn error_class_keeps_only_marked_codes() {
        assert_eq!(
            error_class("InferenceUpstreamError", "AiError: 3006: input too long"),
            "InferenceUpstreamError-3006"
        );
        assert_eq!(
            error_class("Error", "AiGatewayError: 3040: busy"),
            "Error-3040"
        );
        assert_eq!(error_class("Error", "no digits here"), "Error-0");
        assert_eq!(error_class("", "VECTOR_UPSERT_ERROR (code = 40007)"), "Other-40007");
        assert_eq!(error_class("Error", "failed, code: 50001 retry"), "Error-50001");
        assert_eq!(error_class("TypeError", "12"), "TypeError-0");
    }

    #[test]
    fn error_class_drops_note_text() {
        let note = "meeting with Dana about the secret budget 2027 plan";
        let c = error_class("Error", &format!("bad input: {note} code 4006"));
        assert_eq!(c, "Error-0");
        for w in ["meeting", "Dana", "secret", "budget", "plan", "bad", "input", "2027"] {
            assert!(!c.contains(w), "{c}");
        }
        let long = "x".repeat(100);
        assert!(error_class(&long, "").len() <= 32);
    }

    #[test]
    fn error_class_takes_no_unmarked_digits() {
        for m in [
            "1234567890 code 4006",
            "call 0551234567 about 2027",
            "the 2027 budget AiError: 9999: no",
            "amount 45000 code = 999999",
            "code = 70001",
            "code = 400",
            "xcode = 40007",
            "AiError: 30060: x",
            "AiError 3006 x",
        ] {
            assert_eq!(error_class("Error", m), "Error-0", "{m}");
        }
        assert_eq!(
            error_class("Error", "note 2027 phone 0551234567 AiError: 3007: late"),
            "Error-3007"
        );
        assert_eq!(
            error_class("Error", "1234567890 then (code = 40007)"),
            "Error-40007"
        );
    }

    #[test]
    fn error_class_names_from_a_fixed_list() {
        assert_eq!(error_class("Type Error!<x>", ""), "Other-0");
        assert_eq!(error_class("Dana2027", ""), "Other-0");
        assert_eq!(error_class("MyCustomError", ""), "Other-0");
        for n in [
            "Error", "TypeError", "RangeError", "SyntaxError", "AbortError", "TimeoutError",
            "InferenceUpstreamError", "AiError", "Shape", "NoPromise", "BadJson",
            "StateStore", "Storage", "RustError",
        ] {
            assert_eq!(error_class(n, ""), format!("{n}-0"));
        }
    }

    #[test]
    fn storage_class_is_a_fixed_label() {
        use kb_core::storage::StorageError;
        let c = storage_class(&StorageError::Adapter {
            what: "read users/dana/2027-0551234567.md",
            status: Some(502),
        });
        assert_eq!(c, "Storage-502,store=adapter");
        assert_eq!(storage_class(&StorageError::NotFound), "Storage-0,store=not_found");
        assert_eq!(
            storage_class(&StorageError::Adapter { what: "x 12345", status: None }),
            "Storage-0,store=adapter"
        );
        assert_eq!(storage_class(&StorageError::OverBudget), "Storage-0,store=over_budget");
    }

    #[test]
    fn sync_fail_only_inside_the_sync() {
        let mut f = SyncFail::default();
        f.record(Stage::Embed, 1, 10, "Error-0");
        assert_eq!(f.finish(), None);
        f.begin();
        assert_eq!(f.finish(), None);
        f.record(Stage::Read, 1, 0, "Error-0");
        f.begin();
        f.record(Stage::Upsert, 2, 20, "Error-0");
        f.record(Stage::Delete, 3, 30, "Error-0");
        assert_eq!(f.finish().as_deref(), Some("fail=upsert,items=2,bytes=20,class=Error-0"));
        f.record(Stage::Embed, 1, 10, "Error-0");
        assert_eq!(f.finish(), None);
    }

    #[test]
    fn fail_field_format() {
        let c = error_class("Error", "AiError: 3006: x");
        assert_eq!(
            fail_field(Stage::Embed, 32, 30120, &c),
            "fail=embed,items=32,bytes=30120,class=Error-3006"
        );
        assert_eq!(
            fail_field(Stage::StateSave, 1, 900, "Unknown-0"),
            "fail=state_save,items=1,bytes=900,class=Unknown-0"
        );
        let names: Vec<String> = [Stage::Read, Stage::Upsert, Stage::Delete, Stage::StateLoad]
            .iter()
            .map(|s| fail_field(*s, 0, 0, "Unknown-0"))
            .collect();
        assert!(names[0].starts_with("fail=read,"));
        assert!(names[1].starts_with("fail=upsert,"));
        assert!(names[2].starts_with("fail=delete,"));
        assert!(names[3].starts_with("fail=state_load,"));
    }
}
