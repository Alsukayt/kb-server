//! Tests of the GitHub store over the simulated Git Data API.

use crate::sim::{self, Hook, Sim};
use crate::store::{API_VERSION, ConfigError, GitHubStore, MAX_FILE_BYTES, USER_AGENT};
use crate::transport::{Method, Request, Response};
use kb_core::guard_suite::block_on;
use kb_core::{BlobSha, Change, CommitId, Secret, Storage, StorageError};

/// The test store over `sim`.
pub fn store(sim: &Sim) -> GitHubStore<Sim> {
    GitHubStore::new(
        sim.clone(),
        sim::OWNER,
        sim::REPO,
        sim::BRANCH,
        Secret::new(sim::TOKEN),
    )
    .expect("test settings")
}

fn put(path: &str, content: &str) -> Change {
    Change::Put {
        path: path.to_owned(),
        content: content.to_owned(),
    }
}

/// The guard suite at the root of a repository holding only an empty
/// first commit.
mod guard_suite_at_root {
    kb_core::guard_suite!(|_test: &str| (super::store(&super::Sim::new()), String::new()));
}

/// The guard suite again, each test in its own folder of a repository that
/// already holds other notes.
mod guard_suite_in_folder {
    fn seeded() -> super::GitHubStore<super::Sim> {
        let sim = super::Sim::with_files(&[
            ("README.md", "# Notes\n"),
            ("notes/a.md", "# A note outside the suite folder\n"),
            ("ops/log.md", "# Another note outside the suite folder\n"),
        ]);
        super::store(&sim)
    }

    kb_core::guard_suite!(|test: &str| (seeded(), format!("guard-suite/run-0001/{test}")));
}

// Adapter tests.

const NOTE: &str = "distinctive note text 3a9f\n";

fn seeded() -> (Sim, GitHubStore<Sim>) {
    let sim = Sim::with_files(&[("notes/a.md", "a\n"), ("notes/b.md", "b\n")]);
    let s = store(&sim);
    (sim, s)
}

#[test]
fn every_request_carries_the_required_headers() {
    let (sim, s) = seeded();
    block_on(async {
        let h = s.head().await.unwrap();
        s.read(&h, "notes/a.md").await.unwrap();
        s.list(&h, "notes").await.unwrap();
        s.commit(&h, &[put("notes/c.md", "c\n")], "m")
            .await
            .unwrap();
    });
    let log = sim.0.borrow().log.clone();
    assert!(log.len() >= 8, "{}", log.len());
    for r in &log {
        assert_eq!(
            r.header("authorization"),
            Some(format!("Bearer {}", sim::TOKEN).as_str())
        );
        assert_eq!(r.header("accept"), Some("application/vnd.github+json"));
        assert_eq!(r.header("x-github-api-version"), Some(API_VERSION));
        assert_eq!(r.header("user-agent"), Some(USER_AGENT));
        assert!(
            r.url()
                .starts_with("https://api.github.com/repos/test-owner/test-repo/")
        );
    }
    assert_eq!(USER_AGENT, "kb-template");
    assert_eq!(API_VERSION, "2026-03-10");
}

/// The exact requests of one commit, in order.
#[test]
fn one_commit_is_this_request_sequence() {
    let (sim, s) = seeded();
    let parent = sim.head();
    let tree = sim.0.borrow().commits[&parent].tree.clone();
    sim.clear_log();
    let new = block_on(s.commit(
        &CommitId::new(parent.clone()),
        &[
            put("notes/c.md", "c\n"),
            Change::Delete {
                path: "notes/b.md".to_owned(),
            },
        ],
        "kb write notes/c.md",
    ))
    .unwrap();
    let p = "/repos/test-owner/test-repo";
    let want = vec![
        (Method::Get, format!("{p}/git/ref/heads/main")),
        (Method::Get, format!("{p}/git/commits/{parent}")),
        (Method::Get, format!("{p}/git/trees/{tree}?recursive=1")),
        (Method::Post, format!("{p}/git/trees")),
        (Method::Post, format!("{p}/git/commits")),
        (Method::Get, format!("{p}/git/ref/heads/main")),
        (Method::Patch, format!("{p}/git/refs/heads/main")),
    ];
    assert_eq!(sim.calls(), want);
    assert_eq!(sim.head(), new.as_str());
    let st = sim.0.borrow();
    assert_eq!(st.commits[new.as_str()].parents, vec![parent]);
    assert_eq!(st.commits[new.as_str()].message, "kb write notes/c.md");
    let files = st.files_at(new.as_str());
    assert_eq!(files.get("notes/c.md").map(String::as_str), Some("c\n"));
    assert!(!files.contains_key("notes/b.md"));
    assert_eq!(files.get("notes/a.md").map(String::as_str), Some("a\n"));
    let tree_body: serde_json::Value =
        serde_json::from_str(st.log[3].body.as_deref().unwrap()).unwrap();
    assert!(tree_body["base_tree"].is_string());
}

#[test]
fn patch_sends_force_false() {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    block_on(s.commit(&h, &[put("notes/c.md", "c\n")], "m")).unwrap();
    let log = sim.0.borrow().log.clone();
    let patch = log.iter().find(|r| r.method == Method::Patch).unwrap();
    let body: serde_json::Value = serde_json::from_str(patch.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["force"], serde_json::Value::Bool(false));
}

/// A stale parent is refused before anything is written.
#[test]
fn stale_parent_sends_no_write() {
    let (sim, s) = seeded();
    let old = CommitId::new(sim.head());
    sim.0
        .borrow_mut()
        .commit_files(&[("notes/z.md", "100644", "z\n")], "other writer");
    let moved = sim.head();
    sim.clear_log();
    let got = block_on(s.commit(&old, &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(got, Err(StorageError::BranchMoved));
    assert!(!sim.wrote(), "{:?}", sim.calls());
    assert_eq!(sim.head(), moved);
}

/// The branch is read again right before the PATCH. A reset to an ancestor
/// of the parent after the first read is caught, though the PATCH would
/// be a fast forward.
#[test]
fn ref_recheck_before_patch() {
    let (sim, s) = seeded();
    let ancestor = sim.head();
    let parent = sim
        .0
        .borrow_mut()
        .commit_files(&[("notes/y.md", "100644", "y\n")], "parent");
    let back = ancestor.clone();
    sim.hook(
        Hook::on(Method::Get, "git/ref/heads/main")
            .skip(1)
            .before(move |st| {
                st.head = Some(back);
            }),
    );
    let got = block_on(s.commit(&CommitId::new(parent), &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(got, Err(StorageError::BranchMoved));
    assert_eq!(sim.head(), ancestor);
    assert!(!sim.calls().iter().any(|(m, _)| *m == Method::Patch));
}

/// A writer landing between the recheck and the PATCH makes the PATCH a
/// non fast forward: GitHub answers 422 and the store says BranchMoved.
#[test]
fn patch_422_is_branch_moved() {
    let (sim, s) = seeded();
    let parent = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Patch, "git/refs/heads/main").before(|st| {
        st.commit_files(&[("notes/z.md", "100644", "z\n")], "other writer");
    }));
    let got = block_on(s.commit(&parent, &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(got, Err(StorageError::BranchMoved));
    let st = sim.0.borrow();
    let files = st.files_at(st.head.as_deref().unwrap());
    assert!(files.contains_key("notes/z.md"));
    assert!(!files.contains_key("notes/c.md"));
}

/// When the PATCH answer is lost or a 5xx, the branch is read once more:
/// a commit that landed is reported as landed, one that did not is an
/// error.
#[test]
fn unclear_patch_answer_rechecks_the_branch() {
    let (sim, s) = seeded();
    let parent = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Patch, "git/refs").handle_then_answer(502));
    let got = block_on(s.commit(&parent, &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(got.as_ref().map(CommitId::as_str), Ok(sim.head().as_str()));
    assert_ne!(sim.head(), parent.as_str());

    let parent = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Patch, "git/refs").answer(502, "{}"));
    let got = block_on(s.commit(&parent, &[put("notes/d.md", "d\n")], "m"));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "GitHub failed with a server error",
            status: Some(502)
        })
    );
    assert_eq!(sim.head(), parent.as_str());

    sim.hook(Hook::on(Method::Patch, "git/refs").no_answer());
    let got = block_on(s.commit(&parent, &[put("notes/d.md", "d\n")], "m"));
    assert!(
        matches!(got, Err(StorageError::Adapter { status: None, .. })),
        "{got:?}"
    );
    assert_eq!(sim.head(), parent.as_str());
}

/// A failure at any step before the PATCH leaves the branch where it was.
#[test]
fn failure_midway_leaves_the_branch() {
    for (method, path) in [
        (Method::Get, "git/commits/"),
        (Method::Get, "git/trees/"),
        (Method::Post, "git/trees"),
        (Method::Post, "git/commits"),
        (Method::Get, "git/ref/heads"),
    ] {
        let (sim, s) = seeded();
        let parent = sim.head();
        let skip = usize::from(path == "git/ref/heads");
        sim.hook(Hook::on(method, path).skip(skip).answer(500, "{}"));
        let got = block_on(s.commit(
            &CommitId::new(parent.clone()),
            &[put("notes/c.md", "c\n")],
            "m",
        ));
        assert_eq!(
            got,
            Err(StorageError::Adapter {
                what: "GitHub failed with a server error",
                status: Some(500)
            }),
            "{method:?} {path}"
        );
        assert_eq!(sim.head(), parent, "{method:?} {path}");
        assert!(!sim.calls().iter().any(|(m, _)| *m == Method::Patch));
    }
}

#[test]
fn delete_of_a_missing_file_sends_no_write() {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    sim.clear_log();
    let got = block_on(s.commit(
        &h,
        &[
            put("notes/c.md", "c\n"),
            Change::Delete {
                path: "notes/gone.md".to_owned(),
            },
        ],
        "m",
    ));
    assert_eq!(got, Err(StorageError::NotFound));
    assert!(!sim.wrote(), "{:?}", sim.calls());
    assert_eq!(sim.head(), h.as_str());
}

#[test]
fn file_and_folder_clash_sends_no_write() {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    for changes in [
        vec![put("notes/a.md/x.md", "x\n")],
        vec![put("notes", "x\n")],
    ] {
        sim.clear_log();
        let got = block_on(s.commit(&h, &changes, "m"));
        assert!(matches!(got, Err(StorageError::Adapter { .. })), "{got:?}");
        assert!(!sim.wrote(), "{:?}", sim.calls());
    }
}

/// A link or a submodule is never read as a note, and never replaced or
/// deleted by a change.
#[test]
fn links_and_submodules_are_refused() {
    let (sim, s) = seeded();
    sim.0.borrow_mut().commit_files(
        &[("notes/link.md", "120000", "../secret/target.md")],
        "a link",
    );
    let h = CommitId::new(sim.head());
    let got = block_on(s.read(&h, "notes/link.md"));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "the path is a link or a submodule, not a regular file",
            status: None
        })
    );
    for change in [
        put("notes/link.md", "x\n"),
        Change::Delete {
            path: "notes/link.md".to_owned(),
        },
    ] {
        sim.clear_log();
        let got = block_on(s.commit(&h, &[change], "m"));
        assert!(matches!(got, Err(StorageError::Adapter { .. })), "{got:?}");
        assert!(!sim.wrote());
    }
}

#[test]
fn truncated_trees_are_refused() {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    sim.0.borrow_mut().truncated = true;
    sim.clear_log();
    let got = block_on(s.commit(&h, &[put("notes/c.md", "c\n")], "m"));
    assert!(matches!(got, Err(StorageError::Adapter { .. })), "{got:?}");
    assert!(!sim.wrote());
    let got = block_on(s.list(&h, "notes"));
    assert!(matches!(got, Err(StorageError::Adapter { .. })), "{got:?}");
}

#[test]
fn blob_that_does_not_match_its_sha_is_refused() {
    let (sim, s) = seeded();
    let sha = BlobSha::of("a\n").as_str().to_owned();
    sim.0
        .borrow_mut()
        .tampered
        .insert(sha, b"tampered\n".to_vec());
    let h = CommitId::new(sim.head());
    let got = block_on(s.read(&h, "notes/a.md"));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "GitHub sent a blob that does not match its sha",
            status: Some(200)
        })
    );
}

#[test]
fn files_over_the_size_cap_are_refused() {
    let big = "x".repeat(usize::try_from(MAX_FILE_BYTES).unwrap() + 1);
    let sim = Sim::new();
    sim.0
        .borrow_mut()
        .commit_files(&[("big.md", "100644", &big)], "a large file");
    let s = store(&sim);
    let h = CommitId::new(sim.head());
    sim.clear_log();
    let got = block_on(s.read(&h, "big.md"));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "the file is larger than the adapter reads",
            status: None
        })
    );
    assert!(!sim.calls().iter().any(|(_, p)| p.contains("git/blobs")));
}

#[test]
fn commit_answer_must_name_the_tree_and_parent_sent() {
    let (sim, s) = seeded();
    let parent = sim.head();
    sim.hook(
        Hook::on(Method::Post, "git/commits").rewrite(|mut r: Response| {
            let mut v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            v["parents"] = serde_json::json!([]);
            r.body = v.to_string();
            r
        }),
    );
    let got = block_on(s.commit(
        &CommitId::new(parent.clone()),
        &[put("notes/c.md", "c\n")],
        "m",
    ));
    assert!(matches!(got, Err(StorageError::Adapter { .. })), "{got:?}");
    assert_eq!(sim.head(), parent);
    assert!(!sim.calls().iter().any(|(m, _)| *m == Method::Patch));
}

#[test]
fn config_refuses_bad_settings() {
    let make = |owner: &str, repo: &str, branch: &str, token: &str| {
        GitHubStore::new(Sim::new(), owner, repo, branch, Secret::new(token)).map(|_| ())
    };
    assert_eq!(make("test-owner", "test-repo", "main", "t0k"), Ok(()));
    assert_eq!(make("o", "r.x_y-z", "notes/team", "t0k"), Ok(()));
    for owner in ["", "a/b", "a?b", "a b", "-a"] {
        assert_eq!(
            make(owner, "r", "main", "t"),
            Err(ConfigError::Owner),
            "{owner}"
        );
    }
    for repo in ["", "a/b", "..", "a?x=1", "a#b"] {
        assert_eq!(
            make("o", repo, "main", "t"),
            Err(ConfigError::Repository),
            "{repo}"
        );
    }
    for branch in [
        "", "../x", "a//b", "a/", "/a", "a..b", "a?b", ".a", "a.lock", "a b", "-a",
    ] {
        assert_eq!(
            make("o", "r", branch, "t"),
            Err(ConfigError::Branch),
            "{branch}"
        );
    }
    for token in ["", "a b", "a\r\nX-Other: 1", "t\u{e9}"] {
        assert_eq!(
            make("o", "r", "main", token),
            Err(ConfigError::Token),
            "{token:?}"
        );
    }
}

#[test]
fn debug_hides_token_and_content() {
    let (_sim, s) = seeded();
    let d = format!("{s:?}");
    assert!(!d.contains(sim::TOKEN), "{d}");
    let req = Request {
        method: Method::Post,
        path: "/repos/o/r/git/trees?x=secret-query".to_owned(),
        headers: vec![("Authorization".to_owned(), format!("Bearer {}", sim::TOKEN))],
        body: Some(NOTE.to_owned()),
    };
    let d = format!("{req:?}");
    assert!(
        !d.contains(sim::TOKEN) && !d.contains("distinctive") && !d.contains("secret-query"),
        "{d}"
    );
    let resp = Response {
        status: 200,
        headers: Vec::new(),
        body: NOTE.to_owned(),
    };
    let d = format!("{resp:?}");
    assert!(!d.contains("distinctive"), "{d}");
}

/// Every error status, at every step, maps to fixed text: no body, no
/// token, no URL, no note content.
#[test]
fn errors_carry_no_body_token_or_content() {
    let poisoned = format!(
        "{{\"message\":\"{} {} https://api.github.com/x?q=1\"}}",
        sim::TOKEN,
        NOTE.trim()
    );
    let steps = [
        (Method::Get, "git/ref/heads", 0),
        (Method::Get, "git/commits/", 0),
        (Method::Get, "git/trees/", 0),
        (Method::Post, "git/trees", 0),
        (Method::Post, "git/commits", 0),
        (Method::Get, "git/ref/heads", 1),
        (Method::Patch, "git/refs", 0),
    ];
    for status in [400, 401, 403, 404, 409, 422, 429, 451, 500, 503] {
        for (method, path, skip) in steps {
            let (sim, s) = seeded();
            let h = CommitId::new(sim.head());
            sim.hook(Hook::on(method, path).skip(skip).answer(status, &poisoned));
            let got = block_on(s.commit(&h, &[put("notes/c.md", NOTE)], "m"));
            let e = got.expect_err("an error");
            let text = format!("{e} {e:?}");
            for bad in [
                sim::TOKEN,
                "distinctive",
                "api.github.com",
                "q=1",
                "test-owner",
            ] {
                assert!(!text.contains(bad), "{status} {path}: {text}");
            }
        }
        let (sim, s) = seeded();
        let h = CommitId::new(sim.head());
        sim.hook(Hook::on(Method::Get, "git/blobs").answer(status, &poisoned));
        let e = block_on(s.read(&h, "notes/a.md")).expect_err("an error");
        let text = format!("{e} {e:?}");
        assert!(
            !text.contains(sim::TOKEN) && !text.contains("distinctive"),
            "{text}"
        );
    }
}

fn status_of(
    step: (Method, &'static str, usize),
    status: u16,
    headers: &[(&str, &str)],
) -> StorageError {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    let headers: Vec<(String, String)> = headers
        .iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect();
    let mut hook = Hook::on(step.0, step.1)
        .skip(step.2)
        .rewrite(move |_| Response {
            status,
            headers,
            body: "{}".to_owned(),
        });
    hook.handle = false;
    sim.hook(hook);
    block_on(s.commit(&h, &[put("notes/c.md", "c\n")], "m")).expect_err("an error")
}

/// The status table in HANDOVER-slice-4.md.
#[test]
fn status_codes_map_deliberately() {
    let ref_read = (Method::Get, "git/ref/heads", 0);
    let commit_read = (Method::Get, "git/commits/", 0);
    let create_tree = (Method::Post, "git/trees", 0);
    let create_commit = (Method::Post, "git/commits", 0);
    let patch = (Method::Patch, "git/refs", 0);
    let a = |what, status| StorageError::Adapter {
        what,
        status: Some(status),
    };
    assert_eq!(
        status_of(ref_read, 401, &[]),
        a("GitHub refused the repository credential", 401)
    );
    assert_eq!(
        status_of(ref_read, 403, &[]),
        a("GitHub refused access to the repository", 403)
    );
    assert_eq!(
        status_of(ref_read, 403, &[("x-ratelimit-remaining", "0")]),
        a("the GitHub rate limit was reached", 403)
    );
    assert_eq!(
        status_of(ref_read, 403, &[("retry-after", "30")]),
        a("the GitHub rate limit was reached", 403)
    );
    assert_eq!(
        status_of(ref_read, 429, &[]),
        a("the GitHub rate limit was reached", 429)
    );
    assert_eq!(
        status_of(ref_read, 404, &[]),
        a(
            "the repository or branch was not found, or the credential cannot see it",
            404
        )
    );
    assert_eq!(status_of(commit_read, 404, &[]), StorageError::NotFound);
    assert_eq!(
        status_of(create_tree, 404, &[]),
        a(
            "GitHub did not find the repository or an object the commit needs",
            404
        )
    );
    assert_eq!(
        status_of(ref_read, 409, &[]),
        a(
            "GitHub reported a conflict, for example an empty repository",
            409
        )
    );
    assert_eq!(status_of(patch, 422, &[]), StorageError::BranchMoved);
    assert_eq!(
        status_of(create_tree, 422, &[]),
        a("GitHub refused the new tree", 422)
    );
    assert_eq!(
        status_of(create_commit, 422, &[]),
        a("GitHub refused the new commit", 422)
    );
    assert_eq!(
        status_of(ref_read, 422, &[]),
        a("GitHub refused the request as invalid", 422)
    );
    assert_eq!(
        status_of(patch, 503, &[]),
        a("GitHub failed with a server error", 503)
    );
    assert_eq!(
        status_of(ref_read, 302, &[]),
        a("GitHub answered with an unexpected status", 302)
    );
    assert_eq!(
        status_of(create_tree, 201, &[]),
        a("GitHub sent an answer the adapter could not read", 201)
    );
}

#[test]
fn reads_at_unknown_or_malformed_commits_are_not_found() {
    let (_sim, s) = seeded();
    for at in ["0".repeat(40), "zz".to_owned(), "main".to_owned()] {
        let at = CommitId::new(at);
        assert_eq!(
            block_on(s.read(&at, "notes/a.md")),
            Err(StorageError::NotFound)
        );
        assert_eq!(block_on(s.list(&at, "")), Err(StorageError::NotFound));
    }
}

#[test]
fn reads_of_odd_paths_are_absent() {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    for p in [
        "",
        "/notes/a.md",
        "notes//a.md",
        "notes",
        "notes/a.md/x.md",
        "../notes/a.md",
    ] {
        assert_eq!(block_on(s.read(&h, p)), Ok(None), "{p}");
    }
    for f in ["notes/a.md", "notes/", "nothing", "/notes"] {
        assert_eq!(block_on(s.list(&h, f)), Err(StorageError::NotFound), "{f}");
    }
}

/// Trees and the tree of each commit are fetched once per store.
#[test]
fn trees_are_cached_by_sha() {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    block_on(async {
        s.read(&h, "notes/a.md").await.unwrap();
        sim.clear_log();
        s.read(&h, "notes/b.md").await.unwrap();
        s.list(&h, "notes").await.unwrap();
    });
    let calls = sim.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].1.contains("git/blobs/"));
}

/// Keeps this crate's break_ features and scripts/guards.txt in step.
#[test]
fn every_adapter_break_feature_is_listed_in_guards_txt() {
    const CARGO: &str = include_str!("../Cargo.toml");
    const GUARDS: &str = include_str!("../../../../../scripts/guards.txt");
    let features: std::collections::BTreeSet<&str> = CARGO
        .lines()
        .filter(|l| l.starts_with("break_"))
        .map(|l| l.split([' ', '=']).next().unwrap_or(""))
        .collect();
    let listed: std::collections::BTreeSet<&str> = GUARDS
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("kb-storage-github "))
        .filter_map(|l| l.split_whitespace().nth(1))
        .collect();
    assert_eq!(features, listed);
    for line in CARGO.lines().filter(|l| l.starts_with("break_")) {
        assert!(line.ends_with("= [\"guard-removal\"]"), "{line}");
    }
}
