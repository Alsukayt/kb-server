//! Tests of the commit listing over the simulated API: the one request per
//! page, its query, the paging limits, the reading of the answer and the
//! errors. Every value here is invented.

use crate::sim::{self, Hook, Sim};
use crate::tests::store;
use crate::transport::Method;
use kb_core::guard_suite::block_on;
use kb_core::{CommitId, CommitInfo, HistoryQuery, Storage, StorageError};

const P: &str = "/repos/test-owner/test-repo";

fn query<'a>(path: &'a str, since: Option<&'a str>, until: Option<&'a str>) -> HistoryQuery<'a> {
    HistoryQuery {
        path,
        since,
        until,
        per_page: 100,
        max_pages: 2,
    }
}

fn commit(sim: &Sim, path: &str, text: &str, message: &str) -> String {
    sim.0
        .borrow_mut()
        .commit_files(&[(path, "100644", text)], message)
}

fn list(sim: &Sim, q: &HistoryQuery<'_>) -> Result<Vec<CommitInfo>, StorageError> {
    let s = store(sim);
    let at = CommitId::new(sim.head());
    block_on(s.history(&at, q))
}

fn commit_requests(sim: &Sim) -> Vec<String> {
    sim.calls()
        .into_iter()
        .filter(|(m, p)| *m == Method::Get && p.starts_with(&format!("{P}/commits")))
        .map(|(_, p)| p)
        .collect()
}

fn ids(list: &[CommitInfo]) -> Vec<&str> {
    list.iter().map(|c| c.id.as_str()).collect()
}

#[test]
fn history_is_one_request_with_the_documented_query() {
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    let at = sim.head();
    sim.clear_log();
    let q = query(
        "notes/a.md",
        Some("2026-12-01T00:00:00Z"),
        Some("2026-12-31T23:59:59Z"),
    );
    list(&sim, &q).expect("a listing");
    let want = format!(
        "{P}/commits?sha={at}&path=notes%2Fa.md&since=2026-12-01T00%3A00%3A00Z&until=2026-12-31T23%3A59%3A59Z&per_page=100&page=1"
    );
    assert_eq!(sim.calls(), vec![(Method::Get, want)]);
}

#[test]
fn history_of_the_whole_base_sends_no_path_and_no_dates() {
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    let at = sim.head();
    sim.clear_log();
    list(&sim, &query("", None, None)).expect("a listing");
    let want = format!("{P}/commits?sha={at}&per_page=100&page=1");
    assert_eq!(sim.calls(), vec![(Method::Get, want)]);
}

#[test]
fn history_encodes_every_character_of_the_path() {
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    sim.clear_log();
    list(&sim, &query("notes/a b&c=d#e\u{e9}.md", None, None)).expect("a listing");
    let requests = commit_requests(&sim);
    assert_eq!(requests.len(), 1);
    let r = &requests[0];
    assert!(
        r.contains("&path=notes%2Fa%20b%26c%3Dd%23e%C3%A9.md&"),
        "{r}"
    );
    assert!(!r.contains(' ') && !r.contains('#'), "{r}");
    assert_eq!(r.matches('&').count(), 3, "{r}");
}

#[test]
fn history_sends_the_token_and_the_headers_and_reads_nothing_else() {
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    sim.clear_log();
    list(&sim, &query("notes", None, None)).expect("a listing");
    let log = sim.0.borrow().log.clone();
    assert_eq!(log.len(), 1, "{:?}", sim.calls());
    let r = &log[0];
    assert_eq!(r.method, Method::Get);
    assert_eq!(
        r.header("authorization"),
        Some(format!("Bearer {}", sim::TOKEN).as_str())
    );
    assert_eq!(r.header("accept"), Some("application/vnd.github+json"));
    assert_eq!(r.header("x-github-api-version"), Some(crate::API_VERSION));
    assert_eq!(r.header("user-agent"), Some(crate::USER_AGENT));
    assert_eq!(r.body, None);
}

#[test]
fn history_returns_id_date_and_message_newest_first() {
    let sim = Sim::new();
    sim.set_time("2026-12-01T10:00:00Z");
    let a = commit(&sim, "notes/a.md", "1\n", "first message");
    let b = commit(&sim, "notes/b.md", "1\n", "second message");
    let c = commit(&sim, "notes/a.md", "2\n", "third message");
    let got = list(&sim, &query("notes", None, None)).expect("a listing");
    assert_eq!(ids(&got), [c.as_str(), b.as_str(), a.as_str()]);
    let dates: Vec<&str> = got.iter().map(|c| c.date.as_str()).collect();
    assert_eq!(
        dates,
        [
            "2026-12-01T10:00:02Z",
            "2026-12-01T10:00:01Z",
            "2026-12-01T10:00:00Z"
        ]
    );
    let msgs: Vec<&str> = got.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(msgs, ["third message", "second message", "first message"]);
}

#[test]
fn history_filters_by_path_and_by_both_ends_of_the_dates() {
    let sim = Sim::new();
    sim.set_time("2026-12-01T10:00:00Z");
    let a1 = commit(&sim, "notes/a.md", "1\n", "a1");
    sim.set_time("2026-12-02T10:00:00Z");
    let b1 = commit(&sim, "notes/b.md", "1\n", "b1");
    sim.set_time("2026-12-03T10:00:00Z");
    let a2 = commit(&sim, "notes/a.md", "2\n", "a2");
    let only_a = list(&sim, &query("notes/a.md", None, None)).expect("list");
    assert_eq!(ids(&only_a), [a2.as_str(), a1.as_str()]);
    let from = Some("2026-12-02T10:00:00Z");
    let got = list(&sim, &query("notes", from, None)).expect("list");
    assert_eq!(ids(&got), [a2.as_str(), b1.as_str()]);
    let got = list(&sim, &query("notes", None, from)).expect("list");
    assert_eq!(ids(&got), [b1.as_str(), a1.as_str()]);
    let got = list(&sim, &query("notes", from, from)).expect("list");
    assert_eq!(ids(&got), [b1.as_str()]);
    let late = Some("2026-12-02T10:00:01Z");
    assert!(list(&sim, &query("notes", late, late)).unwrap().is_empty());
    assert!(
        list(&sim, &query("notes/a", None, None))
            .unwrap()
            .is_empty()
    );
}

fn busy(n: usize) -> Sim {
    let sim = Sim::new();
    for i in 0..n {
        commit(&sim, "n/x.md", &format!("{i}\n"), &format!("change {i}"));
    }
    sim.clear_log();
    sim
}

fn pages(sim: &Sim) -> Vec<String> {
    commit_requests(sim)
        .iter()
        .map(|r| r.rsplit("page=").next().unwrap_or("").to_owned())
        .collect()
}

#[test]
fn history_reads_page_after_page_until_a_short_page() {
    let sim = busy(5);
    let q = HistoryQuery {
        per_page: 2,
        max_pages: 3,
        ..query("n", None, None)
    };
    let got = list(&sim, &q).expect("five commits fit in three pages of two");
    assert_eq!(got.len(), 5);
    assert_eq!(pages(&sim), ["1", "2", "3"]);
    let msgs: Vec<&str> = got.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(
        msgs,
        ["change 4", "change 3", "change 2", "change 1", "change 0"]
    );
}

#[test]
fn history_of_a_short_first_page_makes_one_request() {
    let sim = busy(3);
    let got = list(&sim, &query("n", None, None)).expect("a listing");
    assert_eq!(got.len(), 3);
    assert_eq!(pages(&sim), ["1"]);
}

#[test]
fn history_ends_at_an_empty_page_after_a_full_one() {
    let sim = busy(2);
    let q = HistoryQuery {
        per_page: 2,
        max_pages: 3,
        ..query("n", None, None)
    };
    let got = list(&sim, &q).expect("a listing");
    assert_eq!(got.len(), 2);
    assert_eq!(pages(&sim), ["1", "2"]);
}

#[test]
fn history_refuses_when_the_last_page_it_may_read_is_full() {
    let sim = busy(4);
    let q = HistoryQuery {
        per_page: 2,
        max_pages: 2,
        ..query("n", None, None)
    };
    assert_eq!(list(&sim, &q), Err(StorageError::OverBudget));
    assert_eq!(pages(&sim), ["1", "2"], "never a third request");
    let sim = busy(3);
    assert_eq!(list(&sim, &q).map(|l| l.len()), Ok(3));
}

#[test]
fn history_of_an_unknown_commit_is_not_found() {
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    let s = store(&sim);
    let q = query("notes", None, None);
    let zeros = CommitId::new("0".repeat(40));
    assert_eq!(block_on(s.history(&zeros, &q)), Err(StorageError::NotFound));
    sim.clear_log();
    for bad in ["abc", "", "../x", "ABCDEF"] {
        let got = block_on(s.history(&CommitId::new(bad), &q));
        assert_eq!(got, Err(StorageError::NotFound), "{bad:?}");
    }
    assert!(sim.calls().is_empty(), "{:?}", sim.calls());
}

#[test]
fn history_checks_its_page_size_before_any_request() {
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    sim.clear_log();
    for (per_page, max_pages) in [(0, 2), (101, 2), (100, 0)] {
        let q = HistoryQuery {
            per_page,
            max_pages,
            ..query("notes", None, None)
        };
        let got = list(&sim, &q);
        assert!(
            matches!(got, Err(StorageError::Adapter { status: None, .. })),
            "{per_page} {max_pages}: {got:?}"
        );
    }
    assert!(sim.calls().is_empty(), "{:?}", sim.calls());
}

fn unreadable(body: &'static str) {
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    sim.hook(Hook::on(Method::Get, "test-repo/commits").answer(200, body));
    let got = list(&sim, &query("notes", None, None));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "GitHub sent an answer the adapter could not read",
            status: Some(200)
        }),
        "{body}"
    );
}

#[test]
fn history_refuses_an_answer_it_cannot_read() {
    let sha = "a".repeat(40);
    let ok = |date: &str, message: &str| {
        format!(
            "{{\"sha\":\"{sha}\",\"commit\":{{\"message\":{message},\"committer\":{{\"date\":\"{date}\"}}}}}}"
        )
    };
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    unreadable("{}");
    unreadable("\"text\"");
    unreadable("not json");
    unreadable("[1]");
    unreadable("[{}]");
    unreadable("[{\"sha\":\"abc\"}]");
    unreadable(leak(format!("[{}]", ok("yesterday", "\"m\""))));
    unreadable(leak(format!(
        "[{}]",
        ok("2026-12-01T10:00:00+03:00", "\"m\"")
    )));
    unreadable(leak(format!("[{}]", ok("2026-12-01T10:00:00Z", "null"))));
    unreadable(leak(format!("[{}]", ok("2026-12-01T10:00:00Z", "5"))));
    let three = format!("[{0},{0},{0}]", ok("2026-12-01T10:00:00Z", "\"m\""));
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    sim.hook(Hook::on(Method::Get, "test-repo/commits").answer(200, &three));
    let q = HistoryQuery {
        per_page: 2,
        max_pages: 2,
        ..query("notes", None, None)
    };
    assert!(
        matches!(list(&sim, &q), Err(StorageError::Adapter { .. })),
        "an answer longer than a page"
    );
}

#[test]
fn history_ignores_fields_it_does_not_use() {
    let sha = "b".repeat(40);
    let body = format!(
        "[{{\"sha\":\"{sha}\",\"html_url\":\"https://example.invalid/x\",\"author\":{{\"login\":\"someone\"}},\"commit\":{{\"message\":\"m1\",\"author\":{{\"name\":\"N\",\"date\":\"2026-12-01T09:00:00Z\"}},\"committer\":{{\"name\":\"N\",\"date\":\"2026-12-01T10:00:00Z\"}},\"verification\":{{\"verified\":false}}}},\"parents\":[]}}]"
    );
    let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
    sim.hook(Hook::on(Method::Get, "test-repo/commits").answer(200, &body));
    let got = list(&sim, &query("notes", None, None)).expect("a listing");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id.as_str(), sha);
    assert_eq!(got[0].date, "2026-12-01T10:00:00Z", "the committer date");
    assert_eq!(got[0].message, "m1");
    let d = format!("{:?}", got[0]);
    assert!(!d.contains("m1") && !d.contains("someone"), "{d}");
}

#[test]
fn history_maps_the_status_codes_and_names_no_url_or_token() {
    for (status, want) in [
        (404, Err(StorageError::NotFound)),
        (422, Err(StorageError::NotFound)),
        (
            401,
            Err(StorageError::Adapter {
                what: "GitHub refused the repository credential",
                status: Some(401),
            }),
        ),
        (
            403,
            Err(StorageError::Adapter {
                what: "GitHub refused access to the repository",
                status: Some(403),
            }),
        ),
        (
            500,
            Err(StorageError::Adapter {
                what: "GitHub failed with a server error",
                status: Some(500),
            }),
        ),
    ] {
        let sim = Sim::with_files(&[("notes/a.md", "a\n")]);
        sim.hook(Hook::on(Method::Get, "test-repo/commits").answer(status, "{\"message\":\"x\"}"));
        let got = list(&sim, &query("notes", None, None));
        assert_eq!(got, want, "{status}");
        let text = format!("{got:?}");
        for part in [sim::TOKEN, "commits?", "notes", "test-owner"] {
            assert!(!text.contains(part), "{status}: {text}");
        }
    }
}

#[test]
fn history_through_the_tool_never_asks_for_another_persons_personal_folder() {
    let sim = Sim::with_files(&[("README.md", "# Notes\n")]);
    commit(
        &sim,
        "users/other-user/personal/diary.md",
        "x\n",
        "kb write users/other-user/personal/diary.md\n\nReason: private reason 5d2\nClient: client-other\nSession: s\n",
    );
    commit(
        &sim,
        "projects/alpha/overview.md",
        "y\n",
        "kb write projects/alpha/overview.md\n\nReason: shared reason\nClient: client-one\nSession: s\n",
    );
    let s = store(&sim);
    let caller = kb_core::Caller::new(
        "sample-user",
        kb_core::Scope::Read,
        "test-client",
        "test-session-0001",
    )
    .expect("caller");
    let server = kb_core::ServerInfo {
        build: "kb-server test build".to_owned(),
        credential: Some(kb_core::Secret::new(sim::TOKEN)),
        find_plan: Default::default(),
        today: None,
    };
    let ask = |path: &str| {
        sim.clear_log();
        let args = serde_json::json!({ "path": path, "since": "2000-01-01" });
        let got = block_on(kb_core::dispatch(&s, &server, &caller, "kb_history", &args));
        match got {
            Ok(v) => v,
            Err(f) => panic!("expected an answer for {path}, got {}", f.to_json()),
        }
    };
    let private = ask("users/other-user/personal");
    assert!(commit_requests(&sim).is_empty(), "{:?}", sim.calls());
    assert_eq!(private["commits"], serde_json::json!([]));
    let shared = ask("projects");
    assert_eq!(commit_requests(&sim).len(), 1, "{:?}", sim.calls());
    assert_eq!(shared["commits"][0]["reason"], "shared reason");
    assert_eq!(shared["commits"][0]["client"], "client-one");
    let wide = ask("");
    let text = wide.to_string();
    assert!(!text.contains("private reason 5d2"), "{text}");
    assert!(!text.contains("client-other"), "{text}");
    assert!(text.contains("shared reason"), "{text}");
    assert!(commit_requests(&sim).len() <= 2, "{:?}", sim.calls());
}

/// A repository whose commit listing sends the `Link` header and whose pages
/// hold at most `cap` commits, so a page may be short and not the last.
fn linked(n: usize, cap: usize) -> Sim {
    let sim = busy(n);
    {
        let mut s = sim.0.borrow_mut();
        s.link = true;
        s.page_cap = Some(cap);
    }
    sim
}

#[test]
fn history_follows_the_next_link_past_a_short_page() {
    let sim = linked(5, 2);
    let q = HistoryQuery {
        per_page: 3,
        max_pages: 3,
        ..query("n", None, None)
    };
    let got = list(&sim, &q).expect("five commits in three short pages");
    assert_eq!(got.len(), 5, "{got:?}");
    assert_eq!(pages(&sim), ["1", "2", "3"]);
}

#[test]
fn history_with_a_next_link_after_the_last_page_it_may_read_is_refused() {
    let sim = linked(5, 2);
    let q = HistoryQuery {
        per_page: 3,
        max_pages: 2,
        ..query("n", None, None)
    };
    assert_eq!(list(&sim, &q), Err(StorageError::OverBudget));
    assert_eq!(pages(&sim), ["1", "2"], "never a third request");
}

#[test]
fn history_stops_at_a_full_page_whose_link_has_no_next() {
    let sim = linked(4, 100);
    let q = HistoryQuery {
        per_page: 2,
        max_pages: 3,
        ..query("n", None, None)
    };
    let got = list(&sim, &q).expect("four commits in two pages");
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(pages(&sim), ["1", "2"], "the link said page 2 was the last");
}
