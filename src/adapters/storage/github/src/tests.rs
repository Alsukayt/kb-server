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

/// The search guard suite on the simulated repository, in a folder of a
/// repository that already holds other notes.
mod search_guard_suite {
    kb_core::search_guard_suite!(|test: &str| (
        super::guard_suite_in_folder_store(),
        format!("search-suite/{test}")
    ));
}

/// The related guard suite, the same way.
mod related_guard_suite {
    kb_core::related_guard_suite!(|test: &str| (
        super::guard_suite_in_folder_store(),
        format!("related-suite/{test}")
    ));
}

/// A tool call that reads the index, cold over the GitHub store, and its
/// requests: those to GitHub, the three of the index (state, embedding,
/// query) and the two login reads that the Worker adds. `changed` lands
/// after the index was built. `words`: the index is found used up, so its
/// calls count and the words cost their reads on top.
fn cold_call(
    files: &[(String, String)],
    changed: &[Change],
    words: bool,
    tool: &str,
    args: &serde_json::Value,
) -> (Result<serde_json::Value, serde_json::Value>, usize) {
    use kb_core::search::fake::{FakeEmbedder, MemoryIndex};
    use kb_core::search::{self, Backend};
    const INDEX: usize = 3;
    const LOGIN: usize = 2;
    let mut all = vec![
        (
            "rules/org.md",
            "# Org\n\n## Absolute rules\n\n- Be brief.\n",
        ),
        (
            "users/sample-user/preferences.md",
            "# P\n\n## Absolute rules\n\n- A\n",
        ),
    ];
    all.extend(files.iter().map(|(p, c)| (p.as_str(), c.as_str())));
    let sim = Sim::with_files(&all);
    let (e, i) = (FakeEmbedder::default(), MemoryIndex::default());
    let b = Backend {
        embedder: &e,
        index: &i,
    };
    block_on(search::sync(&store(&sim), &b, 1000)).expect("sync");
    if !changed.is_empty() {
        let s = store(&sim);
        let head = block_on(s.head()).expect("head");
        block_on(s.commit(&head, changed, "change")).expect("commit");
    }
    i.exhausted.set(words);
    sim.clear_log();
    let caller = kb_core::Caller::new(
        "sample-user",
        kb_core::Scope::Read,
        "test-client",
        "test-session-0001",
    )
    .expect("caller");
    let server = kb_core::ServerInfo {
        build: "test".to_owned(),
        credential: None,
        find_plan: kb_core::FindPlan::Free,
        today: None,
    };
    let got = block_on(kb_core::dispatch_with(
        &store(&sim),
        &server,
        &caller,
        tool,
        args,
        Some(&b),
    ));
    let got = got.map_err(|f| f.to_json());
    (got, sim.calls().len() + INDEX + LOGIN)
}

/// A note with a section Day. Its text names its path: folders that hold
/// the same content have one tree, which the store reads once, and the
/// count would come out too low.
fn day(path: String) -> (String, String) {
    let text = format!("# T\n\n## Day\n\nosprey crates delivery warehouse\n\n{path}\n");
    (path, text)
}

/// kb_related on the bases that cost it the most stays within the 50
/// subrequests of the free plan: by meaning with every read of the budget
/// spent, by words with every read spent, and by words refused after a
/// source as deep as allowed.
#[test]
fn related_stays_within_fifty_requests() {
    const SOURCE: &str = "projects/alpha/overview.md";
    let ask = |source: &str, others: Vec<String>, words: bool| {
        let mut files = vec![day(source.to_owned())];
        files.extend(others.into_iter().map(day));
        let args = serde_json::json!({"path": source, "section": "## Day"});
        cold_call(&files, &[], words, "kb_related", &args)
    };
    // The source costs 4 of the 22 looks and each note 6, so three notes
    // spend them all and the fourth does not fit.
    let wide = (0..5).map(|n| format!("t{n}/a/b/c/d/n.md")).collect();
    let (got, meaning) = ask(SOURCE, wide, false);
    let v = got.expect("by meaning");
    assert_eq!(v["method"], "meaning");
    assert_eq!(v["candidates"].as_array().map(Vec::len), Some(3), "{v}");
    assert_eq!(v["complete"], false, "{v}");

    // Seven listings and 15 notes: 22 looks.
    let flat = (0..12).map(|n| format!("notes/n{n}.md")).collect();
    let (got, words) = ask(SOURCE, flat, true);
    let v = got.expect("by words");
    assert_eq!(v["method"], "words");
    assert_eq!(v["candidates"].as_array().map(Vec::len), Some(5), "{v}");
    assert_eq!(v["complete"], true, "{v}");

    // Ten folders above the source; the listing walks another deep branch
    // until its budget ends, and shares only the root with the source.
    let deep = format!("{}n.md", "a/".repeat(10));
    let branch = vec![format!("{}n.md", "z/".repeat(40))];
    let (got, refused) = ask(&deep, branch, true);
    let v = got.expect_err("refused by words");
    assert!(v["error"].to_string().contains("too many notes"), "{v}");

    println!("kb_related: {meaning} by meaning, {words} by words, {refused} refused by words");
    for n in [meaning, words, refused] {
        assert!(n <= 50, "{n}");
    }
}

/// A source deeper than kb_related allows costs no read of its folders.
#[test]
fn related_refuses_a_deep_source_without_reading_it() {
    let deep = format!("{}n.md", "a/".repeat(60));
    let files = [day(deep.clone())];
    let args = serde_json::json!({"path": deep, "section": "## Day"});
    let (got, n) = cold_call(&files, &[], false, "kb_related", &args);
    got.expect_err("refused");
    assert!(n <= 20, "{n}");
}

/// kb_search with many hits in deep folders stays within the 50
/// subrequests of the free plan, also when every hit is dropped because
/// its folder was marked after it was indexed.
#[test]
fn search_stays_within_fifty_requests() {
    // One section each, so that every hit is a note of its own. The note
    // at the root is the nearest and costs the root and itself; seven of
    // the others cost four each: 30 looks, all that one call may spend.
    let mut files: Vec<(String, String)> = (0..12)
        .map(|n| {
            let text = format!("# Osprey\n\nosprey crates delivery t{n}\n");
            (format!("t{n}/a/b/n.md"), text)
        })
        .collect();
    files.push((
        "n.md".to_owned(),
        "# Osprey\n\nosprey crates delivery\n".to_owned(),
    ));
    let marks: Vec<Change> = (0..12)
        .map(|n| put(&format!("t{n}/a/b/.sensitive"), &format!("{n}\n")))
        .collect();
    let args = serde_json::json!({"query": "osprey crates delivery"});
    for (what, changed) in [("shown", &[][..]), ("dropped", &marks[..])] {
        let (got, n) = cold_call(&files, changed, false, "kb_search", &args);
        let v = got.expect("search");
        println!("kb_search, hits {what}: {n} requests");
        assert!(n <= 50, "{what}: {n}");
        assert_eq!(v["complete"], false, "{what}: {v}");
        assert!(v["stopped"].is_string(), "{what}: {v}");
    }
}

fn guard_suite_in_folder_store() -> GitHubStore<Sim> {
    let sim = Sim::with_files(&[("README.md", "# Notes\n"), ("notes/a.md", "# A note\n")]);
    store(&sim)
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
    assert_eq!(USER_AGENT, "kb-server");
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

/// A 422 while the branch still points at the parent is a refusal (a
/// branch rule or ruleset), not a moved branch: a retry would only meet
/// it again. A deleted branch is not BranchMoved either.
#[test]
fn patch_422_with_the_branch_unmoved_is_refused() {
    let (sim, s) = seeded();
    let parent = CommitId::new(sim.head());
    sim.hook(
        Hook::on(Method::Patch, "git/refs")
            .answer(422, "{\"message\":\"Cannot update this protected ref.\"}"),
    );
    sim.clear_log();
    let got = block_on(s.commit(&parent, &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "GitHub refused to move the branch",
            status: Some(422)
        })
    );
    assert_eq!(sim.head(), parent.as_str());
    let calls = sim.calls();
    let last = calls.last().expect("requests");
    assert_eq!(last.0, Method::Get, "{calls:?}");
    assert!(last.1.ends_with("git/ref/heads/main"), "{calls:?}");

    let (sim, s) = seeded();
    let parent = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Patch, "git/refs").before(|st| st.head = None));
    let got = block_on(s.commit(&parent, &[put("notes/c.md", "c\n")], "m"));
    assert!(
        matches!(got, Err(StorageError::Adapter { .. })),
        "a deleted branch: {got:?}"
    );
}

/// Replaces the object sha of a ref answer.
fn ref_names_other_sha(mut r: Response) -> Response {
    let mut v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    v["object"]["sha"] = serde_json::json!("1".repeat(40));
    r.body = v.to_string();
    r
}

/// A 2xx PATCH answer the adapter cannot read leaves open whether the
/// branch moved: the branch is read once more. A commit that landed is
/// reported as landed, so a retried append does not land twice.
#[test]
fn patch_answer_unreadable_rechecks_the_branch() {
    let (sim, s) = seeded();
    let parent = CommitId::new(sim.head());
    sim.hook(
        Hook::on(Method::Patch, "git/refs").rewrite(|mut r: Response| {
            r.body = "not json".to_owned();
            r
        }),
    );
    let got = block_on(s.commit(&parent, &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(got.as_ref().map(CommitId::as_str), Ok(sim.head().as_str()));
    assert_ne!(sim.head(), parent.as_str());

    let parent = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Patch, "git/refs").answer(200, "not json"));
    let got = block_on(s.commit(&parent, &[put("notes/d.md", "d\n")], "m"));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "GitHub sent an answer the adapter could not read",
            status: Some(200)
        })
    );
    assert_eq!(sim.head(), parent.as_str());
}

/// A 2xx PATCH answer naming another commit is read again the same way.
#[test]
fn patch_answer_naming_another_sha_rechecks_the_branch() {
    let (sim, s) = seeded();
    let parent = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Patch, "git/refs").rewrite(ref_names_other_sha));
    let got = block_on(s.commit(&parent, &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(got.as_ref().map(CommitId::as_str), Ok(sim.head().as_str()));
    assert_ne!(sim.head(), parent.as_str());

    let parent = CommitId::new(sim.head());
    let body = serde_json::json!({"object": {"type": "commit", "sha": parent.as_str()}});
    sim.hook(Hook::on(Method::Patch, "git/refs").answer(200, &body.to_string()));
    let got = block_on(s.commit(&parent, &[put("notes/d.md", "d\n")], "m"));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "the branch did not move to the new commit",
            status: Some(200)
        })
    );
    assert_eq!(sim.head(), parent.as_str());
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
    for (changes, want) in [
        (
            vec![put("notes/a.md/x.md", "x\n")],
            StorageError::ParentIsFile,
        ),
        (vec![put("notes", "x\n")], StorageError::PathIsFolder),
    ] {
        sim.clear_log();
        let got = block_on(s.commit(&h, &changes, "m"));
        assert_eq!(got, Err(want), "{changes:?}");
        assert!(!sim.wrote(), "{:?}", sim.calls());
    }
}

/// A path changes kind in one commit, file to folder or folder to file,
/// and the final state alone shows no clash. Refused before any write, so
/// the result never depends on how GitHub builds such a tree, with the
/// typed answer of the Storage contract: a Put under a file is
/// ParentIsFile, a Put over a folder is PathIsFolder.
#[test]
fn change_of_kind_at_a_path_sends_no_write() {
    let sim = Sim::with_files(&[("notes/a.md", "a\n"), ("old/y.md", "y\n")]);
    let s = store(&sim);
    let h = CommitId::new(sim.head());
    let delete = |path: &str| Change::Delete {
        path: path.to_owned(),
    };
    for (changes, want) in [
        (
            vec![delete("notes/a.md"), put("notes/a.md/b.md", "b\n")],
            StorageError::ParentIsFile,
        ),
        (
            vec![put("notes/a.md/b.md", "b\n"), delete("notes/a.md")],
            StorageError::ParentIsFile,
        ),
        (
            vec![delete("old/y.md"), put("old", "x\n")],
            StorageError::PathIsFolder,
        ),
        (
            vec![put("old", "x\n"), delete("old/y.md")],
            StorageError::PathIsFolder,
        ),
    ] {
        sim.clear_log();
        let got = block_on(s.commit(&h, &changes, "m"));
        assert_eq!(got, Err(want), "{changes:?}");
        assert!(!sim.wrote(), "{changes:?}: {:?}", sim.calls());
    }
    assert_eq!(sim.head(), h.as_str());
}

/// A new path equal, ignoring ASCII case, to another path of the parent
/// (a file or a folder on the way) is refused: on a checkout that ignores
/// case the two would collide.
#[test]
fn new_path_differing_only_in_case_sends_no_write() {
    let sim = Sim::with_files(&[("Projects/x.md", "x\n"), ("notes/A.md", "a\n")]);
    let s = store(&sim);
    let h = CommitId::new(sim.head());
    for path in ["projects/x.md", "projects/y.md", "notes/a.md", "Notes/b.md"] {
        sim.clear_log();
        let got = block_on(s.commit(&h, &[put(path, "n\n")], "m"));
        assert_eq!(
            got,
            Err(StorageError::Adapter {
                what: "a new path differs only in case from a path in the repository",
                status: None
            }),
            "{path}"
        );
        assert!(!sim.wrote(), "{path}");
    }
    assert_eq!(sim.head(), h.as_str());
    let h = block_on(s.commit(&h, &[put("Projects/x.md", "x2\n")], "m")).unwrap();
    block_on(s.commit(&h, &[put("notes/b.md", "b\n")], "m")).unwrap();
}

/// Replaces the sha of a tree answer.
fn tree_names_other_sha(mut r: Response) -> Response {
    let mut v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    v["sha"] = serde_json::json!("1".repeat(40));
    r.body = v.to_string();
    r
}

/// A tree answer must name the tree asked for, on a read and on a commit.
#[test]
fn tree_answer_must_name_the_tree_asked_for() {
    let unreadable = Err(StorageError::Adapter {
        what: "GitHub sent an answer the adapter could not read",
        status: Some(200),
    });
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Get, "git/trees/").rewrite(tree_names_other_sha));
    assert_eq!(block_on(s.read(&h, "notes/a.md")).map(|_| ()), unreadable);

    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    sim.hook(Hook::on(Method::Get, "git/trees/").rewrite(tree_names_other_sha));
    sim.clear_log();
    let got = block_on(s.commit(&h, &[put("notes/c.md", "c\n")], "m"));
    assert_eq!(got.map(|_| ()), unreadable);
    assert!(!sim.wrote(), "{:?}", sim.calls());
}

/// A repository holding notes/a.md and notes/b.md, a link notes/link.md
/// and a submodule vendor/lib. The submodule points at an older commit of
/// the same repository, so a store that descended into it would find
/// files there.
fn with_links() -> (Sim, GitHubStore<Sim>, CommitId) {
    let (sim, s) = seeded();
    let older = sim.head();
    sim.0.borrow_mut().commit_files(
        &[("notes/link.md", "120000", "../secret/target.md")],
        "a link",
    );
    sim.0.borrow_mut().commit_entries(
        &[serde_json::json!({"path": "vendor/lib", "mode": "160000", "type": "commit", "sha": older})],
        "a submodule",
    );
    let h = CommitId::new(sim.head());
    (sim, s, h)
}

/// A link or a submodule is never read as a note, and never followed.
#[test]
fn links_and_submodules_are_not_read() {
    let (_sim, s, h) = with_links();
    for path in ["notes/link.md", "vendor/lib"] {
        assert_eq!(
            block_on(s.read(&h, path)),
            Err(StorageError::NotAFile),
            "{path}"
        );
    }
}

/// The text a link in these tests points at.
const LINK_TARGET: &str = "../secret/target.md";

/// True when any request so far fetched the blob of `content`.
fn fetched_blob_of(sim: &Sim, content: &str) -> bool {
    let sha = BlobSha::of(content);
    sim.calls()
        .iter()
        .any(|(m, p)| *m == Method::Get && p.contains("git/blobs/") && p.contains(sha.as_str()))
}

/// A read of a link never fetches the blob that holds its target, and the
/// error names no part of that target.
#[test]
fn a_link_read_never_fetches_its_target() {
    let (sim, s, h) = with_links();
    sim.clear_log();
    let got = block_on(s.read(&h, "notes/link.md"));
    assert_eq!(got, Err(StorageError::NotAFile));
    assert!(!fetched_blob_of(&sim, LINK_TARGET), "{:?}", sim.calls());
    let shown = format!(
        "{got:?} {}",
        got.clone().err().map(|e| e.to_string()).unwrap_or_default()
    );
    for part in ["secret", "target", ".."] {
        assert!(!shown.contains(part), "{shown}");
    }
}

/// kb_router over this adapter, with a router that is a link: the area is
/// reported missing with the fixed reason, the link's blob is never
/// fetched, and the answer names no part of the target.
#[test]
fn router_that_is_a_link_is_never_followed() {
    let sim = Sim::with_files(&[
        ("README.md", "# Notes\n"),
        ("users/sample-user/README.md", "# Sample user\n"),
    ]);
    sim.0
        .borrow_mut()
        .commit_files(&[("projects/README.md", "120000", LINK_TARGET)], "a link");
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
        credential: Some(Secret::new(sim::TOKEN)),
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
    };
    sim.clear_log();
    let got = block_on(kb_core::dispatch(
        &s,
        &server,
        &caller,
        "kb_router",
        &serde_json::json!({}),
    ));
    let v = match got {
        Ok(v) => v,
        Err(f) => panic!("expected an answer, got {}", f.to_json()),
    };
    assert_eq!(
        v["routers"][1],
        serde_json::json!({ "path": "projects/README.md", "missing": true, "reason": "not a regular file" })
    );
    assert_eq!(v["routers"][0]["content"], "# Notes\n");
    assert_eq!(v["routers"][2]["content"], "# Sample user\n");
    assert!(!fetched_blob_of(&sim, LINK_TARGET), "{:?}", sim.calls());
    let text = v.to_string();
    for part in ["secret", "target", ".."] {
        assert!(!text.contains(part), "{text}");
    }
}

/// A Put never replaces a link or a submodule.
#[test]
fn puts_over_links_and_submodules_are_refused() {
    let (sim, s, h) = with_links();
    for path in ["notes/link.md", "vendor/lib"] {
        sim.clear_log();
        let got = block_on(s.commit(&h, &[put(path, "x\n")], "m"));
        assert_eq!(
            got,
            Err(StorageError::Adapter {
                what: "a change would replace a link or a submodule",
                status: None
            }),
            "{path}"
        );
        assert!(!sim.wrote(), "{path}");
    }
    assert_eq!(sim.head(), h.as_str());
}

/// A Delete never removes a link or a submodule.
#[test]
fn deletes_of_links_and_submodules_are_refused() {
    let (sim, s, h) = with_links();
    for path in ["notes/link.md", "vendor/lib"] {
        sim.clear_log();
        let change = Change::Delete {
            path: path.to_owned(),
        };
        let got = block_on(s.commit(&h, &[change], "m"));
        assert_eq!(
            got,
            Err(StorageError::Adapter {
                what: "a deleted path is not a regular file",
                status: None
            }),
            "{path}"
        );
        assert!(!sim.wrote(), "{path}");
    }
    assert_eq!(sim.head(), h.as_str());
}

/// A change never writes or deletes under a link or a submodule.
#[test]
fn writes_under_links_and_submodules_are_refused() {
    let (sim, s, h) = with_links();
    for change in [
        put("notes/link.md/x.md", "x\n"),
        put("vendor/lib/notes/new.md", "x\n"),
        Change::Delete {
            path: "vendor/lib/notes/a.md".to_owned(),
        },
    ] {
        sim.clear_log();
        let got = block_on(s.commit(&h, std::slice::from_ref(&change), "m"));
        assert_eq!(
            got,
            Err(StorageError::Adapter {
                what: "a change would write under a link or a submodule",
                status: None
            }),
            "{change:?}"
        );
        assert!(!sim.wrote(), "{change:?}");
    }
    assert_eq!(sim.head(), h.as_str());
}

/// A listing or a read never descends into a submodule.
#[test]
fn listing_does_not_descend_into_a_submodule() {
    let (_sim, s, h) = with_links();
    assert_eq!(
        block_on(s.list(&h, "vendor/lib")),
        Err(StorageError::NotFound)
    );
    assert_eq!(
        block_on(s.list(&h, "vendor/lib/notes")),
        Err(StorageError::NotFound)
    );
    assert_eq!(block_on(s.read(&h, "vendor/lib/notes/a.md")), Ok(None));
    assert_eq!(
        block_on(s.list(&h, "vendor")),
        Ok(vec![kb_core::Entry {
            name: "lib".to_owned(),
            kind: kb_core::EntryKind::File
        }])
    );
}

fn commit_body(sim: &Sim) -> serde_json::Value {
    let log = sim.0.borrow().log.clone();
    let post = log
        .iter()
        .rev()
        .find(|r| r.method == Method::Post && r.path.ends_with("git/commits"))
        .expect("a create commit request");
    serde_json::from_str(post.body.as_deref().unwrap()).unwrap()
}

/// Without an author set, no author is sent and GitHub picks its default.
#[test]
fn commit_without_author_sends_none() {
    let (sim, s) = seeded();
    let h = CommitId::new(sim.head());
    let new = block_on(s.commit(&h, &[put("notes/c.md", "c\n")], "m")).unwrap();
    assert!(commit_body(&sim).get("author").is_none());
    assert_eq!(sim.0.borrow().commits[new.as_str()].author, None);
}

/// A configured author is sent with every commit, and never appears in an
/// error or in Debug output.
#[test]
fn commit_with_author_sends_it() {
    const NAME: &str = "Sample Writer";
    const EMAIL: &str = "sample-writer@example.invalid";
    let (sim, s) = seeded();
    let s = s.with_author(NAME, EMAIL).unwrap();
    let h = CommitId::new(sim.head());
    let new = block_on(s.commit(&h, &[put("notes/c.md", "c\n")], "m")).unwrap();
    assert_eq!(
        commit_body(&sim)["author"],
        serde_json::json!({"name": NAME, "email": EMAIL})
    );
    assert_eq!(
        sim.0.borrow().commits[new.as_str()].author,
        Some((NAME.to_owned(), EMAIL.to_owned()))
    );
    let d = format!("{s:?}");
    assert!(!d.contains(NAME) && !d.contains(EMAIL), "{d}");
    for status in [401, 422, 500] {
        sim.hook(
            Hook::on(Method::Post, "git/commits")
                .answer(status, &format!("{{\"message\":\"{NAME} {EMAIL}\"}}")),
        );
        let e = block_on(s.commit(&new, &[put("notes/d.md", "d\n")], "m")).expect_err("an error");
        let text = format!("{e} {e:?}");
        assert!(!text.contains(NAME) && !text.contains(EMAIL), "{text}");
    }
}

#[test]
fn config_refuses_bad_author() {
    let author = |name: &str, email: &str| {
        let (_sim, s) = seeded();
        s.with_author(name, email).map(|_| ())
    };
    assert_eq!(author("Sample Writer", "sample@example.invalid"), Ok(()));
    assert_eq!(
        author(
            "S\u{e9}verine Exemple",
            "12345+sample@users.noreply.example"
        ),
        Ok(())
    );
    let long = "x".repeat(101);
    for name in [
        "",
        " lead",
        "trail ",
        "a\nb",
        "a\tb",
        "a<b",
        "a>b",
        long.as_str(),
        "a\u{202e}b",
        "a\u{200b}b",
        "a\u{2028}b",
    ] {
        assert_eq!(
            author(name, "a@b.example"),
            Err(ConfigError::Author),
            "{name:?}"
        );
    }
    let long = format!("{}@b.example", "a".repeat(250));
    for email in [
        "",
        "ab",
        "a b@c",
        "a@b@c",
        "@b",
        "a@",
        "<a@b>",
        "a@b\n",
        "a\u{e9}@b",
        long.as_str(),
    ] {
        assert_eq!(
            author("Sample Writer", email),
            Err(ConfigError::Author),
            "{email:?}"
        );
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

/// When the tree entry gives no size, the check after the blob read
/// still refuses a file over the cap.
#[test]
fn files_over_the_size_cap_are_refused_after_reading() {
    let big = "x".repeat(usize::try_from(MAX_FILE_BYTES).unwrap() + 1);
    let sim = Sim::new();
    sim.0
        .borrow_mut()
        .commit_files(&[("big.md", "100644", &big)], "a large file");
    sim.0.borrow_mut().sizeless = true;
    let s = store(&sim);
    let h = CommitId::new(sim.head());
    sim.clear_log();
    let got = block_on(s.read(&h, "big.md"));
    assert_eq!(
        got.map(|_| ()),
        Err(StorageError::Adapter {
            what: "the file is larger than the adapter reads",
            status: None
        })
    );
    assert!(sim.calls().iter().any(|(_, p)| p.contains("git/blobs")));
}

/// The create commit answer must name the tree that was sent.
#[test]
fn commit_answer_must_name_the_tree_sent() {
    let (sim, s) = seeded();
    let parent = sim.head();
    sim.hook(
        Hook::on(Method::Post, "git/commits").rewrite(|mut r: Response| {
            let mut v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            v["tree"]["sha"] = serde_json::json!("1".repeat(40));
            r.body = v.to_string();
            r
        }),
    );
    let got = block_on(s.commit(
        &CommitId::new(parent.clone()),
        &[put("notes/c.md", "c\n")],
        "m",
    ));
    assert_eq!(
        got,
        Err(StorageError::Adapter {
            what: "GitHub answered the new commit with another tree or parent",
            status: Some(201)
        })
    );
    assert_eq!(sim.head(), parent);
    assert!(!sim.calls().iter().any(|(m, _)| *m == Method::Patch));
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
    // A 422 with the branch still at the parent: a branch rule refused it.
    assert_eq!(
        status_of(patch, 422, &[]),
        a("GitHub refused to move the branch", 422)
    );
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

/// The link guard of the storage contract, on the simulated repository.
mod link_guard {
    kb_core::link_guard_suite!(|| {
        let (_sim, s, h) = super::with_links();
        (s, h, vec!["notes/link.md", "vendor/lib"], "notes/a.md")
    });
}
