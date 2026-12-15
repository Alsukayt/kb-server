//! Tests of the tools, the rules, the router and the scope, on the in
//! memory store. Every value here is invented.

use crate::caller::{Caller, CallerRefused, Scope};
use crate::commit::ContextField;
use crate::guard_suite::block_on;
use crate::history::Refusal;
use crate::memory::MemoryStore;
use crate::path::{PathRule, ReadRule};
use crate::router::{AreaRouter, Router};
use crate::rules::{AbsoluteRules, MAX_ABSOLUTE_BYTES, PRECEDENCE, RuleText, Rules};
use crate::server::{Secret, ServerInfo};
use crate::storage::{BlobSha, Change, CommitId, Entry, FileAtCommit, Storage, StorageError};
use crate::tools::{ArgProblem, Kind, TOOLS, ToolError, ToolFailure, dispatch, tool_definitions};
use crate::writes::WriteError;
use serde_json::{Value, json};
use std::cell::Cell;

const ME: &str = "sample-user";
const CLIENT: &str = "test-client";
const SESSION: &str = "test-session-0001";
const BUILD: &str = "kb-server 0.1.0 test build";
const CREDENTIAL: &str = "test-credential-value-4f2a9c";

const ORG: &str = "# Organization rules\n\nOrganization text ORG-FULL-7c1.\n\n## Absolute rules\n\n- Organization absolute ORG-ABS-7c1.\n\n## Background\n\nOrganization background ORG-OTHER-7c1.\n";
const ORG_ABS: &str = "- Organization absolute ORG-ABS-7c1.\n";
const PREFS: &str = "---\ntitle: Preferences\nupdated: 2026-12-01\n---\n# Preferences\n\nPersonal text PERSONAL-FULL-7c1.\n\n## Absolute rules\n\n- Personal absolute PERSONAL-ABS-7c1.\n";
const PREFS_ABS: &str = "- Personal absolute PERSONAL-ABS-7c1.\n";
const ROOT: &str = "# Router\n\n- projects: projects/README.md ROOT-ROUTER-7c1\n";
const PROJECTS: &str = "# Projects\n\n- alpha: projects/alpha/overview.md PROJECTS-ROUTER-7c1\n";
const MINE: &str = "# Sample user\n\n- stack: users/sample-user/stack.md OWN-ROUTER-7c1\n";
const OTHER_ROUTER: &str = "# Other user OTHER-ROUTER-7c1\n";
const OTHER_PREFS: &str = "# Other OTHER-PREFS-7c1\n\n## Absolute rules\n\n- OTHER-ABS-7c1\n";
const OVERVIEW: &str = "# Alpha\n\nAlpha text OVERVIEW-7c1.\n\n## Decisions\n\n- First decision.\n";
const OLD: &str = "# Old note OLD-7c1\n";

const ORG_PATH: &str = "rules/org.md";
const PREFS_PATH: &str = "users/sample-user/preferences.md";

/// Every marker of note text in the standard seed.
const MARKERS: &[&str] = &[
    "ORG-FULL-7c1",
    "ORG-ABS-7c1",
    "ORG-OTHER-7c1",
    "PERSONAL-FULL-7c1",
    "PERSONAL-ABS-7c1",
    "ROOT-ROUTER-7c1",
    "PROJECTS-ROUTER-7c1",
    "OWN-ROUTER-7c1",
    "OTHER-ROUTER-7c1",
    "OTHER-PREFS-7c1",
    "OTHER-ABS-7c1",
    "OVERVIEW-7c1",
    "OLD-7c1",
];

const READ_TOOLS: [&str; 6] = [
    "kb_status",
    "kb_router",
    "kb_read",
    "kb_find",
    "kb_outline",
    "kb_history",
];
const ALL_TOOLS: [&str; 12] = [
    "kb_status",
    "kb_router",
    "kb_read",
    "kb_find",
    "kb_outline",
    "kb_history",
    "kb_append",
    "kb_edit",
    "kb_replace_section",
    "kb_write",
    "kb_move",
    "kb_propose",
];

/// The tools as listed: kb_search and kb_related (v0.3) come right after
/// kb_find. The lists above leave them out: without an index kb_search
/// always refuses, and kb_related has its own tests.
fn listed(tools: &[&'static str]) -> Vec<&'static str> {
    let mut v = tools.to_vec();
    let at = v
        .iter()
        .position(|t| *t == "kb_find")
        .map_or(v.len(), |i| i + 1);
    v.insert(at, "kb_search");
    v.insert(at + 1, "kb_related");
    v
}

fn caller(scope: Scope) -> Caller {
    Caller::new(ME, scope, CLIENT, SESSION).expect("caller")
}

fn writer() -> Caller {
    caller(Scope::Write)
}

fn reader() -> Caller {
    caller(Scope::Read)
}

fn server() -> ServerInfo {
    ServerInfo {
        build: BUILD.to_owned(),
        credential: Some(Secret::new(CREDENTIAL)),
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
    }
}

fn put(path: &str, content: &str) -> Change {
    Change::Put {
        path: path.to_owned(),
        content: content.to_owned(),
    }
}

fn seed_files(s: &MemoryStore, files: &[(&str, &str)]) -> CommitId {
    block_on(async {
        let h = s.head().await.expect("head");
        let changes: Vec<Change> = files.iter().map(|(p, c)| put(p, c)).collect();
        s.commit(&h, &changes, "test seed").await.expect("seed")
    })
}

fn standard() -> Vec<(&'static str, &'static str)> {
    vec![
        (ORG_PATH, ORG),
        (PREFS_PATH, PREFS),
        ("README.md", ROOT),
        ("projects/README.md", PROJECTS),
        ("users/sample-user/README.md", MINE),
        ("users/other-user/README.md", OTHER_ROUTER),
        ("users/other-user/preferences.md", OTHER_PREFS),
        ("projects/alpha/overview.md", OVERVIEW),
        ("archive/old.md", OLD),
    ]
}

fn seeded() -> MemoryStore {
    let s = MemoryStore::new();
    seed_files(&s, &standard());
    s
}

fn call<S: Storage>(s: &S, c: &Caller, name: &str, args: Value) -> Result<Value, ToolFailure> {
    block_on(dispatch(s, &server(), c, name, &args))
}

fn head<S: Storage>(s: &S) -> CommitId {
    block_on(s.head()).expect("head")
}

fn at_head(s: &MemoryStore, path: &str) -> Option<String> {
    let h = head(s);
    block_on(s.read(&h, path)).expect("read").map(|f| f.content)
}

fn full_rules(files: &[(&str, &str)]) -> Value {
    let files: Vec<Value> = files
        .iter()
        .map(|(p, c)| json!({ "path": p, "content": c }))
        .collect();
    json!({ "precedence": PRECEDENCE, "files": files })
}

fn standard_rules() -> Value {
    full_rules(&[(ORG_PATH, ORG), (PREFS_PATH, PREFS)])
}

fn standard_absolute() -> Value {
    json!({
        "files": [
            { "path": ORG_PATH, "rules": ORG_ABS },
            { "path": PREFS_PATH, "rules": PREFS_ABS },
        ],
        "left_out_lines": 0,
    })
}

/// The short absolute rules block for these files and their rule lines.
fn short(files: &[(&str, &str)]) -> Value {
    let files: Vec<Value> = files
        .iter()
        .map(|(p, r)| json!({ "path": p, "rules": r }))
        .collect();
    json!({ "files": files, "left_out_lines": 0 })
}

fn names(defs: &[crate::tools::ToolDefinition]) -> Vec<&'static str> {
    defs.iter().map(|d| d.name).collect()
}

fn keys(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().expect("object").keys().cloned().collect();
    k.sort();
    k
}

fn failed(r: Result<Value, ToolFailure>) -> ToolFailure {
    match r {
        Ok(v) => panic!("expected a failure, got {v}"),
        Err(f) => f,
    }
}

fn ok(r: Result<Value, ToolFailure>) -> Value {
    match r {
        Ok(v) => v,
        Err(f) => panic!("expected success, got {:?}: {}", f.error, f.error),
    }
}

/// Valid arguments for every tool on the standard seed, reason included.
fn valid_args(tool: &str, sha: &str) -> Value {
    match tool {
        "kb_read" | "kb_outline" => json!({ "path": "projects/alpha/overview.md" }),
        "kb_find" => json!({ "text": "Alpha", "area": "projects" }),
        "kb_history" => json!({ "path": "projects", "since": "2000-01-01" }),
        "kb_append" => json!({
            "path": "projects/alpha/overview.md",
            "heading": "## Decisions",
            "text": "- Second decision.",
            "reason": "record a decision",
        }),
        "kb_edit" => json!({
            "path": "projects/alpha/overview.md",
            "expect_sha": sha,
            "passage": "First decision.",
            "replacement": "First decision, confirmed.",
            "reason": "confirm a decision",
        }),
        "kb_replace_section" => json!({
            "path": "projects/alpha/overview.md",
            "heading": "## Decisions",
            "text": "- Replaced decision.",
            "expect_sha": sha,
            "reason": "restate the decisions",
        }),
        "kb_write" => json!({
            "path": "projects/beta/overview.md",
            "content": "# Beta\n",
            "reason": "start a project",
        }),
        "kb_move" => json!({
            "from": "projects/alpha/overview.md",
            "to": "archive/alpha-overview.md",
            "reason": "retire a note",
        }),
        "kb_propose" => json!({
            "fact": "The sample tool is named Quill.",
            "source": "conversation about the sample tool",
            "stated": "2026-12-13",
            "target": "projects/alpha/decisions.md",
            "reason": "propose a fact",
        }),
        _ => json!({}),
    }
}

fn overview_sha() -> String {
    BlobSha::of(OVERVIEW).as_str().to_owned()
}

/// Wraps the in memory store. After every read it commits a change to
/// each named file, so the head moves between any two reads.
struct Churn {
    inner: MemoryStore,
    paths: Vec<&'static str>,
    n: Cell<u32>,
}

impl Churn {
    fn new(inner: MemoryStore, paths: &[&'static str]) -> Self {
        Self {
            inner,
            paths: paths.to_vec(),
            n: Cell::new(0),
        }
    }
}

impl Storage for Churn {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.inner.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        let got = self.inner.read(at, path).await;
        self.n.set(self.n.get() + 1);
        let n = self.n.get();
        let changes: Vec<Change> = self
            .paths
            .iter()
            .map(|p| put(p, &format!("# Changed by another writer {n}\n")))
            .collect();
        let h = self.inner.head().await?;
        self.inner.commit(&h, &changes, "another writer").await?;
        got
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.inner.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        self.inner.commit(parent, changes, message).await
    }
}

// The caller.

#[test]
fn caller_folder_must_be_one_segment() {
    for bad in [
        "",
        "a/b",
        "../x",
        "..",
        ".hidden",
        "Sample",
        "sample user",
        "archive",
        "x.md",
        "/x",
    ] {
        assert_eq!(
            Caller::new(bad, Scope::Write, CLIENT, SESSION),
            Err(CallerRefused::Folder),
            "{bad:?}"
        );
    }
    let c = Caller::new("sample_user-2", Scope::Read, CLIENT, SESSION).expect("good folder");
    assert_eq!(c.folder(), "sample_user-2");
    assert_eq!(c.scope(), Scope::Read);
    assert_eq!(c.client(), CLIENT);
    assert_eq!(c.session(), SESSION);
    assert_eq!(c.router_path(), "users/sample_user-2/README.md");
    assert_eq!(c.preferences_path(), "users/sample_user-2/preferences.md");
}

// Scope.

#[test]
fn read_grant_lists_only_read_tools() {
    assert_eq!(names(&tool_definitions(Scope::Read)), listed(&READ_TOOLS));
}

#[test]
fn write_grant_lists_all_tools() {
    assert_eq!(names(&tool_definitions(Scope::Write)), listed(&ALL_TOOLS));
}

#[test]
fn read_grant_calling_write_tool_is_unknown_tool() {
    let s = seeded();
    let unknown = failed(call(&s, &reader(), "kb_no_such_tool", json!({})));
    assert_eq!(unknown.error, ToolError::UnknownTool);
    let before = s.commit_count();
    for tool in [
        "kb_append",
        "kb_edit",
        "kb_replace_section",
        "kb_write",
        "kb_move",
    ] {
        for args in [
            valid_args(tool, &overview_sha()),
            json!({ "garbage": 1 }),
            json!([1, 2]),
            Value::Null,
        ] {
            let f = failed(call(&s, &reader(), tool, args));
            assert_eq!(f, unknown, "{tool}");
            assert_eq!(f.to_json(), unknown.to_json(), "{tool}");
        }
    }
    assert_eq!(s.commit_count(), before);
    assert_eq!(
        at_head(&s, "projects/alpha/overview.md").as_deref(),
        Some(OVERVIEW)
    );
}

#[test]
fn read_grant_may_call_read_tools() {
    let s = seeded();
    for tool in READ_TOOLS {
        ok(call(&s, &reader(), tool, valid_args(tool, "")));
    }
}

#[test]
fn unknown_tool_is_refused() {
    let s = seeded();
    for name in [
        "kb_delete",
        "",
        "KB_READ",
        "kb_read ",
        " kb_read",
        "Kb_Router",
        "kb_status\n",
    ] {
        let f = failed(call(&s, &writer(), name, json!({ "path": "README.md" })));
        assert_eq!(f.error, ToolError::UnknownTool, "{name:?}");
        assert_eq!(
            f.to_json(),
            json!({ "error": "unknown tool", "absolute_rules": standard_absolute() }),
            "{name:?}"
        );
    }
}

// Arguments.

#[test]
fn unknown_argument_is_refused() {
    let s = seeded();
    let before = s.commit_count();
    let cases = [
        ("kb_router", json!({ "secret-name-77": 1 }), vec!["area"]),
        (
            "kb_read",
            json!({ "path": "README.md", "secret-name-77": "x" }),
            vec!["path", "at", "section"],
        ),
        (
            "kb_write",
            json!({
                "path": "projects/beta/overview.md",
                "content": "# Beta\n",
                "reason": "start a project",
                "secret-name-77": true,
            }),
            vec!["path", "content", "expect_sha", "allow_shrink", "reason"],
        ),
    ];
    for (tool, args, allowed) in cases {
        let f = failed(call(&s, &writer(), tool, args));
        assert_eq!(
            f.error,
            ToolError::Arguments(ArgProblem::Unknown { allowed }),
            "{tool}"
        );
        assert!(!f.to_json().to_string().contains("secret-name-77"));
    }
    let f = failed(call(&s, &writer(), "kb_status", json!({ "verbose": true })));
    assert_eq!(f.error.to_string(), "this tool takes no arguments");
    assert_eq!(s.commit_count(), before);
}

#[test]
fn missing_required_argument_is_refused() {
    let s = seeded();
    let before = s.commit_count();
    let f = failed(call(&s, &writer(), "kb_read", json!({})));
    assert_eq!(f.error, ToolError::Arguments(ArgProblem::Missing("path")));
    assert_eq!(f.error.to_string(), "missing required argument: path");
    let f = failed(call(
        &s,
        &writer(),
        "kb_append",
        json!({
            "path": "projects/alpha/overview.md",
            "heading": "## Decisions",
            "reason": "record a decision",
        }),
    ));
    assert_eq!(f.error, ToolError::Arguments(ArgProblem::Missing("text")));
    let f = failed(call(
        &s,
        &writer(),
        "kb_move",
        json!({ "from": "projects/alpha/overview.md", "reason": "retire a note" }),
    ));
    assert_eq!(f.error, ToolError::Arguments(ArgProblem::Missing("to")));
    assert_eq!(s.commit_count(), before);
}

#[test]
fn wrong_argument_type_is_refused() {
    let s = seeded();
    let before = s.commit_count();
    let cases = [
        ("kb_read", json!({ "path": 5 }), "path", Kind::Text),
        ("kb_read", json!({ "path": null }), "path", Kind::Text),
        (
            "kb_read",
            json!({ "path": "README.md", "at": ["x"] }),
            "at",
            Kind::Text,
        ),
        (
            "kb_write",
            json!({
                "path": "projects/beta/overview.md",
                "content": "# Beta\n",
                "allow_shrink": "yes",
                "reason": "start a project",
            }),
            "allow_shrink",
            Kind::Flag,
        ),
        (
            "kb_append",
            json!({
                "path": "projects/alpha/overview.md",
                "heading": "## Decisions",
                "text": { "nested": "- x" },
                "reason": "record a decision",
            }),
            "text",
            Kind::Text,
        ),
    ];
    for (tool, args, field, expected) in cases {
        let f = failed(call(&s, &writer(), tool, args));
        assert_eq!(
            f.error,
            ToolError::Arguments(ArgProblem::WrongType { field, expected }),
            "{tool} {field}"
        );
    }
    for args in [json!([1]), json!("path"), json!(3)] {
        let f = failed(call(&s, &writer(), "kb_read", args));
        assert_eq!(f.error, ToolError::Arguments(ArgProblem::NotObject));
    }
    assert_eq!(s.commit_count(), before);
}

#[test]
fn write_tools_require_reason() {
    let s = seeded();
    let before = s.commit_count();
    for tool in [
        "kb_append",
        "kb_edit",
        "kb_replace_section",
        "kb_write",
        "kb_move",
    ] {
        let spec = TOOLS.iter().find(|t| t.name == tool).expect("tool");
        let schema = spec.input_schema();
        let required: Vec<&str> = schema["required"]
            .as_array()
            .expect("required")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(required.contains(&"reason"), "{tool}");
        let mut args = valid_args(tool, &overview_sha());
        args.as_object_mut().expect("object").remove("reason");
        let f = failed(call(&s, &writer(), tool, args));
        assert_eq!(
            f.error,
            ToolError::Arguments(ArgProblem::Missing("reason")),
            "{tool}"
        );
    }
    assert_eq!(s.commit_count(), before);
}

#[test]
fn empty_reason_is_refused() {
    let s = seeded();
    let mut args = valid_args("kb_write", "");
    args["reason"] = json!("   ");
    let f = failed(call(&s, &writer(), "kb_write", args));
    assert_eq!(
        f.error,
        ToolError::Write(WriteError::MissingContext(ContextField::Reason))
    );
}

#[test]
fn input_schemas_are_strict() {
    let want: [(&str, &[&str], &[&str]); 14] = [
        ("kb_status", &[], &[]),
        ("kb_router", &["area"], &[]),
        ("kb_read", &["path", "at", "section"], &["path"]),
        ("kb_find", &["text", "area", "at"], &["text", "area"]),
        (
            "kb_search",
            &["query", "include_logs", "include_proposals"],
            &["query"],
        ),
        ("kb_related", &["path", "section"], &["path", "section"]),
        ("kb_outline", &["path", "at"], &["path"]),
        (
            "kb_history",
            &["path", "since", "until"],
            &["path", "since"],
        ),
        (
            "kb_append",
            &["path", "heading", "text", "reason"],
            &["path", "heading", "text", "reason"],
        ),
        (
            "kb_edit",
            &["path", "expect_sha", "passage", "replacement", "reason"],
            &["path", "expect_sha", "passage", "replacement", "reason"],
        ),
        (
            "kb_replace_section",
            &[
                "path",
                "heading",
                "text",
                "expect_sha",
                "allow_shrink",
                "reason",
            ],
            &["path", "heading", "text", "expect_sha", "reason"],
        ),
        (
            "kb_write",
            &["path", "content", "expect_sha", "allow_shrink", "reason"],
            &["path", "content", "reason"],
        ),
        (
            "kb_move",
            &["from", "to", "reason"],
            &["from", "to", "reason"],
        ),
        (
            "kb_propose",
            &["fact", "source", "stated", "target", "reason"],
            &["fact", "source", "stated", "target", "reason"],
        ),
    ];
    let defs = tool_definitions(Scope::Write);
    assert_eq!(defs.len(), want.len());
    for (def, (name, props, required)) in defs.iter().zip(want) {
        assert_eq!(def.name, name);
        let s = &def.input_schema;
        assert_eq!(s["type"], json!("object"), "{name}");
        assert_eq!(s["additionalProperties"], json!(false), "{name}");
        let mut got: Vec<&str> = s["properties"]
            .as_object()
            .expect("properties")
            .keys()
            .map(String::as_str)
            .collect();
        let mut props = props.to_vec();
        got.sort_unstable();
        props.sort_unstable();
        assert_eq!(got, props, "{name}");
        if required.is_empty() {
            assert!(s.get("required").is_none(), "{name}");
        } else {
            assert_eq!(s["required"], json!(required), "{name}");
        }
        assert!(!def.description.is_empty());
    }
    let write = &defs[11].input_schema["properties"];
    assert_eq!(write["allow_shrink"]["type"], json!("boolean"));
    assert_eq!(write["content"]["type"], json!("string"));
}

#[test]
fn null_arguments_count_as_none() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_router", Value::Null));
    assert_eq!(v["commit"], json!(head(&s).as_str()));
}

// Rules.

#[test]
fn organization_rules_come_first() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    assert_eq!(v["rules"], standard_rules());
    let v = ok(call(&s, &writer(), "kb_read", valid_args("kb_read", "")));
    assert_eq!(v["absolute_rules"], standard_absolute());
    let f = failed(call(
        &s,
        &writer(),
        "kb_read",
        json!({ "path": "nothing.md" }),
    ));
    assert_eq!(f.to_json()["absolute_rules"], standard_absolute());
}

#[test]
fn missing_rule_files_are_skipped() {
    let s = MemoryStore::new();
    seed_files(&s, &[(PREFS_PATH, PREFS), ("a.md", "# A\n")]);
    let v = ok(call(&s, &writer(), "kb_read", json!({ "path": "a.md" })));
    assert_eq!(v["absolute_rules"], short(&[(PREFS_PATH, PREFS_ABS)]));
    let s = MemoryStore::new();
    seed_files(&s, &[("a.md", "# A\n")]);
    let v = ok(call(&s, &writer(), "kb_read", json!({ "path": "a.md" })));
    assert_eq!(v["absolute_rules"], short(&[]));
    let f = failed(call(&s, &writer(), "kb_read", json!({ "path": "b.md" })));
    assert_eq!(
        f.to_json(),
        json!({
            "error": "the file does not exist at that commit",
            "absolute_rules": { "files": [], "left_out_lines": 0 },
        })
    );
}

#[test]
fn other_peoples_rules_are_never_attached() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    let text = v["rules"].to_string();
    assert!(!text.contains("OTHER-PREFS-7c1") && !text.contains("OTHER-ABS-7c1"));
    let f = failed(call(
        &s,
        &writer(),
        "kb_read",
        json!({ "path": "nothing.md" }),
    ));
    assert!(!f.to_json().to_string().contains("OTHER-ABS-7c1"));
}

#[test]
fn error_carries_absolute_rules_only() {
    let s = seeded();
    let errors = [
        failed(call(
            &s,
            &writer(),
            "kb_read",
            json!({ "path": "nothing.md" }),
        )),
        failed(call(&s, &writer(), "kb_no_such_tool", json!({}))),
        failed(call(
            &s,
            &writer(),
            "kb_edit",
            json!({
                "path": "projects/alpha/overview.md",
                "expect_sha": "0".repeat(40),
                "passage": "First decision.",
                "replacement": "x",
                "reason": "stale edit",
            }),
        )),
    ];
    for f in errors {
        let j = f.to_json();
        assert_eq!(keys(&j), vec!["absolute_rules", "error"]);
        assert_eq!(j["absolute_rules"], standard_absolute());
        let text = j.to_string();
        for full in ["ORG-FULL-7c1", "ORG-OTHER-7c1", "PERSONAL-FULL-7c1"] {
            assert!(!text.contains(full), "{full} in {text}");
        }
        assert!(!text.contains(PRECEDENCE));
    }
}

#[test]
fn absolute_rules_are_capped() {
    let mut prefs = String::from("# Preferences\n\n## Absolute rules\n\n");
    for i in 0..30 {
        let line = format!("- absolute rule number {i:02} ");
        prefs.push_str(&format!("{line:.<59}\n"));
    }
    let rules = Rules {
        files: vec![RuleText {
            path: PREFS_PATH.to_owned(),
            text: prefs,
        }],
        ..Rules::default()
    };
    let a = rules.absolute();
    let kept = MAX_ABSOLUTE_BYTES / 60;
    assert_eq!(kept, 16);
    assert_eq!(a.left_out_lines, 30 - kept);
    assert_eq!(a.files.len(), 1);
    assert_eq!(a.files[0].text.lines().count(), kept);
    assert!(a.files[0].text.len() <= MAX_ABSOLUTE_BYTES);
    let last = format!("{:.<59}\n", "- absolute rule number 15 ");
    assert!(a.files[0].text.ends_with(&last));
}

#[test]
fn absolute_section_reading() {
    let org = "# Org\n\n## ABSOLUTE RULES\n\n- one\n\n### Detail\n\n- two\n\n## Next\n\n- not this\n\n```\n## Absolute rules\n- not code\n```\n### Absolute rules\n\n- not level three\n";
    let prefs = "# Mine\n\n## Absolute rules\n- three\n## Absolute rules\n\n- four\n";
    let rules = Rules {
        files: vec![
            RuleText {
                path: ORG_PATH.to_owned(),
                text: org.to_owned(),
            },
            RuleText {
                path: PREFS_PATH.to_owned(),
                text: prefs.to_owned(),
            },
            RuleText {
                path: "users/x/preferences.md".to_owned(),
                text: "# None here\n".to_owned(),
            },
        ],
        ..Rules::default()
    };
    let a = rules.absolute();
    assert_eq!(
        a,
        AbsoluteRules {
            files: vec![
                RuleText {
                    path: ORG_PATH.to_owned(),
                    text: "- one\n\n### Detail\n\n- two\n".to_owned(),
                },
                RuleText {
                    path: PREFS_PATH.to_owned(),
                    text: "- three\n\n- four\n".to_owned(),
                },
            ],
            left_out_lines: 0,
            unreadable: Vec::new(),
        }
    );
}

#[test]
fn success_carries_full_rules() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    assert_eq!(v["rules"], standard_rules());
    let v = ok(call(&s, &writer(), "kb_read", valid_args("kb_read", "")));
    assert_eq!(v["absolute_rules"], standard_absolute());
    assert!(v.get("rules").is_none(), "{v}");
    for tool in [
        "kb_append",
        "kb_edit",
        "kb_replace_section",
        "kb_write",
        "kb_move",
    ] {
        let s = seeded();
        let v = ok(call(&s, &writer(), tool, valid_args(tool, &overview_sha())));
        assert_eq!(v["absolute_rules"], standard_absolute(), "{tool}");
        assert!(v.get("rules").is_none(), "{tool}");
    }
}

// The router.

#[test]
fn router_assembles_areas_in_order() {
    let s = seeded();
    let h = head(&s);
    let v = ok(call(&s, &reader(), "kb_router", json!({})));
    assert_eq!(
        v,
        json!({
            "commit": h.as_str(),
            "routers": [
                { "path": "README.md", "content": ROOT },
                { "path": "projects/README.md", "content": PROJECTS },
                { "path": "users/sample-user/README.md", "content": MINE },
            ],
            "rules": standard_rules(),
        })
    );
}

#[test]
fn router_reports_missing_area() {
    let s = MemoryStore::new();
    seed_files(&s, &[("README.md", ROOT)]);
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    assert_eq!(
        v["routers"],
        json!([
            { "path": "README.md", "content": ROOT },
            { "path": "projects/README.md", "missing": true },
            { "path": "users/sample-user/README.md", "missing": true },
        ])
    );
    let empty = MemoryStore::new();
    let v = ok(call(&empty, &writer(), "kb_router", json!({})));
    assert_eq!(
        v["routers"][0],
        json!({ "path": "README.md", "missing": true })
    );
}

#[test]
fn router_reads_everything_at_one_commit() {
    let s = seeded();
    let h0 = head(&s);
    let churn = Churn::new(
        s,
        &[
            ORG_PATH,
            PREFS_PATH,
            "README.md",
            "projects/README.md",
            "users/sample-user/README.md",
        ],
    );
    let v = ok(call(&churn, &writer(), "kb_router", json!({})));
    assert_ne!(head(&churn), h0, "the head must have moved during the call");
    assert_eq!(v["commit"], json!(h0.as_str()));
    assert_eq!(
        v["routers"],
        json!([
            { "path": "README.md", "content": ROOT },
            { "path": "projects/README.md", "content": PROJECTS },
            { "path": "users/sample-user/README.md", "content": MINE },
        ])
    );
    assert_eq!(v["rules"], standard_rules());
}

#[test]
fn router_shows_only_callers_own_area() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    let paths: Vec<&str> = v["routers"]
        .as_array()
        .expect("routers")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert_eq!(
        paths,
        vec![
            "README.md",
            "projects/README.md",
            "users/sample-user/README.md"
        ]
    );
    let text = v.to_string();
    assert!(!text.contains("OTHER-ROUTER-7c1"));
    assert!(!text.contains("users/other-user"));
}

#[test]
fn router_without_area_keeps_the_version_one_shape() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    assert!(v.get("areas").is_none());
    assert_eq!(v["routers"].as_array().expect("routers").len(), 3);
}

#[test]
fn router_with_area_returns_only_that_router_the_rules_and_the_list() {
    let s = seeded();
    let h = head(&s);
    for (area, path, content) in [
        ("root", "README.md", ROOT),
        ("projects", "projects/README.md", PROJECTS),
        ("users/sample-user", "users/sample-user/README.md", MINE),
    ] {
        let v = ok(call(&s, &reader(), "kb_router", json!({ "area": area })));
        assert_eq!(
            v,
            json!({
                "commit": h.as_str(),
                "routers": [{ "path": path, "content": content }],
                "areas": ["root", "projects", "users/sample-user"],
                "rules": standard_rules(),
            }),
            "{area}"
        );
    }
}

#[test]
fn router_area_never_reaches_another_persons_folder() {
    let s = seeded_private();
    for area in [
        "users/other-user",
        "users/other-user/personal",
        "users/other-user/README.md",
        "users/",
        "users",
        "Root",
        "",
        "../users/other-user",
    ] {
        let f = failed(call(&s, &writer(), "kb_router", json!({ "area": area })));
        assert_eq!(f.error, ToolError::Arguments(ArgProblem::BadArea), "{area}");
        let text = f.to_json().to_string();
        assert!(!text.contains("OTHER-ROUTER-7c1"), "{area}");
        assert!(!text.contains("other-user"), "{area}");
    }
    let v = ok(call(
        &s,
        &writer(),
        "kb_router",
        json!({ "area": "projects" }),
    ));
    assert!(!v.to_string().contains("other-user"));
}

#[test]
fn router_area_must_be_text() {
    let s = seeded();
    let f = failed(call(&s, &writer(), "kb_router", json!({ "area": 3 })));
    assert!(matches!(
        f.error,
        ToolError::Arguments(ArgProblem::WrongType { field: "area", .. })
    ));
}

#[test]
fn router_area_reports_a_missing_router() {
    let s = MemoryStore::new();
    seed_files(&s, &[("README.md", ROOT)]);
    let v = ok(call(
        &s,
        &writer(),
        "kb_router",
        json!({ "area": "projects" }),
    ));
    assert_eq!(
        v["routers"],
        json!([{ "path": "projects/README.md", "missing": true }])
    );
}

// kb_read.

#[test]
fn read_returns_file_sha_commit_and_rules() {
    let s = seeded();
    let h = head(&s);
    let v = ok(call(&s, &reader(), "kb_read", valid_args("kb_read", "")));
    assert_eq!(
        v,
        json!({
            "path": "projects/alpha/overview.md",
            "commit": h.as_str(),
            "rules_commit": h.as_str(),
            "sha": overview_sha(),
            "content": OVERVIEW,
            "absolute_rules": standard_absolute(),
        })
    );
}

#[test]
fn read_at_an_old_commit() {
    let s = seeded();
    let old = head(&s);
    let new_org = format!("{ORG}\n## Absolute rules\n\n- Newer absolute NEWER-ABS-7c1.\n");
    let new_prefs = "# Preferences\n\nChanged later.\n";
    let new_head = seed_files(
        &s,
        &[
            (ORG_PATH, new_org.as_str()),
            (PREFS_PATH, new_prefs),
            ("projects/alpha/overview.md", "# Alpha\n\nRewritten.\n"),
        ],
    );
    let v = ok(call(
        &s,
        &writer(),
        "kb_read",
        json!({ "path": "projects/alpha/overview.md", "at": old.as_str() }),
    ));
    // The file is read at the old commit, the rules at the head, so a
    // newer absolute rule is never missing.
    assert_eq!(v["commit"], json!(old.as_str()));
    assert_eq!(v["rules_commit"], json!(new_head.as_str()));
    assert_eq!(v["content"], json!(OVERVIEW));
    assert_eq!(v["sha"], json!(overview_sha()));
    // The new preferences have no absolute rules section, so their body
    // stands in for it.
    let newer = short(&[
        (
            ORG_PATH,
            "- Organization absolute ORG-ABS-7c1.\n\n- Newer absolute NEWER-ABS-7c1.\n",
        ),
        (PREFS_PATH, "Changed later.\n"),
    ]);
    assert_eq!(v["absolute_rules"], newer);
    assert!(v["absolute_rules"].to_string().contains("NEWER-ABS-7c1"));
    let v = ok(call(&s, &writer(), "kb_read", valid_args("kb_read", "")));
    assert_eq!(v["commit"], json!(new_head.as_str()));
    assert_eq!(v["rules_commit"], json!(new_head.as_str()));
    assert_eq!(v["absolute_rules"], newer);
}

#[test]
fn read_rules_and_file_at_same_commit() {
    let s = seeded();
    let h0 = head(&s);
    let churn = Churn::new(s, &[ORG_PATH, PREFS_PATH, "projects/alpha/overview.md"]);
    let v = ok(call(
        &churn,
        &writer(),
        "kb_read",
        valid_args("kb_read", ""),
    ));
    assert_ne!(head(&churn), h0, "the head must have moved during the call");
    assert_eq!(v["commit"], json!(h0.as_str()));
    assert_eq!(v["rules_commit"], json!(h0.as_str()));
    assert_eq!(v["content"], json!(OVERVIEW));
    assert_eq!(v["absolute_rules"], standard_absolute());
}

#[test]
fn read_checks_path() {
    let s = seeded();
    let cases = [
        ("../x.md", ReadRule::DotSegment),
        (".github/workflows/ci.md", ReadRule::DotSegment),
        ("notes/a.txt", ReadRule::NotMarkdown),
        ("Notes/a.MD", ReadRule::NotMarkdown),
        ("/README.md", ReadRule::EmptySegment),
        ("notes\\a.md", ReadRule::Backslash),
        ("notes/a\u{0}.md", ReadRule::Control),
    ];
    for (path, rule) in cases {
        let f = failed(call(&s, &writer(), "kb_read", json!({ "path": path })));
        assert_eq!(f.error, ToolError::InvalidPath(rule), "{path}");
    }
}

#[test]
fn read_refuses_malformed_commit() {
    let s = seeded();
    let upper = "A".repeat(40);
    let short = "a".repeat(39);
    let long = "a".repeat(41);
    let slash = format!("{}/x", "a".repeat(38));
    for at in [
        "HEAD",
        "main",
        "",
        upper.as_str(),
        short.as_str(),
        long.as_str(),
        slash.as_str(),
    ] {
        let f = failed(call(
            &s,
            &writer(),
            "kb_read",
            json!({ "path": "README.md", "at": at }),
        ));
        assert_eq!(f.error, ToolError::Arguments(ArgProblem::BadCommit), "{at}");
    }
}

#[test]
fn read_reports_missing_file_and_commit() {
    let s = seeded();
    let f = failed(call(
        &s,
        &writer(),
        "kb_read",
        json!({ "path": "nothing.md" }),
    ));
    assert_eq!(f.error, ToolError::FileNotFound);
    for unknown in ["0".repeat(40), "0".repeat(64)] {
        let f = failed(call(
            &s,
            &writer(),
            "kb_read",
            json!({ "path": "README.md", "at": unknown }),
        ));
        assert_eq!(f.error, ToolError::CommitNotFound);
        assert_eq!(f.error.to_string(), "the commit does not exist");
    }
}

#[test]
fn read_opens_archive() {
    let s = seeded();
    let v = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "archive/old.md" }),
    ));
    assert_eq!(v["content"], json!(OLD));
}

// kb_status.

#[test]
fn status_success_carries_no_rules() {
    let s = seeded();
    let h = head(&s);
    let v = ok(call(&s, &reader(), "kb_status", json!({})));
    assert_eq!(
        v,
        json!({
            "build": BUILD,
            "credential_set": true,
            "credential_bytes": CREDENTIAL.len(),
            "head": h.as_str(),
        })
    );
    let text = v.to_string();
    for m in MARKERS {
        assert!(!text.contains(m), "{m} in {text}");
    }
}

#[test]
fn status_errors_carry_no_rules() {
    let s = seeded();
    let no_head = NoHead { inner: seeded() };
    let failures = [
        failed(call(&s, &reader(), "kb_status", json!({ "verbose": true }))),
        failed(call(&s, &writer(), "kb_status", json!([1]))),
        failed(call(&no_head, &writer(), "kb_status", json!({}))),
    ];
    for f in failures {
        assert_eq!(f.absolute_rules, None, "{:?}", f.error);
        assert_eq!(keys(&f.to_json()), vec!["error"]);
        let text = f.to_json().to_string();
        for m in MARKERS {
            assert!(!text.contains(m), "{m} in {text}");
        }
    }
}

#[test]
fn status_never_returns_credential_value() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_status", Value::Null));
    assert!(!v.to_string().contains(CREDENTIAL));
    assert_eq!(v["credential_bytes"], json!(28));
    assert_eq!(CREDENTIAL.len(), 28);
}

#[test]
fn status_without_credential() {
    let s = seeded();
    for credential in [None, Some(Secret::new(""))] {
        let info = ServerInfo {
            build: BUILD.to_owned(),
            credential,
            find_plan: Default::default(),
            today: Some("2026-12-14".to_owned()),
        };
        let v = block_on(dispatch(&s, &info, &reader(), "kb_status", &json!({}))).expect("status");
        assert_eq!(v["credential_set"], json!(false));
        assert_eq!(v["credential_bytes"], json!(0));
    }
}

// The write tools.

fn commit_message(s: &MemoryStore, v: &Value) -> String {
    let id = CommitId::new(v["commit"].as_str().expect("commit"));
    s.message(&id).expect("message")
}

#[test]
fn append_tool_commits_and_reports() {
    let s = seeded();
    let before = head(&s);
    let v = ok(call(
        &s,
        &writer(),
        "kb_append",
        valid_args("kb_append", ""),
    ));
    let after = head(&s);
    assert_ne!(after, before);
    let content = at_head(&s, "projects/alpha/overview.md").expect("file");
    assert_eq!(
        content,
        "# Alpha\n\nAlpha text OVERVIEW-7c1.\n\n## Decisions\n\n- First decision.\n- Second decision.\n"
    );
    assert_eq!(
        v,
        json!({
            "commit": after.as_str(),
            "path": "projects/alpha/overview.md",
            "sha": BlobSha::of(&content).as_str(),
            "absolute_rules": standard_absolute(),
        })
    );
    assert_eq!(
        commit_message(&s, &v),
        "kb append projects/alpha/overview.md\n\nReason: record a decision\nClient: test-client\nSession: test-session-0001\n"
    );
}

#[test]
fn edit_tool_commits_and_reports() {
    let s = seeded();
    let v = ok(call(
        &s,
        &writer(),
        "kb_edit",
        valid_args("kb_edit", &overview_sha()),
    ));
    let content = at_head(&s, "projects/alpha/overview.md").expect("file");
    assert!(content.contains("- First decision, confirmed.\n"));
    assert_eq!(
        v,
        json!({
            "commit": head(&s).as_str(),
            "path": "projects/alpha/overview.md",
            "sha": BlobSha::of(&content).as_str(),
            "absolute_rules": standard_absolute(),
        })
    );
    assert!(
        commit_message(&s, &v)
            .starts_with("kb edit projects/alpha/overview.md\n\nReason: confirm a decision\n")
    );
}

#[test]
fn write_tool_creates_and_replaces() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_write", valid_args("kb_write", "")));
    assert_eq!(
        v,
        json!({
            "commit": head(&s).as_str(),
            "path": "projects/beta/overview.md",
            "sha": BlobSha::of("# Beta\n").as_str(),
            "absolute_rules": standard_absolute(),
        })
    );
    let f = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({
            "path": "projects/alpha/overview.md",
            "content": "# A\n",
            "expect_sha": overview_sha(),
            "reason": "shorten",
        }),
    ));
    assert_eq!(
        f.error,
        ToolError::Write(WriteError::Shrink {
            old_bytes: OVERVIEW.len(),
            new_bytes: 4,
        })
    );
    let v = ok(call(
        &s,
        &writer(),
        "kb_write",
        json!({
            "path": "projects/alpha/overview.md",
            "content": "# A\n",
            "expect_sha": overview_sha(),
            "allow_shrink": true,
            "reason": "shorten",
        }),
    ));
    assert_eq!(v["sha"], json!(BlobSha::of("# A\n").as_str()));
    assert_eq!(
        at_head(&s, "projects/alpha/overview.md").as_deref(),
        Some("# A\n")
    );
    let f = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({ "path": "projects/alpha/overview.md", "content": "# B\n", "reason": "replace" }),
    ));
    assert_eq!(f.error, ToolError::Write(WriteError::ShaRequired));
}

#[test]
fn move_tool_commits_and_reports() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_move", valid_args("kb_move", "")));
    assert_eq!(
        v,
        json!({
            "commit": head(&s).as_str(),
            "path": "archive/alpha-overview.md",
            "sha": overview_sha(),
            "absolute_rules": standard_absolute(),
        })
    );
    assert_eq!(at_head(&s, "projects/alpha/overview.md"), None);
    assert!(commit_message(&s, &v).starts_with(
        "kb move projects/alpha/overview.md to archive/alpha-overview.md\n\nReason: retire a note\n"
    ));
}

#[test]
fn write_tool_errors_carry_absolute_rules() {
    let s = seeded();
    let before = s.commit_count();
    let f = failed(call(
        &s,
        &writer(),
        "kb_append",
        json!({
            "path": "archive/old.md",
            "heading": "# Old note OLD-7c1",
            "text": "- more",
            "reason": "add to the archive",
        }),
    ));
    assert_eq!(f.error, ToolError::Write(WriteError::Archive));
    assert_eq!(
        f.to_json(),
        json!({
            "error": "files in an archive folder can only be moved, not changed",
            "absolute_rules": standard_absolute(),
        })
    );
    assert_eq!(s.commit_count(), before);
}

#[test]
fn write_rules_come_from_new_commit() {
    let s = seeded();
    let new_prefs = format!(
        "{PREFS}- Newer personal NEW-PREF-7c1.\n\n## Language\n\nAnswer in short points.\n"
    );
    let v = ok(call(
        &s,
        &writer(),
        "kb_write",
        json!({
            "path": PREFS_PATH,
            "content": new_prefs,
            "expect_sha": BlobSha::of(PREFS).as_str(),
            "reason": "add a preference",
        }),
    ));
    let newer = format!("{PREFS_ABS}- Newer personal NEW-PREF-7c1.\n");
    assert_eq!(
        v["absolute_rules"],
        short(&[(ORG_PATH, ORG_ABS), (PREFS_PATH, newer.as_str())])
    );
}

// Debug output.

#[test]
fn debug_of_secret_hides_value() {
    let d = format!("{:?}", server());
    assert!(!d.contains(CREDENTIAL), "{d}");
    assert!(d.contains("28 bytes"), "{d}");
}

#[test]
fn debug_of_tool_types_hides_rules() {
    let s = seeded();
    let rules = block_on(Rules::read(&s, &head(&s), &writer())).expect("rules");
    let failure = failed(call(
        &s,
        &writer(),
        "kb_read",
        json!({ "path": "nothing.md" }),
    ));
    let router = Router {
        commit: head(&s),
        rules: rules.clone(),
        areas: vec![AreaRouter {
            path: "README.md".to_owned(),
            content: Some(ROOT.to_owned()),
            reason: None,
        }],
    };
    for d in [
        format!("{rules:?}"),
        format!("{:?}", rules.absolute()),
        format!("{failure:?}"),
        format!("{router:?}"),
    ] {
        for m in MARKERS {
            assert!(!d.contains(m), "{m} in {d}");
        }
        assert!(d.contains("bytes"), "{d}");
    }
}

// Review of slice 3: test stores.

/// Wraps the in memory store and counts every storage call.
struct Counting {
    inner: MemoryStore,
    calls: Cell<u32>,
    histories: Cell<u32>,
}

impl Counting {
    fn new(inner: MemoryStore) -> Self {
        Self {
            inner,
            calls: Cell::new(0),
            histories: Cell::new(0),
        }
    }

    fn tick(&self) {
        self.calls.set(self.calls.get() + 1);
    }
}

impl Storage for Counting {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.tick();
        self.inner.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        self.tick();
        self.inner.read(at, path).await
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.tick();
        self.inner.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        self.tick();
        self.inner.commit(parent, changes, message).await
    }

    async fn history(
        &self,
        at: &CommitId,
        query: &crate::storage::HistoryQuery<'_>,
    ) -> Result<Vec<crate::storage::CommitInfo>, StorageError> {
        self.tick();
        self.histories.set(self.histories.get() + 1);
        self.inner.history(at, query).await
    }
}

const READ_FAILURE: StorageError = StorageError::Adapter {
    what: "test read failure",
    status: None,
};

const HEAD_FAILURE: StorageError = StorageError::Adapter {
    what: "test head failure",
    status: None,
};

/// Wraps the in memory store. After each commit, the next `per_commit`
/// reads fail.
struct ReadsFailAfterCommit {
    inner: MemoryStore,
    per_commit: u32,
    left: Cell<u32>,
}

impl Storage for ReadsFailAfterCommit {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.inner.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        if self.left.get() > 0 {
            self.left.set(self.left.get() - 1);
            return Err(READ_FAILURE);
        }
        self.inner.read(at, path).await
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.inner.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        let r = self.inner.commit(parent, changes, message).await;
        if r.is_ok() {
            self.left.set(self.per_commit);
        }
        r
    }
}

/// Wraps the in memory store. The head can never be read.
struct NoHead {
    inner: MemoryStore,
}

impl Storage for NoHead {
    async fn head(&self) -> Result<CommitId, StorageError> {
        Err(HEAD_FAILURE)
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        self.inner.read(at, path).await
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.inner.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        self.inner.commit(parent, changes, message).await
    }
}

// Review of slice 3, finding 1: rules/ and other people's folders are not
// writable through the server.

/// The refusal for a protected path, as Debug text, so these tests
/// compiled before the variant existed.
const PROTECTED: &str = "Protected";

/// Calls `tool` with each set of arguments and checks that every call is
/// refused as protected with one and the same error response, whether the
/// target exists or not, and that nothing was committed.
fn all_refused_as_protected(s: &MemoryStore, tool: &str, cases: &[Value]) {
    let before = s.commit_count();
    let h = head(s);
    let mut first: Option<Value> = None;
    for args in cases {
        let f = failed(call(s, &writer(), tool, args.clone()));
        assert_eq!(format!("{:?}", f.error), PROTECTED, "{tool} {args}");
        let j = f.to_json();
        assert_eq!(keys(&j), vec!["absolute_rules", "error"], "{tool}");
        assert_eq!(j["absolute_rules"], standard_absolute(), "{tool}");
        match &first {
            None => first = Some(j),
            Some(one) => assert_eq!(&j, one, "{tool} {args}"),
        }
    }
    assert_eq!(s.commit_count(), before, "{tool}");
    assert_eq!(head(s), h, "{tool}");
}

fn org_sha() -> String {
    BlobSha::of(ORG).as_str().to_owned()
}

fn other_prefs_sha() -> String {
    BlobSha::of(OTHER_PREFS).as_str().to_owned()
}

#[test]
fn write_tools_refuse_rules_folder() {
    let s = seeded();
    // rules/org.md exists, rules/x.md does not: the answer is the same.
    for path in [ORG_PATH, "rules/x.md"] {
        all_refused_as_protected(
            &s,
            "kb_write",
            &[
                json!({
                    "path": path,
                    "content": "# Planted\n\n## Absolute rules\n\n- Planted rule.\n",
                    "expect_sha": org_sha(),
                    "allow_shrink": true,
                    "reason": "plant a rule",
                }),
                json!({
                    "path": path,
                    "content": "# Planted\n",
                    "reason": "plant a rule",
                }),
            ],
        );
        all_refused_as_protected(
            &s,
            "kb_append",
            &[json!({
                "path": path,
                "heading": "## Absolute rules",
                "text": "- Planted rule.",
                "reason": "plant a rule",
            })],
        );
        all_refused_as_protected(
            &s,
            "kb_edit",
            &[json!({
                "path": path,
                "expect_sha": org_sha(),
                "passage": "Organization absolute",
                "replacement": "Planted absolute",
                "reason": "plant a rule",
            })],
        );
    }
    let f1 = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({ "path": ORG_PATH, "content": "# Planted\n", "reason": "plant a rule" }),
    ));
    let f2 = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({ "path": "rules/x.md", "content": "# Planted\n", "reason": "plant a rule" }),
    ));
    assert_eq!(f1.to_json(), f2.to_json());
    assert_eq!(at_head(&s, ORG_PATH).as_deref(), Some(ORG));
    assert_eq!(at_head(&s, "rules/x.md"), None);
}

#[test]
fn write_tools_refuse_other_users_folders() {
    let s = seeded();
    for path in [
        "users/other-user/preferences.md",
        "users/other-user/notes.md",
        "users/other-user/README.md",
    ] {
        all_refused_as_protected(
            &s,
            "kb_write",
            &[
                json!({
                    "path": path,
                    "content": "# Planted\n\n## Absolute rules\n\n- Planted rule.\n",
                    "expect_sha": other_prefs_sha(),
                    "allow_shrink": true,
                    "reason": "plant a rule",
                }),
                json!({
                    "path": path,
                    "content": "# Planted\n",
                    "reason": "plant a rule",
                }),
            ],
        );
        all_refused_as_protected(
            &s,
            "kb_append",
            &[json!({
                "path": path,
                "heading": "## Absolute rules",
                "text": "- Planted rule.",
                "reason": "plant a rule",
            })],
        );
        all_refused_as_protected(
            &s,
            "kb_edit",
            &[json!({
                "path": path,
                "expect_sha": other_prefs_sha(),
                "passage": "OTHER-ABS-7c1",
                "replacement": "Planted",
                "reason": "plant a rule",
            })],
        );
    }
    let f1 = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({
            "path": "users/other-user/preferences.md",
            "content": "# Planted\n",
            "reason": "plant a rule",
        }),
    ));
    let f2 = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({
            "path": "users/other-user/notes.md",
            "content": "# Planted\n",
            "reason": "plant a rule",
        }),
    ));
    assert_eq!(f1.to_json(), f2.to_json());
    assert_eq!(
        at_head(&s, "users/other-user/preferences.md").as_deref(),
        Some(OTHER_PREFS)
    );
    assert_eq!(at_head(&s, "users/other-user/notes.md"), None);
}

#[test]
fn move_refuses_protected_source() {
    let s = seeded();
    all_refused_as_protected(
        &s,
        "kb_move",
        &[
            json!({ "from": ORG_PATH, "to": "projects/org-copy.md", "reason": "move a rule file" }),
            json!({ "from": "rules/x.md", "to": "projects/org-copy.md", "reason": "move a rule file" }),
            json!({
                "from": "users/other-user/preferences.md",
                "to": "users/sample-user/taken.md",
                "reason": "take a rule file",
            }),
            json!({
                "from": "users/other-user/notes.md",
                "to": "users/sample-user/taken.md",
                "reason": "take a rule file",
            }),
        ],
    );
    assert_eq!(at_head(&s, ORG_PATH).as_deref(), Some(ORG));
    assert_eq!(
        at_head(&s, "users/other-user/preferences.md").as_deref(),
        Some(OTHER_PREFS)
    );
}

#[test]
fn move_refuses_protected_destination() {
    let s = seeded();
    seed_files(
        &s,
        &[(
            "projects/planted.md",
            "# Planted\n\n## Absolute rules\n\n- Planted rule.\n",
        )],
    );
    all_refused_as_protected(
        &s,
        "kb_move",
        &[
            json!({ "from": "projects/planted.md", "to": ORG_PATH, "reason": "plant a rule" }),
            json!({ "from": "projects/planted.md", "to": "rules/x.md", "reason": "plant a rule" }),
            json!({
                "from": "projects/planted.md",
                "to": "users/other-user/preferences.md",
                "reason": "plant a rule",
            }),
            json!({
                "from": "projects/planted.md",
                "to": "users/other-user/notes.md",
                "reason": "plant a rule",
            }),
        ],
    );
    assert_eq!(at_head(&s, "rules/x.md"), None);
    assert_eq!(at_head(&s, "users/other-user/notes.md"), None);
}

#[test]
fn own_folder_stays_writable() {
    let s = seeded();
    let v = ok(call(
        &s,
        &writer(),
        "kb_append",
        json!({
            "path": PREFS_PATH,
            "heading": "## Absolute rules",
            "text": "- Answer in short points.",
            "reason": "add a preference",
        }),
    ));
    let prefs = at_head(&s, PREFS_PATH).expect("prefs");
    assert!(prefs.ends_with("- Personal absolute PERSONAL-ABS-7c1.\n- Answer in short points.\n"));
    assert_eq!(v["sha"], json!(BlobSha::of(&prefs).as_str()));
    ok(call(
        &s,
        &writer(),
        "kb_edit",
        json!({
            "path": PREFS_PATH,
            "expect_sha": BlobSha::of(&prefs).as_str(),
            "passage": "short points",
            "replacement": "short plain points",
            "reason": "refine a preference",
        }),
    ));
    ok(call(
        &s,
        &writer(),
        "kb_write",
        json!({
            "path": "users/sample-user/stack.md",
            "content": "# Stack\n",
            "reason": "start a note",
        }),
    ));
    ok(call(
        &s,
        &writer(),
        "kb_move",
        json!({
            "from": "users/sample-user/stack.md",
            "to": "users/sample-user/archive/stack.md",
            "reason": "retire a note",
        }),
    ));
    assert_eq!(
        at_head(&s, "users/sample-user/archive/stack.md").as_deref(),
        Some("# Stack\n")
    );
}

// Finding 2: the organization comes first, and each file has its own cap.

#[test]
fn absolute_cap_keeps_organization_first() {
    let long = format!("- {}", "o".repeat(898));
    let short = format!("- {}", "p".repeat(198));
    let tiny = "- tiny";
    let personal = format!("- {}", "q".repeat(18));
    assert_eq!((long.len(), short.len(), personal.len()), (900, 200, 20));
    let rules = Rules {
        files: vec![
            RuleText {
                path: ORG_PATH.to_owned(),
                text: format!("# Org\n\n## Absolute rules\n\n{long}\n{short}\n{tiny}\n"),
            },
            RuleText {
                path: PREFS_PATH.to_owned(),
                text: format!("# Mine\n\n## Absolute rules\n\n{personal}\n"),
            },
        ],
        ..Rules::default()
    };
    // The tiny line would fit, but no line is kept after one left out. The
    // personal file has its own cap, so it loses nothing.
    let a = rules.absolute();
    assert_eq!(a.left_out_lines, 2);
    assert_eq!(
        a.files,
        vec![
            RuleText {
                path: ORG_PATH.to_owned(),
                text: format!("{long}\n"),
            },
            RuleText {
                path: PREFS_PATH.to_owned(),
                text: format!("{personal}\n"),
            },
        ]
    );
}

/// `count` rule lines of 60 bytes each, line end included.
fn lines_of_sixty(count: usize) -> String {
    (0..count)
        .map(|i| format!("{:.<59}\n", format!("- rule number {i:02} ")))
        .collect()
}

#[test]
fn absolute_cap_is_per_file() {
    let file = |path: &str| RuleText {
        path: path.to_owned(),
        text: format!("# Rules\n\n## Absolute rules\n\n{}", lines_of_sixty(20)),
    };
    let a = Rules {
        files: vec![file(ORG_PATH), file(PREFS_PATH)],
        ..Rules::default()
    }
    .absolute();
    // 16 lines of 60 bytes fit under 1000, in each file.
    let kept: Vec<(&str, &str)> = a
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.text.as_str()))
        .collect();
    let want = lines_of_sixty(16);
    assert_eq!(
        kept,
        vec![(ORG_PATH, want.as_str()), (PREFS_PATH, want.as_str())]
    );
    assert_eq!(a.left_out_lines, 8);
}

#[test]
fn absolute_fallback_has_a_smaller_cap() {
    // 5 lines of 60 bytes are exactly 300 bytes.
    for text in [
        format!("# Mine\n\n## Style\n\n{}", lines_of_sixty(8)),
        format!("# Mine\n\n{}", lines_of_sixty(8)),
    ] {
        let a = absolute_of(&text);
        assert_eq!(a.files.len(), 1);
        assert_eq!(a.files[0].text, lines_of_sixty(5));
        assert_eq!(a.left_out_lines, 3);
    }
}

#[test]
fn absolute_first_line_over_the_cap_is_cut() {
    // Two bytes a letter and an odd number of bytes before the line end,
    // so a cut at the byte limit would split a letter.
    let letter = "\u{0627}";
    let line = letter.repeat(600);
    for (text, letters) in [
        (format!("# Mine\n\n{line}\n- next\n"), 149),
        (format!("# Mine\n\n## Style\n\n{line}\n- next\n"), 149),
        (
            format!("# Mine\n\n## Absolute rules\n\n{line}\n- next\n"),
            499,
        ),
    ] {
        let a = absolute_of(&text);
        let got = a.files.first().map(|f| f.text.clone());
        assert_eq!(got, Some(format!("{}\n", letter.repeat(letters))));
        // The cut line and the one after it.
        assert_eq!(a.left_out_lines, 2);
    }
}

#[test]
fn absolute_fallback_keeps_text_before_the_first_heading() {
    for (text, want) in [
        (
            "Reply in Arabic.\n\n### Notes\n",
            "Reply in Arabic.\n\n### Notes\n",
        ),
        (
            "---\ntitle: Mine\n---\n\nReply in Arabic.\n\n# Mine\n\n- more\n",
            "Reply in Arabic.\n\n# Mine\n\n- more\n",
        ),
        // The title at the head is not a rule and stays out.
        (
            "---\ntitle: Mine\n---\n# Mine\n\nReply in Arabic.\n",
            "Reply in Arabic.\n",
        ),
    ] {
        assert_eq!(absolute_text(text).as_deref(), Some(want), "{text:?}");
    }
    assert_eq!(absolute_text("# Mine\n"), None);
}

#[test]
fn absolute_section_left_empty_sends_nothing() {
    for text in [
        "# Mine\n\n## Absolute rules\n\n## Style\n\n- not absolute\n",
        "# Mine\n\n## Style\n\n- not absolute\n\n## Absolute rules\n",
    ] {
        let a = absolute_of(text);
        assert_eq!(a, AbsoluteRules::default(), "{text:?}");
    }
}

// Finding 5: a write whose rules cannot be read afterwards, and an error
// when the head cannot be read.

#[test]
fn write_reports_rules_unavailable() {
    let s = ReadsFailAfterCommit {
        inner: seeded(),
        per_commit: 1000,
        left: Cell::new(0),
    };
    let v = ok(call(&s, &writer(), "kb_write", valid_args("kb_write", "")));
    let h = head(&s.inner);
    assert_eq!(
        v,
        json!({
            "commit": h.as_str(),
            "path": "projects/beta/overview.md",
            "sha": BlobSha::of("# Beta\n").as_str(),
            "rules_unavailable": true,
        })
    );
    assert_eq!(
        at_head(&s.inner, "projects/beta/overview.md").as_deref(),
        Some("# Beta\n")
    );
}

#[test]
fn write_attaches_absolute_rules_when_full_rules_fail() {
    let s = ReadsFailAfterCommit {
        inner: seeded(),
        per_commit: 1,
        left: Cell::new(0),
    };
    let v = ok(call(&s, &writer(), "kb_write", valid_args("kb_write", "")));
    let h = head(&s.inner);
    assert_eq!(
        v,
        json!({
            "commit": h.as_str(),
            "path": "projects/beta/overview.md",
            "sha": BlobSha::of("# Beta\n").as_str(),
            "rules_unavailable": true,
            "absolute_rules": standard_absolute(),
        })
    );
}

#[test]
fn error_without_head_carries_empty_absolute_rules() {
    let s = NoHead { inner: seeded() };
    for (tool, args, want) in [
        (
            "kb_read",
            valid_args("kb_read", ""),
            ToolError::Storage(HEAD_FAILURE),
        ),
        ("kb_router", json!({}), ToolError::Storage(HEAD_FAILURE)),
        // The write tools read the rules at the head before writing, so
        // the head failure comes from that read (review of slice 3c).
        (
            "kb_write",
            valid_args("kb_write", ""),
            ToolError::Storage(HEAD_FAILURE),
        ),
    ] {
        let f = failed(call(&s, &writer(), tool, args));
        assert_eq!(f.error, want, "{tool}");
        assert_eq!(f.absolute_rules, Some(AbsoluteRules::default()), "{tool}");
        assert_eq!(
            f.to_json(),
            json!({
                "error": "storage failed: test head failure",
                "absolute_rules": { "files": [], "left_out_lines": 0 },
            }),
            "{tool}"
        );
    }
}

// Finding 6: the commit limits hold through the tool layer.

#[test]
fn tool_layer_enforces_commit_limits() {
    let long = "r".repeat(201);
    let cases = [
        (
            long.as_str(),
            WriteError::ContextTooLong(ContextField::Reason),
        ),
        (
            "line one\u{2028}line two",
            WriteError::ContextControlChar(ContextField::Reason),
        ),
        (
            "ring the bell \u{7}",
            WriteError::ContextControlChar(ContextField::Reason),
        ),
    ];
    for tool in [
        "kb_append",
        "kb_edit",
        "kb_replace_section",
        "kb_write",
        "kb_move",
    ] {
        for (reason, want) in &cases {
            let s = seeded();
            let before = s.commit_count();
            let mut args = valid_args(tool, &overview_sha());
            args["reason"] = json!(reason);
            let f = failed(call(&s, &writer(), tool, args));
            assert_eq!(f.error, ToolError::Write(want.clone()), "{tool} {reason:?}");
            assert_eq!(f.to_json()["absolute_rules"], standard_absolute());
            assert_eq!(s.commit_count(), before, "{tool}");
            assert_eq!(
                at_head(&s, "projects/alpha/overview.md").as_deref(),
                Some(OVERVIEW)
            );
        }
    }
    let s = seeded();
    let mut args = valid_args("kb_write", "");
    args["reason"] = json!("r".repeat(200));
    ok(call(&s, &writer(), "kb_write", args));
}

// Finding 7: the caller's client and session follow the commit rules.

#[test]
fn caller_refuses_bad_client_and_session() {
    let long = "c".repeat(201);
    let cases = [
        ("", "MissingContext"),
        ("   ", "MissingContext"),
        (long.as_str(), "ContextTooLong"),
        ("client\nline", "ContextControlChar"),
        ("client\u{7}", "ContextControlChar"),
        ("client\u{2028}line", "ContextControlChar"),
        ("client\u{202E}name", "ContextControlChar"),
        ("client\u{200B}name", "ContextControlChar"),
    ];
    for (bad, kind) in cases {
        let r = Caller::new(ME, Scope::Write, bad, SESSION);
        assert_eq!(
            format!("{:?}", r.err()),
            format!("Some(Context({kind}(Client)))"),
            "{bad:?}"
        );
        let r = Caller::new(ME, Scope::Read, CLIENT, bad);
        assert_eq!(
            format!("{:?}", r.err()),
            format!("Some(Context({kind}(Session)))"),
            "{bad:?}"
        );
    }
    let fits = "c".repeat(200);
    let c = Caller::new(ME, Scope::Write, &fits, &fits).expect("200 bytes fit");
    let s = seeded();
    let v = ok(call(&s, &c, "kb_write", valid_args("kb_write", "")));
    assert!(commit_message(&s, &v).contains(&format!("Client: {fits}\n")));
}

// Finding 8: the absolute rules heading and where its section ends.

fn absolute_of(text: &str) -> AbsoluteRules {
    Rules {
        files: vec![RuleText {
            path: PREFS_PATH.to_owned(),
            text: text.to_owned(),
        }],
        ..Rules::default()
    }
    .absolute()
}

fn absolute_text(text: &str) -> Option<String> {
    absolute_of(text).files.first().map(|f| f.text.clone())
}

#[test]
fn absolute_heading_forms_are_normalised() {
    for heading in [
        "## Absolute rules",
        "##  Absolute rules",
        "## Absolute   rules",
        "##\tAbsolute rules",
        "## Absolute rules:",
        "## absolute RULES:",
        "  ## Absolute rules  ",
    ] {
        // A section of level 2 comes first, so the fallback to the first
        // section can not give the same answer as the heading.
        let text = format!(
            "# Mine\n\n## First\n\n- first\n\n{heading}\n\n- kept\n\n## Next\n\n- not kept\n"
        );
        assert_eq!(
            absolute_text(&text).as_deref(),
            Some("- kept\n"),
            "{heading:?}"
        );
    }
    for heading in [
        "# Absolute rules",
        "### Absolute rules",
        "## Absolute rules::",
        "## Absolute rulesx",
        "## Absolute",
        "## The absolute rules",
        "## Absolute rules: more",
    ] {
        // Without an absolute rules section the first section of level 2
        // stands in, so put one first: the heading under test is not it.
        let text = format!("# Mine\n\n## First\n\n- first\n\n{heading}\n\n- not kept\n");
        let got = absolute_text(&text).expect("the first section stands in");
        assert!(got.starts_with("- first\n"), "{heading:?}: {got:?}");
    }
}

#[test]
fn absolute_section_ends_at_setext_heading() {
    let level2 =
        "# Mine\n\n## Absolute rules\n\n- one\n\nNext section\n------------\n\n- not this\n";
    assert_eq!(absolute_text(level2).as_deref(), Some("- one\n"));
    let level1 = "# Mine\n\n## Absolute rules\n\n- one\n\nTitle\n=====\n- not this\n";
    assert_eq!(absolute_text(level1).as_deref(), Some("- one\n"));
    let paragraph =
        "## Absolute rules\n\n- one\n\nFirst line of a title\nsecond line of it\n---\n- not this\n";
    assert_eq!(absolute_text(paragraph).as_deref(), Some("- one\n"));
    // A line of dashes after a list item is a thematic break, not a heading.
    let rule = "## Absolute rules\n\n- one\n---\n- two\n";
    assert_eq!(absolute_text(rule).as_deref(), Some("- one\n---\n- two\n"));
    // Inside a fence, text over dashes is code.
    let fenced = "## Absolute rules\n\n- one\n```\ncode\n---\n```\n- two\n";
    assert_eq!(
        absolute_text(fenced).as_deref(),
        Some("- one\n```\ncode\n---\n```\n- two\n")
    );
}

#[test]
fn absolute_unclosed_fence_runs_to_end_under_cap() {
    let mut text = String::from("# Mine\n\n## Absolute rules\n\n- one\n```\n## Not a heading\n");
    for i in 0..30 {
        let line = format!("- fenced line {i:02} ");
        text.push_str(&format!("{line:.<59}\n"));
    }
    let a = absolute_of(&text);
    // 6 + 4 + 17 bytes, then 16 lines of 60 bytes fit under 1000.
    assert_eq!(a.left_out_lines, 14);
    assert_eq!(a.files.len(), 1);
    let kept = &a.files[0].text;
    assert!(kept.starts_with("- one\n```\n## Not a heading\n- fenced line 00 "));
    assert!(kept.len() <= MAX_ABSOLUTE_BYTES);
    assert_eq!(kept.lines().count(), 3 + 16);
}

// Finding 9: text arguments are capped before any storage call.

const MAX_TEXT: usize = 1_048_576;

fn too_long(field: &str) -> String {
    format!("Arguments(TooLong {{ field: {field:?} }})")
}

#[test]
fn text_arguments_are_capped() {
    let over = "x".repeat(MAX_TEXT + 1);
    let cases = [
        ("kb_write", "content"),
        ("kb_append", "text"),
        ("kb_edit", "passage"),
        ("kb_edit", "replacement"),
        ("kb_append", "heading"),
    ];
    let reference = Counting::new(seeded());
    failed(call(&reference, &writer(), "kb_no_such_tool", json!({})));
    let error_calls = reference.calls.get();
    for (tool, field) in cases {
        let s = Counting::new(seeded());
        let before = s.inner.commit_count();
        let mut args = valid_args(tool, &overview_sha());
        args[field] = json!(over);
        let f = failed(call(&s, &writer(), tool, args));
        assert_eq!(format!("{:?}", f.error), too_long(field), "{tool} {field}");
        assert_eq!(
            f.error.to_string(),
            format!("argument {field} is longer than 1048576 bytes")
        );
        assert_eq!(f.to_json()["absolute_rules"], standard_absolute());
        // Only the calls that read the short rules for the error.
        assert_eq!(s.calls.get(), error_calls, "{tool} {field}");
        assert_eq!(s.inner.commit_count(), before);
    }
}

#[test]
fn text_arguments_at_the_cap_are_accepted() {
    let s = seeded();
    // The size limits would refuse these notes first; raise them so this
    // test reaches the argument cap.
    let big = (MAX_TEXT * 4).to_string();
    let limits = crate::limits::default_text()
        .replace("= 16384", &format!("= {big}"))
        .replace("= 32768", &format!("= {big}"))
        .replace("= 8192", &format!("= {big}"));
    seed_files(&s, &[(crate::limits::LIMITS_PATH, limits.as_str())]);
    let mut content = String::from("# Big\n");
    content.push_str(&"a".repeat(MAX_TEXT - content.len() - 1));
    content.push('\n');
    assert_eq!(content.len(), MAX_TEXT);
    let mut args = valid_args("kb_write", "");
    args["content"] = json!(content);
    ok(call(&s, &writer(), "kb_write", args));
    assert_eq!(
        at_head(&s, "projects/beta/overview.md").map(|c| c.len()),
        Some(MAX_TEXT)
    );
    let at_cap = "y".repeat(MAX_TEXT);
    let mut args = valid_args("kb_edit", &overview_sha());
    args["replacement"] = json!(at_cap);
    ok(call(&s, &writer(), "kb_edit", args));
    let mut args = valid_args("kb_append", "");
    args["path"] = json!("projects/beta/overview.md");
    args["heading"] = json!("# Big");
    args["text"] = json!(at_cap);
    ok(call(&s, &writer(), "kb_append", args));
    let mut args = valid_args("kb_edit", "");
    args["expect_sha"] =
        json!(BlobSha::of(&at_head(&s, "projects/alpha/overview.md").expect("file")).as_str());
    args["passage"] = json!(at_cap.replace('y', "z"));
    let f = failed(call(&s, &writer(), "kb_edit", args));
    assert_eq!(f.error, ToolError::Write(WriteError::PassageMissing));
}

// Slice 3b, inbox 006 items 9 and 10: the read rule and other people's
// personal folders.

const OTHER_PRIVATE: &str = "# Diary OTHER-PRIVATE-7c1\n";
const OWN_PRIVATE: &str = "# Own diary OWN-PRIVATE-7c1\n";

/// The standard seed plus private notes of both people and notes whose
/// paths break the write rule.
fn seeded_private() -> MemoryStore {
    let s = seeded();
    seed_files(
        &s,
        &[
            ("users/other-user/personal/diary.md", OTHER_PRIVATE),
            ("users/other-user/personal/deep/more/x.md", OTHER_PRIVATE),
            ("Users/other-user/Personal/a.md", OTHER_PRIVATE),
            ("USERS/other-user/PERSONAL/b.md", OTHER_PRIVATE),
            ("users/other-user/Personal/c.md", OTHER_PRIVATE),
            ("users/Other-User/personal/d.md", OTHER_PRIVATE),
            ("users/Sample-User/personal/e.md", OTHER_PRIVATE),
            ("users/sample-user/personal/own.md", OWN_PRIVATE),
            ("users/sample-user/Personal/deep/own.md", OWN_PRIVATE),
            ("Projects/Alpha/Old Notes.md", OLD),
            ("notes/x.md/y.md", "# Y\n"),
            ("notes/alpha", "plain file\n"),
        ],
    );
    s
}

/// The whole error response of kb_read for `path`, optionally at `at`.
fn read_failure(s: &MemoryStore, c: &Caller, path: &str, at: Option<&str>) -> (ToolError, Value) {
    let mut args = json!({ "path": path });
    if let Some(at) = at {
        args["at"] = json!(at);
    }
    let f = failed(call(s, c, "kb_read", args));
    let j = f.to_json();
    (f.error, j)
}

/// A path the caller may read and that exists at no commit: the baseline
/// every refused read is compared with. It is not itself a refused path,
/// so the baseline goes through the plain read of a missing file.
const READABLE_MISSING: &str = "notes/nothing.md";

/// Asserts that reading each path answers exactly like reading a file that
/// does not exist, in every field, for both scopes.
///
/// The error answer of kb_read does not echo the path (the test checks
/// that its only keys are `error` and `absolute_rules`), so the whole JSON
/// is compared, with nothing left out.
fn all_answer_like_missing(s: &MemoryStore, paths: &[&str], at: Option<&str>, want: ToolError) {
    for c in [reader(), writer()] {
        assert!(c.may_read(READABLE_MISSING));
        let missing = read_failure(s, &c, READABLE_MISSING, at);
        assert_eq!(missing.0, want);
        assert_eq!(keys(&missing.1), vec!["absolute_rules", "error"]);
        for path in paths {
            let got = read_failure(s, &c, path, at);
            assert_eq!(got, missing, "{path}");
            assert!(!got.1.to_string().contains("OTHER-PRIVATE"), "{path}");
        }
    }
}

#[test]
fn read_of_other_personal_answers_like_missing() {
    let s = seeded_private();
    let h = head(&s);
    let paths = [
        "users/other-user/personal/diary.md",
        "users/other-user/personal/deep/more/x.md",
    ];
    all_answer_like_missing(&s, &paths, None, ToolError::FileNotFound);
    all_answer_like_missing(&s, &paths, Some(h.as_str()), ToolError::FileNotFound);
    let (_, j) = read_failure(&s, &reader(), paths[0], None);
    assert_eq!(keys(&j), vec!["absolute_rules", "error"]);
    assert_eq!(j["error"], json!("the file does not exist at that commit"));
    assert_eq!(j["absolute_rules"], standard_absolute());
}

#[test]
fn read_of_other_personal_at_unknown_commit_answers_like_missing() {
    let s = seeded_private();
    let unknown = "0".repeat(40);
    all_answer_like_missing(
        &s,
        &["users/other-user/personal/diary.md"],
        Some(&unknown),
        ToolError::CommitNotFound,
    );
}

#[test]
fn read_of_other_personal_in_other_case_is_refused() {
    let s = seeded_private();
    all_answer_like_missing(
        &s,
        &[
            "Users/other-user/Personal/a.md",
            "USERS/other-user/PERSONAL/b.md",
            "users/other-user/Personal/c.md",
            "users/Other-User/personal/d.md",
            "users/Sample-User/personal/e.md",
        ],
        None,
        ToolError::FileNotFound,
    );
}

#[test]
fn read_of_own_personal_works() {
    let s = seeded_private();
    for path in [
        "users/sample-user/personal/own.md",
        "users/sample-user/Personal/deep/own.md",
    ] {
        let v = ok(call(&s, &reader(), "kb_read", json!({ "path": path })));
        assert_eq!(v["content"], json!(OWN_PRIVATE), "{path}");
        assert_eq!(v["path"], json!(path));
    }
}

#[test]
fn read_outside_personal_is_not_refused() {
    let s = seeded_private();
    let v = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "users/other-user/preferences.md" }),
    ));
    assert_eq!(v["content"], json!(OTHER_PREFS));
    let c = reader();
    for path in [
        "users/other-user/personal.md",
        "users/other-user/notes/personal/x.md",
        "personal/x.md",
        "projects/users/other-user/personal/x.md",
    ] {
        assert!(c.may_read(path), "{path}");
    }
    assert!(!c.may_read("users/other-user/personal/x.md"));
}

#[test]
fn read_of_mixed_case_existing_path_works() {
    let s = seeded_private();
    let v = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "Projects/Alpha/Old Notes.md" }),
    ));
    assert_eq!(v["content"], json!(OLD));
    assert_eq!(v["path"], json!("Projects/Alpha/Old Notes.md"));
    assert_eq!(v["sha"], json!(BlobSha::of(OLD).as_str()));
}

#[test]
fn write_of_mixed_case_path_still_refused() {
    let s = seeded_private();
    let before = s.commit_count();
    let upper = ToolError::Write(WriteError::InvalidPath(PathRule::Uppercase));
    let f = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({ "path": "Projects/Alpha/new.md", "content": "# New\n", "reason": "add" }),
    ));
    assert_eq!(f.error, upper);
    let f = failed(call(
        &s,
        &writer(),
        "kb_edit",
        json!({
            "path": "Projects/Alpha/Old Notes.md",
            "expect_sha": BlobSha::of(OLD).as_str(),
            "passage": "Old note",
            "replacement": "Older note",
            "reason": "edit",
        }),
    ));
    assert_eq!(f.error, upper);
    let f = failed(call(
        &s,
        &writer(),
        "kb_move",
        json!({
            "from": "Projects/Alpha/Old Notes.md",
            "to": "projects/alpha/old-notes.md",
            "reason": "rename",
        }),
    ));
    assert_eq!(f.error, upper);
    assert_eq!(s.commit_count(), before);
}

#[test]
fn write_protection_folds_case() {
    let s = seeded();
    let c = writer();
    for path in [
        "Rules/org.md",
        "RULES/x.md",
        "Users/other-user/x.md",
        "USERS/other-user/preferences.md",
        "users/Sample-User/x.md",
    ] {
        assert!(!c.may_write(path), "{path}");
    }
    assert!(c.may_write("Users/sample-user/x.md"));
    all_refused_as_protected(
        &s,
        "kb_write",
        &[
            json!({ "path": "Rules/org.md", "content": "# Planted\n", "reason": "plant" }),
            json!({ "path": "Users/other-user/preferences.md", "content": "# Planted\n", "reason": "plant" }),
        ],
    );
}

// Slice 3b, inbox 006 item 5: a write onto a folder or under a file says so
// plainly.

fn plain_storage_refusal(f: &ToolFailure, want: StorageError, text: &str) {
    assert_eq!(f.error, ToolError::Write(WriteError::Storage(want)));
    let j = f.to_json();
    assert_eq!(j["error"], json!(text));
    assert_eq!(j["absolute_rules"], standard_absolute());
}

#[test]
fn write_onto_folder_says_destination_is_folder() {
    let s = seeded_private();
    let f = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({ "path": "notes/x.md", "content": "# X\n", "reason": "add" }),
    ));
    plain_storage_refusal(
        &f,
        StorageError::PathIsFolder,
        "the destination is a folder",
    );
}

#[test]
fn move_onto_folder_says_destination_is_folder() {
    let s = seeded_private();
    let f = failed(call(
        &s,
        &writer(),
        "kb_move",
        json!({ "from": "projects/alpha/overview.md", "to": "notes/x.md", "reason": "move" }),
    ));
    plain_storage_refusal(
        &f,
        StorageError::PathIsFolder,
        "the destination is a folder",
    );
}

#[test]
fn write_and_move_under_file_say_parent_is_file() {
    let s = seeded_private();
    let text = "a parent of the destination is a file";
    let f = failed(call(
        &s,
        &writer(),
        "kb_write",
        json!({ "path": "notes/alpha/b.md", "content": "# B\n", "reason": "add" }),
    ));
    plain_storage_refusal(&f, StorageError::ParentIsFile, text);
    let f = failed(call(
        &s,
        &writer(),
        "kb_move",
        json!({ "from": "projects/alpha/overview.md", "to": "notes/alpha/o.md", "reason": "move" }),
    ));
    plain_storage_refusal(&f, StorageError::ParentIsFile, text);
}

// Slice 3b, inbox 006 item 8: kb_append knows ATX headings only.

#[test]
fn append_description_names_atx_headings() {
    let def = TOOLS
        .iter()
        .find(|t| t.name == "kb_append")
        .expect("kb_append");
    assert!(
        def.description
            .contains("Only ATX headings count as section headings: lines that start with #"),
        "{}",
        def.description
    );
    assert!(
        def.description
            .contains("underlined with = or - is not one")
    );
}

// Review of slice 8, finding 1: the reason is kept in plain git history,
// except for encrypted folders, and the model is told so.

#[test]
fn reason_description_says_where_reasons_are_kept() {
    for t in TOOLS.iter().filter(|t| t.writes) {
        let reason = t
            .fields
            .iter()
            .find(|f| f.name == "reason")
            .expect("reason field");
        assert!(
            reason.description.contains("plain git history"),
            "{}: {}",
            t.name,
            reason.description
        );
        assert!(
            reason.description.contains("encrypted folder"),
            "{}: {}",
            t.name,
            reason.description
        );
    }
}

// Slice 3c: a link or a submodule never fails a whole answer.

const NOT_A_FILE_REASON: &str = "not a regular file";

/// The seed with a link at `path`, in a new commit.
fn seeded_with_link(path: &str) -> MemoryStore {
    let s = seeded();
    s.add_link(path);
    s
}

/// kb_router on a store whose router at `bad` is a link: a full answer.
fn router_with_bad(bad: &str) -> Value {
    let s = seeded_with_link(bad);
    ok(call(&s, &writer(), "kb_router", json!({})))
}

#[test]
fn router_file_that_is_a_link_is_reported_missing_with_reason() {
    for (bad, index) in [
        ("README.md", 0),
        ("projects/README.md", 1),
        ("users/sample-user/README.md", 2),
    ] {
        let v = router_with_bad(bad);
        let areas = v["routers"].as_array().expect("routers");
        assert_eq!(areas.len(), 3, "{bad}");
        let expected = [
            json!({ "path": "README.md", "content": ROOT }),
            json!({ "path": "projects/README.md", "content": PROJECTS }),
            json!({ "path": "users/sample-user/README.md", "content": MINE }),
        ];
        for (i, want) in expected.iter().enumerate() {
            if i == index {
                assert_eq!(
                    areas[i],
                    json!({ "path": bad, "missing": true, "reason": NOT_A_FILE_REASON }),
                    "{bad}"
                );
            } else {
                assert_eq!(&areas[i], want, "{bad} area {i}");
            }
        }
        assert_eq!(v["rules"], standard_rules(), "{bad}");
    }
}

#[test]
fn router_reason_never_names_a_link_target() {
    let v = router_with_bad("projects/README.md");
    let text = v.to_string();
    assert_eq!(v["routers"][1]["reason"], NOT_A_FILE_REASON);
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains(".."), "{text}");
}

#[test]
fn plain_missing_router_has_no_reason() {
    let s = MemoryStore::new();
    seed_files(&s, &[("README.md", ROOT)]);
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    assert_eq!(
        v["routers"][1],
        json!({ "path": "projects/README.md", "missing": true })
    );
}

#[test]
fn rule_file_that_is_a_link_is_reported_with_reason() {
    for (bad, kept, kept_text, kept_abs) in [
        (ORG_PATH, PREFS_PATH, PREFS, PREFS_ABS),
        (PREFS_PATH, ORG_PATH, ORG, ORG_ABS),
    ] {
        let s = seeded_with_link(bad);
        let v = ok(call(&s, &writer(), "kb_router", json!({})));
        let mut want = full_rules(&[(kept, kept_text)]);
        want["unreadable"] = json!([{ "path": bad, "missing": true, "reason": NOT_A_FILE_REASON }]);
        assert_eq!(v["rules"], want, "{bad}");
        assert_eq!(
            v["routers"][0],
            json!({ "path": "README.md", "content": ROOT })
        );
        assert_eq!(v["routers"][2]["content"], MINE);
        // kb_read carries the short block, which names the link too.
        let r = ok(call(
            &s,
            &writer(),
            "kb_read",
            json!({ "path": "projects/alpha/overview.md" }),
        ));
        let mut short_want = short(&[(kept, kept_abs)]);
        short_want["unreadable"] =
            json!([{ "path": bad, "missing": true, "reason": NOT_A_FILE_REASON }]);
        assert_eq!(r["absolute_rules"], short_want, "{bad}");
        assert_eq!(r["content"], OVERVIEW);
    }
}

#[test]
fn rule_file_that_is_a_link_does_not_fail_an_error_response() {
    for (bad, kept, kept_abs) in [
        (ORG_PATH, PREFS_PATH, PREFS_ABS),
        (PREFS_PATH, ORG_PATH, ORG_ABS),
    ] {
        let s = seeded_with_link(bad);
        let f = failed(call(
            &s,
            &writer(),
            "kb_read",
            json!({ "path": "nothing.md" }),
        ));
        let rules = f.absolute_rules.expect("absolute rules");
        // The short rules on an error name the unreadable file too, with
        // its path and the fixed reason, never content.
        assert_eq!(
            rules.to_json(),
            json!({
                "files": [{ "path": kept, "rules": kept_abs }],
                "left_out_lines": 0,
                "unreadable": [{ "path": bad, "missing": true, "reason": NOT_A_FILE_REASON }],
            }),
            "{bad}"
        );
    }
}

// Review of slice 3c, finding 1: writes fail closed when the organization
// rule file exists but cannot be read as a file.

/// The fixed refusal of a write while rules/org.md cannot be read.
const ORG_UNREADABLE: &str = "the organization rules cannot be read, so writes are refused";

const WRITE_TOOLS: [&str; 5] = [
    "kb_append",
    "kb_edit",
    "kb_replace_section",
    "kb_write",
    "kb_move",
];

#[test]
fn writes_refuse_when_org_rules_are_a_link() {
    for tool in WRITE_TOOLS {
        let s = seeded_with_link(ORG_PATH);
        let before = s.commit_count();
        let h = head(&s);
        let f = failed(call(&s, &writer(), tool, valid_args(tool, &overview_sha())));
        assert_eq!(f.error.to_string(), ORG_UNREADABLE, "{tool}");
        assert_eq!(s.commit_count(), before, "{tool}");
        assert_eq!(head(&s), h, "{tool}");
        assert_eq!(
            f.to_json(),
            json!({
                "error": ORG_UNREADABLE,
                "absolute_rules": {
                    "files": [{ "path": PREFS_PATH, "rules": PREFS_ABS }],
                    "left_out_lines": 0,
                    "unreadable": [{ "path": ORG_PATH, "missing": true, "reason": NOT_A_FILE_REASON }],
                },
            }),
            "{tool}"
        );
    }
}

#[test]
fn reads_answer_when_org_rules_are_a_link() {
    let s = seeded_with_link(ORG_PATH);
    let mut want = full_rules(&[(PREFS_PATH, PREFS)]);
    want["unreadable"] =
        json!([{ "path": ORG_PATH, "missing": true, "reason": NOT_A_FILE_REASON }]);
    let v = ok(call(&s, &writer(), "kb_status", json!({})));
    assert_eq!(v["head"], head(&s).as_str());
    let v = ok(call(&s, &reader(), "kb_router", json!({})));
    assert_eq!(v["rules"], want);
    let v = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "projects/alpha/overview.md" }),
    ));
    assert_eq!(v["content"], OVERVIEW);
    let mut short_want = short(&[(PREFS_PATH, PREFS_ABS)]);
    short_want["unreadable"] =
        json!([{ "path": ORG_PATH, "missing": true, "reason": NOT_A_FILE_REASON }]);
    assert_eq!(v["absolute_rules"], short_want);
}

#[test]
fn writes_go_out_when_own_preferences_are_a_link() {
    for tool in WRITE_TOOLS {
        let s = seeded_with_link(PREFS_PATH);
        let before = s.commit_count();
        let v = ok(call(&s, &writer(), tool, valid_args(tool, &overview_sha())));
        assert_eq!(s.commit_count(), before + 1, "{tool}");
        let mut want = short(&[(ORG_PATH, ORG_ABS)]);
        want["unreadable"] =
            json!([{ "path": PREFS_PATH, "missing": true, "reason": NOT_A_FILE_REASON }]);
        assert_eq!(v["absolute_rules"], want, "{tool}");
    }
}

#[test]
fn rule_file_outage_fails_reads_and_writes() {
    for path in [ORG_PATH, PREFS_PATH] {
        for tool in ["kb_router", "kb_read"] {
            let s = FailOnRead {
                inner: seeded(),
                path,
            };
            let f = failed(call(&s, &writer(), tool, valid_args(tool, "")));
            assert!(
                matches!(f.error, ToolError::Storage(_)),
                "{path} {tool}: {:?}",
                f.error
            );
        }
    }
    // A write never lands while the caller's own preferences cannot be
    // read for a reason other than being a link.
    for tool in WRITE_TOOLS {
        let s = FailOnRead {
            inner: seeded(),
            path: PREFS_PATH,
        };
        let before = s.inner.commit_count();
        let f = failed(call(&s, &writer(), tool, valid_args(tool, &overview_sha())));
        assert!(
            matches!(f.error, ToolError::Storage(_)),
            "{tool}: {:?}",
            f.error
        );
        assert_eq!(s.inner.commit_count(), before, "{tool}");
    }
}

// Inbox 009 item 1: the write tools refuse whenever rules/org.md exists
// but cannot be read, an outage included. Only a missing file lets them
// go on.

#[test]
fn writes_refuse_when_org_rules_read_fails() {
    for tool in WRITE_TOOLS {
        let s = FailOnRead {
            inner: seeded(),
            path: ORG_PATH,
        };
        let before = s.inner.commit_count();
        let f = failed(call(&s, &writer(), tool, valid_args(tool, &overview_sha())));
        assert_eq!(f.error.to_string(), ORG_UNREADABLE, "{tool}");
        assert_eq!(s.inner.commit_count(), before, "{tool}");
        // The short rules cannot be read either, so the list is empty.
        assert_eq!(
            f.to_json(),
            json!({
                "error": ORG_UNREADABLE,
                "absolute_rules": { "files": [], "left_out_lines": 0 },
            }),
            "{tool}"
        );
    }
}

#[test]
fn writes_go_out_without_org_rules() {
    for tool in WRITE_TOOLS {
        let s = MemoryStore::new();
        let files: Vec<(&str, &str)> = standard()
            .into_iter()
            .filter(|(p, _)| *p != ORG_PATH)
            .collect();
        seed_files(&s, &files);
        let before = s.commit_count();
        let v = ok(call(&s, &writer(), tool, valid_args(tool, &overview_sha())));
        assert_eq!(s.commit_count(), before + 1, "{tool}");
        assert_eq!(
            v["absolute_rules"],
            short(&[(PREFS_PATH, PREFS_ABS)]),
            "{tool}"
        );
    }
}

#[test]
fn other_storage_failures_still_fail_kb_router() {
    for path in ["README.md", ORG_PATH] {
        let s = FailOnRead {
            inner: seeded(),
            path,
        };
        let f = failed(call(&s, &writer(), "kb_router", json!({})));
        assert!(
            matches!(f.error, ToolError::Storage(_)),
            "{path}: {:?}",
            f.error
        );
    }
}

/// Fails the read of one path with an outage, as an adapter would.
struct FailOnRead {
    inner: MemoryStore,
    path: &'static str,
}

impl Storage for FailOnRead {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.inner.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        if path == self.path {
            return Err(READ_FAILURE);
        }
        self.inner.read(at, path).await
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.inner.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        self.inner.commit(parent, changes, message).await
    }
}

// Run logs (version 0.2 slice E).

/// kb_append creates a month file in logs/, kb_read reads it with the
/// rules, and kb_router never names or holds it.
#[test]
fn logs_are_appended_read_and_never_routed() {
    let s = seeded();
    let path = "logs/runs/2026-12.md";
    let v = ok(call(
        &s,
        &writer(),
        "kb_append",
        json!({
            "path": path,
            "heading": "## Entries",
            "text": "- invented run log line",
            "reason": "log a run",
        }),
    ));
    assert_eq!(v["path"], path);
    assert_eq!(
        at_head(&s, path).as_deref(),
        Some("# runs log\n\n## Entries\n\n- invented run log line\n")
    );
    let v = ok(call(&s, &reader(), "kb_read", json!({ "path": path })));
    assert!(v.to_string().contains("invented run log line"), "{v}");
    assert!(v.get("absolute_rules").is_some(), "{v}");
    let v = ok(call(&s, &reader(), "kb_router", json!({})));
    let text = v.to_string();
    assert!(!text.contains("logs/"), "{text}");
    assert!(!text.contains("invented run log line"), "{text}");
}

/// kb_write, kb_edit and kb_move refuse logs/ through the tools too.
#[test]
fn logs_refuse_every_write_tool_but_append() {
    let s = seeded();
    let path = "logs/runs/2026-12.md";
    seed_files(&s, &[(path, "# runs log\n\n## Entries\n\n- one\n")]);
    let sha = block_on(s.read(&head(&s), path))
        .expect("read")
        .expect("file")
        .sha
        .as_str()
        .to_owned();
    let before = head(&s);
    let calls = [
        (
            "kb_write",
            json!({ "path": path, "content": "# x\n", "expect_sha": sha, "reason": "r" }),
        ),
        (
            "kb_edit",
            json!({ "path": path, "expect_sha": sha, "passage": "- one", "replacement": "- two", "reason": "r" }),
        ),
        (
            "kb_move",
            json!({ "from": path, "to": "archive/runs.md", "reason": "r" }),
        ),
    ];
    for (tool, args) in calls {
        let f = failed(call(&s, &writer(), tool, args));
        assert_eq!(
            f.error,
            ToolError::Write(WriteError::LogAppendOnly),
            "{tool}"
        );
    }
    assert_eq!(head(&s), before);
}

// Version 0.2 slice A: kb_outline, kb_read with a section, kb_replace_section
// and the Now rule, through the tools.

const LONG: &str = "# Beta\n\n## Now\n\nBeta is in its trial month.\n\n## Decisions\n\n### First\n\n- Keep notes small.\n\n### Second\n\n- Split big notes.\n\n## Decisions\n";
const LONG_PATH: &str = "projects/beta/overview.md";

fn seeded_long() -> MemoryStore {
    let s = seeded();
    seed_files(&s, &[(LONG_PATH, LONG)]);
    s
}

#[test]
fn outline_lists_sections_with_sizes_and_lines() {
    let s = seeded();
    let h = head(&s);
    for c in [reader(), writer()] {
        let v = ok(call(
            &s,
            &c,
            "kb_outline",
            json!({ "path": "projects/alpha/overview.md" }),
        ));
        assert_eq!(
            v,
            json!({
                "path": "projects/alpha/overview.md",
                "commit": h.as_str(),
                "rules_commit": h.as_str(),
                "sha": overview_sha(),
                "bytes": 67,
                "lines": 7,
                "sections": [
                    { "heading": "# Alpha", "level": 1, "bytes": 67, "first_line": 1, "last_line": 7 },
                    { "heading": "## Decisions", "level": 2, "bytes": 32, "first_line": 5, "last_line": 7 },
                ],
                "absolute_rules": standard_absolute(),
            })
        );
        assert!(!v.to_string().contains("OVERVIEW-7c1"));
    }
}

#[test]
fn outline_nests_lower_levels_and_skips_code() {
    let s = seeded();
    let file = "# T\n\n```\n# not a heading\n```\n\n## A\n\n### A1\n\nx\n\n## B\n";
    seed_files(&s, &[("notes/t.md", file)]);
    let v = ok(call(
        &s,
        &reader(),
        "kb_outline",
        json!({ "path": "notes/t.md" }),
    ));
    let got: Vec<(String, u64, u64, u64)> = v["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .map(|x| {
            (
                x["heading"].as_str().expect("heading").to_owned(),
                x["bytes"].as_u64().expect("bytes"),
                x["first_line"].as_u64().expect("first"),
                x["last_line"].as_u64().expect("last"),
            )
        })
        .collect();
    let want: Vec<(String, u64, u64, u64)> = vec![
        ("# T".to_owned(), file.len() as u64, 1, 13),
        ("## A".to_owned(), 17, 7, 12),
        ("### A1".to_owned(), 11, 9, 12),
        ("## B".to_owned(), 5, 13, 13),
    ];
    assert_eq!(got, want);
}

#[test]
fn outline_at_an_old_commit() {
    let s = seeded();
    let old = head(&s);
    seed_files(&s, &[("projects/alpha/overview.md", "# Alpha\n")]);
    let now = head(&s);
    let v = ok(call(
        &s,
        &reader(),
        "kb_outline",
        json!({ "path": "projects/alpha/overview.md", "at": old.as_str() }),
    ));
    assert_eq!(v["commit"], json!(old.as_str()));
    assert_eq!(v["rules_commit"], json!(now.as_str()));
    assert_eq!(v["sha"], json!(overview_sha()));
    assert_eq!(v["sections"].as_array().map(Vec::len), Some(2));
}

#[test]
fn outline_checks_read_rule() {
    let s = seeded();
    let f = failed(call(
        &s,
        &reader(),
        "kb_outline",
        json!({ "path": "../x.md" }),
    ));
    assert!(
        matches!(f.error, ToolError::InvalidPath(_)),
        "{:?}",
        f.error
    );
    let f = failed(call(
        &s,
        &reader(),
        "kb_outline",
        json!({ "path": "notes/nothing.md" }),
    ));
    assert_eq!(f.error, ToolError::FileNotFound);
}

#[test]
fn outline_of_other_personal_answers_like_missing() {
    let s = seeded_private();
    for c in [reader(), writer()] {
        let missing = failed(call(
            &s,
            &c,
            "kb_outline",
            json!({ "path": READABLE_MISSING }),
        ));
        for path in [
            "users/other-user/personal/diary.md",
            "Users/other-user/Personal/a.md",
        ] {
            let got = failed(call(&s, &c, "kb_outline", json!({ "path": path })));
            assert_eq!(got, missing, "{path}");
            assert_eq!(got.to_json(), missing.to_json(), "{path}");
            assert!(!got.to_json().to_string().contains("OTHER-PRIVATE"));
        }
    }
    let own = ok(call(
        &s,
        &reader(),
        "kb_outline",
        json!({ "path": "users/sample-user/personal/own.md" }),
    ));
    assert_eq!(own["path"], json!("users/sample-user/personal/own.md"));
}

#[test]
fn read_section_returns_only_that_section() {
    let s = seeded_long();
    let h = head(&s);
    let sha = BlobSha::of(LONG);
    let v = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": LONG_PATH, "section": "## Now" }),
    ));
    assert_eq!(
        v,
        json!({
            "path": LONG_PATH,
            "commit": h.as_str(),
            "rules_commit": h.as_str(),
            "sha": sha.as_str(),
            "section": "## Now",
            "content": "## Now\n\nBeta is in its trial month.\n\n",
            "absolute_rules": standard_absolute(),
        })
    );
    let v = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": LONG_PATH, "section": " ### First " }),
    ));
    assert_eq!(v["content"], json!("### First\n\n- Keep notes small.\n\n"));
    assert_eq!(v["section"], json!("### First"));
    let v = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "projects/alpha/overview.md", "section": "## Decisions" }),
    ));
    assert_eq!(v["content"], json!("## Decisions\n\n- First decision.\n"));
    assert_eq!(v["sha"], json!(overview_sha()));
}

#[test]
fn read_section_refuses_missing_heading() {
    let s = seeded();
    let f = failed(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "projects/alpha/overview.md", "section": "## Later" }),
    ));
    assert_eq!(
        f.error,
        ToolError::Write(WriteError::HeadingMissing {
            existing: vec!["# Alpha".to_owned(), "## Decisions".to_owned()],
        })
    );
    assert_eq!(
        f.to_json(),
        json!({
            "error": "heading not found; the file has: # Alpha | ## Decisions",
            "absolute_rules": standard_absolute(),
        })
    );
}

#[test]
fn read_section_refuses_repeated_heading() {
    let s = seeded_long();
    let f = failed(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": LONG_PATH, "section": "## Decisions" }),
    ));
    assert_eq!(
        f.error,
        ToolError::Write(WriteError::HeadingRepeated { count: 2 })
    );
    assert_eq!(
        f.to_json(),
        json!({
            "error": "the heading appears 2 times; it must appear once",
            "absolute_rules": standard_absolute(),
        })
    );
}

#[test]
fn read_section_of_other_personal_answers_like_missing() {
    let s = seeded_private();
    let missing = failed(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": READABLE_MISSING, "section": "# X" }),
    ));
    let got = failed(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "users/other-user/personal/diary.md", "section": "# X" }),
    ));
    assert_eq!(got, missing);
    assert_eq!(got.to_json(), missing.to_json());
}

#[test]
fn replace_section_through_the_tool() {
    let s = seeded_long();
    let v = ok(call(
        &s,
        &writer(),
        "kb_replace_section",
        json!({
            "path": LONG_PATH,
            "heading": "## Now",
            "text": "Beta left its trial month.",
            "expect_sha": BlobSha::of(LONG).as_str(),
            "reason": "state the present",
        }),
    ));
    let want = LONG.replace("Beta is in its trial month.", "Beta left its trial month.");
    let h = head(&s);
    assert_eq!(
        v,
        json!({
            "commit": h.as_str(),
            "path": LONG_PATH,
            "sha": BlobSha::of(&want).as_str(),
            "absolute_rules": standard_absolute(),
        })
    );
    assert_eq!(at_head(&s, LONG_PATH).as_deref(), Some(want.as_str()));
}

#[test]
fn replace_section_refusals_through_the_tool() {
    let s = seeded_long();
    let before = s.commit_count();
    let sha = BlobSha::of(LONG);
    let cases = [
        (
            json!({ "heading": "## Later", "text": "x", "expect_sha": sha.as_str() }),
            "heading not found; the file has: # Beta | ## Now | ## Decisions | ### First | ### Second | ## Decisions",
        ),
        (
            json!({ "heading": "## Decisions", "text": "x", "expect_sha": sha.as_str() }),
            "the heading appears 2 times; it must appear once",
        ),
        (
            json!({ "heading": "## Now", "text": "x", "expect_sha": BlobSha::of("old").as_str() }),
            "the file changed since it was read; read it again",
        ),
        (
            json!({ "heading": "## Now", "text": "x\r\ny", "expect_sha": sha.as_str() }),
            "the text holds Windows line endings; only LF is accepted",
        ),
        (
            json!({ "heading": "## Now", "text": "x\n\n## Next", "expect_sha": sha.as_str() }),
            "the text would change the outline of the file: it holds a heading of the same or a higher level than the section, or an unclosed code fence; use lower level headings only",
        ),
    ];
    for (mut args, want) in cases {
        args["path"] = json!(LONG_PATH);
        args["reason"] = json!("try");
        let f = failed(call(&s, &writer(), "kb_replace_section", args));
        assert_eq!(
            f.to_json(),
            json!({ "error": want, "absolute_rules": standard_absolute() })
        );
    }
    assert_eq!(s.commit_count(), before);
}

#[test]
fn replace_section_shrink_through_the_tool() {
    let s = seeded_long();
    let before = s.commit_count();
    let sha = BlobSha::of(LONG);
    let args = json!({
        "path": LONG_PATH,
        "heading": "# Beta",
        "text": "",
        "expect_sha": sha.as_str(),
        "reason": "try",
    });
    let f = failed(call(&s, &writer(), "kb_replace_section", args.clone()));
    assert!(
        f.error.to_string().contains("set allow_shrink"),
        "{}",
        f.error
    );
    assert_eq!(s.commit_count(), before);
    let mut args = args;
    args["allow_shrink"] = json!(true);
    ok(call(&s, &writer(), "kb_replace_section", args));
    assert_eq!(s.commit_count(), before + 1);
    let spec = TOOLS
        .iter()
        .find(|t| t.name == "kb_replace_section")
        .expect("tool");
    assert!(
        spec.description.contains("archive/"),
        "{}",
        spec.description
    );
    assert!(
        spec.description.contains("allow_shrink"),
        "{}",
        spec.description
    );
    let schema = spec.input_schema();
    assert_eq!(
        schema["properties"]["allow_shrink"]["type"],
        json!("boolean")
    );
}

#[test]
fn replace_section_refuses_protected_paths() {
    let s = seeded();
    let before = s.commit_count();
    for path in [
        ORG_PATH,
        "rules/x.md",
        "users/other-user/preferences.md",
        "Users/Other-User/a.md",
    ] {
        let f = failed(call(
            &s,
            &writer(),
            "kb_replace_section",
            json!({
                "path": path,
                "heading": "## Absolute rules",
                "text": "- nothing",
                "expect_sha": BlobSha::of(ORG).as_str(),
                "reason": "try",
            }),
        ));
        assert_eq!(f.error, ToolError::Protected, "{path}");
    }
    assert_eq!(s.commit_count(), before);
    assert_eq!(at_head(&s, ORG_PATH).as_deref(), Some(ORG));
}

#[test]
fn append_to_now_points_to_replace_section() {
    let s = seeded_long();
    let before = s.commit_count();
    let f = failed(call(
        &s,
        &writer(),
        "kb_append",
        json!({ "path": LONG_PATH, "heading": "## Now", "text": "- later", "reason": "try" }),
    ));
    assert_eq!(f.error, ToolError::Write(WriteError::NowIsReplaced));
    assert_eq!(
        f.to_json(),
        json!({
            "error": "the section Now is replaced, never appended to; use kb_replace_section",
            "absolute_rules": standard_absolute(),
        })
    );
    assert_eq!(s.commit_count(), before);
}

#[test]
fn descriptions_teach_outline_first_and_now_replaced() {
    let d = |n: &str| TOOLS.iter().find(|t| t.name == n).expect(n).description;
    assert!(d("kb_outline").contains("Call it first for a large file"));
    assert!(d("kb_read").contains("call kb_outline first"));
    assert!(d("kb_append").contains("Refuses the section Now"));
    assert!(d("kb_append").contains("kb_replace_section"));
    assert!(d("kb_replace_section").contains("replace it, never append to it"));
}

// Version 0.3 slice C: kb_history.

/// A commit message of the recorded form.
fn recorded(action: &str, reason: &str, client: &str) -> String {
    format!("kb {action}\n\nReason: {reason}\nClient: {client}\nSession: session-0001\n")
}

/// Commits one file at `when`, with a recorded message.
fn commit_at(s: &MemoryStore, when: &str, path: &str, action: &str, reason: &str, client: &str) {
    s.set_time(when);
    block_on(async {
        let h = s.head().await.expect("head");
        let text = format!("# Note\n\n{reason} at {when}\n");
        s.commit(&h, &[put(path, &text)], &recorded(action, reason, client))
            .await
            .expect("commit");
    });
}

/// The standard seed, dated 1 November, then the commits of a few weeks.
fn history_store() -> MemoryStore {
    let s = MemoryStore::new();
    s.set_time("2026-11-01T00:00:00Z");
    seed_files(&s, &standard());
    commit_at(
        &s,
        "2026-12-01T09:00:00Z",
        "projects/alpha/overview.md",
        "write projects/alpha/overview.md",
        "start alpha",
        "client-one",
    );
    commit_at(
        &s,
        "2026-12-08T09:00:00Z",
        "projects/alpha/overview.md",
        "edit projects/alpha/overview.md",
        "tighten the plan",
        "client-two",
    );
    commit_at(
        &s,
        "2026-12-09T10:30:00Z",
        "projects/alpha/decisions.md",
        "append projects/alpha/decisions.md",
        "record the decision",
        "client-one",
    );
    commit_at(
        &s,
        "2026-12-09T11:00:00Z",
        "projects/beta/overview.md",
        "write projects/beta/overview.md",
        "start beta",
        "client-one",
    );
    s
}

// Version 0.3 slice B: kb_propose.

const MY_PROPOSALS: &str = "users/sample-user/proposals/2026-12.md";

/// kb_propose files the proposal in the caller's own folder, resolved from
/// the caller, never from an argument: a path or a folder argument is
/// refused by the schema, and no other person's folder is touched.
#[test]
fn propose_writes_only_into_the_callers_folder() {
    let s = seeded();
    let v = ok(call(
        &s,
        &writer(),
        "kb_propose",
        valid_args("kb_propose", ""),
    ));
    assert_eq!(v["path"], json!(MY_PROPOSALS));
    let id = v["id"].as_str().expect("id");
    assert!(id.starts_with("p-"), "{id}");
    assert_eq!(v["absolute_rules"], standard_absolute());
    assert!(v.get("rules").is_none(), "{v}");
    let text = at_head(&s, MY_PROPOSALS).expect("proposals file");
    assert!(
        text.contains(&format!("- id: {id}\n  status: proposed\n")),
        "{text}"
    );
    assert!(text.contains(&format!("  client: {CLIENT}\n")), "{text}");
    assert_eq!(at_head(&s, "users/other-user/proposals/2026-12.md"), None);
    let before = head(&s);
    for (k, val) in [
        ("path", "users/other-user/proposals/2026-12.md"),
        ("folder", "other-user"),
        ("login", "other-user"),
    ] {
        let mut args = valid_args("kb_propose", "");
        args[k] = json!(val);
        let f = failed(call(&s, &writer(), "kb_propose", args));
        assert!(
            matches!(f.error, ToolError::Arguments(ArgProblem::Unknown { .. })),
            "{k}: {:?}",
            f.error
        );
    }
    assert_eq!(head(&s), before);
}

/// The target is a path the caller may write: rules/ and other people's
/// folders are refused, before any write.
#[test]
fn propose_target_must_be_writable_by_the_caller() {
    let s = seeded();
    let before = head(&s);
    for target in [
        "users/other-user/notes.md",
        "rules/org.md",
        "Users/other-user/x.md",
    ] {
        let mut args = valid_args("kb_propose", "");
        args["target"] = json!(target);
        let f = failed(call(&s, &writer(), "kb_propose", args));
        assert_eq!(
            format!("{:?}", f.error),
            "Write(ProposalTarget)",
            "{target}"
        );
        assert_eq!(f.to_json()["absolute_rules"], standard_absolute());
    }
    assert_eq!(head(&s), before);
}

/// A read grant is never shown kb_propose, and calling it is answered as
/// an unknown tool.
#[test]
fn read_grant_never_sees_propose() {
    let s = seeded();
    assert!(!names(&tool_definitions(Scope::Read)).contains(&"kb_propose"));
    assert!(names(&tool_definitions(Scope::Write)).contains(&"kb_propose"));
    let before = head(&s);
    let f = failed(call(
        &s,
        &reader(),
        "kb_propose",
        valid_args("kb_propose", ""),
    ));
    assert_eq!(f.error, ToolError::UnknownTool);
    assert_eq!(head(&s), before);
}

/// Without a date from the platform, kb_propose refuses and writes nothing.
#[test]
fn propose_needs_the_server_date() {
    let s = seeded();
    let before = head(&s);
    let mut info = server();
    info.today = None;
    let args = valid_args("kb_propose", "");
    let f = block_on(dispatch(&s, &info, &writer(), "kb_propose", &args)).expect_err("refused");
    assert_eq!(format!("{:?}", f.error), "Write(ProposalDate)");
    assert_eq!(head(&s), before);
}

/// kb_router never routes or returns a proposals file, with or without an
/// area.
#[test]
fn router_ignores_proposals() {
    let s = seeded();
    seed_files(
        &s,
        &[(
            MY_PROPOSALS,
            "# Proposals\n\n## Entries\n\n- id: p-0123456789ab\n  fact:\n    PROPOSAL-7c1\n",
        )],
    );
    for args in [
        json!({}),
        json!({ "area": "users/sample-user" }),
        json!({ "area": "root" }),
    ] {
        let v = ok(call(&s, &writer(), "kb_router", args.clone()));
        assert!(!v.to_string().contains("PROPOSAL-7c1"), "{args}: {v}");
        assert!(!v.to_string().contains("proposals/"), "{args}: {v}");
    }
}

/// Another person's proposals, in several letter cases, and the caller's
/// own.
fn seeded_proposals() -> MemoryStore {
    let s = seeded();
    seed_files(
        &s,
        &[
            ("users/other-user/proposals/2026-12.md", OTHER_PRIVATE),
            ("Users/other-user/Proposals/2026-11.md", OTHER_PRIVATE),
            ("USERS/other-user/PROPOSALS/2026-10.md", OTHER_PRIVATE),
            ("users/Sample-User/proposals/2026-09.md", OTHER_PRIVATE),
            ("users/sample-user/proposals/2026-12.md", OWN_PRIVATE),
        ],
    );
    s
}

fn history_call(
    s: &impl Storage,
    c: &Caller,
    path: &str,
    since: &str,
    until: Option<&str>,
) -> Result<Value, ToolFailure> {
    let mut args = json!({ "path": path, "since": since });
    if let Some(u) = until {
        args["until"] = json!(u);
    }
    call(s, c, "kb_history", args)
}

fn without_rules(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(m) = v.as_object_mut() {
        m.remove("rules");
        m.remove("absolute_rules");
    }
    v
}

#[test]
fn kb_history_answers_what_changed_in_a_project_this_week() {
    let s = history_store();
    let v = ok(history_call(
        &s,
        &reader(),
        "projects/alpha",
        "2026-12-07",
        Some("2026-12-13"),
    ));
    assert_eq!(v["commit"], json!(head(&s).as_str()));
    assert_eq!(v["rules_commit"], json!(head(&s).as_str()));
    assert_eq!(v["path"], "projects/alpha");
    assert_eq!(v["since"], "2026-12-07T00:00:00Z");
    assert_eq!(v["until"], "2026-12-13T23:59:59Z");
    assert_eq!(v["complete"], true);
    let list = v["commits"].as_array().expect("commits");
    assert_eq!(list.len(), 2, "{v}");
    assert_eq!(list[0]["date"], "2026-12-09T10:30:00Z");
    assert_eq!(list[0]["reason"], "record the decision");
    assert_eq!(list[0]["client"], "client-one");
    assert_eq!(list[1]["date"], "2026-12-08T09:00:00Z");
    assert_eq!(list[1]["reason"], "tighten the plan");
    assert_eq!(list[1]["client"], "client-two");
    for item in list {
        assert_eq!(item["sha"].as_str().map(str::len), Some(40), "{item}");
    }
    assert_eq!(v["absolute_rules"], standard_absolute());
}

#[test]
fn kb_history_is_open_to_a_write_grant_too() {
    let s = history_store();
    let v = ok(history_call(&s, &writer(), "projects", "2026-12-01", None));
    assert_eq!(v["commits"].as_array().map(Vec::len), Some(4), "{v}");
}

#[test]
fn kb_history_dates_without_a_time_cover_whole_days() {
    let s = history_store();
    for (when, name) in [
        ("2026-12-10T23:59:59Z", "ten"),
        ("2026-12-11T00:00:00Z", "eleven-start"),
        ("2026-12-11T23:59:59Z", "eleven-end"),
        ("2026-12-12T00:00:00Z", "twelve"),
    ] {
        let path = format!("projects/day/{name}.md");
        commit_at(
            &s,
            when,
            &path,
            &format!("write {path}"),
            name,
            "client-day",
        );
    }
    let v = ok(history_call(
        &s,
        &reader(),
        "projects/day",
        "2026-12-11",
        Some("2026-12-11"),
    ));
    let reasons: Vec<&str> = v["commits"]
        .as_array()
        .expect("commits")
        .iter()
        .filter_map(|c| c["reason"].as_str())
        .collect();
    assert_eq!(reasons, ["eleven-end", "eleven-start"], "{v}");
}

#[test]
fn kb_history_takes_path_and_since_and_an_optional_until() {
    let s = history_store();
    let f = failed(call(
        &s,
        &reader(),
        "kb_history",
        json!({ "path": "projects" }),
    ));
    assert_eq!(f.error, ToolError::Arguments(ArgProblem::Missing("since")));
    let f = failed(call(
        &s,
        &reader(),
        "kb_history",
        json!({ "since": "2026-12-01" }),
    ));
    assert_eq!(f.error, ToolError::Arguments(ArgProblem::Missing("path")));
    let f = failed(call(
        &s,
        &reader(),
        "kb_history",
        json!({ "path": "projects", "since": "2026-12-01", "at": head(&s).as_str() }),
    ));
    assert_eq!(
        f.error,
        ToolError::Arguments(ArgProblem::Unknown {
            allowed: vec!["path", "since", "until"]
        })
    );
    let f = failed(call(
        &s,
        &reader(),
        "kb_history",
        json!({ "path": "projects", "since": 20261201 }),
    ));
    assert!(matches!(
        f.error,
        ToolError::Arguments(ArgProblem::WrongType { field: "since", .. })
    ));
}

#[test]
fn kb_history_refuses_bad_dates_and_paths_with_a_plain_message() {
    let s = history_store();
    let r = reader();
    let f = failed(history_call(&s, &r, "projects", "last week", None));
    assert_eq!(f.error, ToolError::History(Refusal::Since));
    assert!(f.error.to_string().contains("YYYY-MM-DD"), "{}", f.error);
    let f = failed(history_call(&s, &r, "projects", "2026-12-01", Some("soon")));
    assert_eq!(f.error, ToolError::History(Refusal::Until));
    assert!(f.error.to_string().contains("YYYY-MM-DD"), "{}", f.error);
    let f = failed(history_call(
        &s,
        &r,
        "projects",
        "2026-12-09",
        Some("2026-12-01"),
    ));
    assert_eq!(f.error, ToolError::History(Refusal::Range));
    for path in [
        "../x",
        "/x",
        ".git",
        "projects/.x",
        "a\\b",
        "projects//alpha",
    ] {
        let f = failed(history_call(&s, &r, path, "2026-12-01", None));
        assert!(
            matches!(f.error, ToolError::History(Refusal::Path(_))),
            "{path}: {:?}",
            f.error
        );
    }
}

#[test]
fn kb_history_error_carries_only_the_short_rules() {
    let s = history_store();
    let f = failed(history_call(&s, &reader(), "projects", "yesterday", None));
    assert_eq!(f.error, ToolError::History(Refusal::Since));
    let j = f.to_json();
    assert_eq!(j["absolute_rules"], standard_absolute());
    assert!(j.get("rules").is_none(), "{j}");
    assert!(!j.to_string().contains("PERSONAL-FULL-7c1"), "{j}");
}

#[test]
fn kb_history_refuses_a_range_with_too_many_commits_and_says_how_to_narrow() {
    let s = history_store();
    let mut head = block_on(s.head()).expect("head");
    s.set_time("2026-12-10T00:00:00Z");
    for n in 0..200 {
        let text = format!("# Busy\n\nrevision {n}\n");
        let msg = recorded("write notes/busy.md", "busy", "client-busy");
        head = block_on(s.commit(&head, &[put("notes/busy.md", &text)], &msg)).expect("commit");
    }
    let f = failed(history_call(&s, &reader(), "notes", "2026-12-01", None));
    assert_eq!(f.error, ToolError::History(Refusal::TooMany));
    let text = f.error.to_string();
    for part in ["200", "since", "until", "path"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    let narrow = history_call(&s, &reader(), "projects", "2026-12-01", None);
    assert!(narrow.is_ok(), "{narrow:?}");
}

#[test]
fn kb_history_shows_at_most_fifty_commits_and_says_it_is_not_complete() {
    let s = history_store();
    let mut head = block_on(s.head()).expect("head");
    s.set_time("2026-12-10T00:00:00Z");
    for n in 0..60 {
        let text = format!("# Busy\n\nrevision {n}\n");
        let msg = recorded(
            "write notes/busy.md",
            &format!("revision {n}"),
            "client-busy",
        );
        head = block_on(s.commit(&head, &[put("notes/busy.md", &text)], &msg)).expect("commit");
    }
    let v = ok(history_call(&s, &reader(), "notes", "2026-12-01", None));
    let list = v["commits"].as_array().expect("commits");
    assert_eq!(list.len(), 50, "{}", list.len());
    assert_eq!(v["complete"], false);
    assert_eq!(list[0]["reason"], "revision 59");
    assert_eq!(list[49]["reason"], "revision 10");
    let stopped = v["stopped"].as_str().expect("stopped");
    assert!(
        stopped.contains("50") && stopped.contains("since"),
        "{stopped}"
    );
}

#[test]
fn kb_history_answers_another_persons_personal_folder_like_a_missing_path() {
    let s = history_store();
    commit_at(
        &s,
        "2026-12-09T12:00:00Z",
        "users/other-user/personal/diary.md",
        "write users/other-user/personal/diary.md",
        "private reason 5d2",
        "client-other",
    );
    let c = Counting::new(s);
    let asked = |path: &str| ok(history_call(&c, &reader(), path, "2026-12-01", None));
    let missing = asked("users/other-user/personal2");
    let calls_missing = c.histories.get();
    assert_eq!(calls_missing, 1);
    for path in [
        "users/other-user/personal",
        "users/other-user/personal/diary.md",
        "Users/Other-User/PERSONAL",
    ] {
        let before = c.histories.get();
        let v = asked(path);
        assert_eq!(c.histories.get(), before, "{path}: the storage was asked");
        assert_eq!(v["commits"], json!([]), "{path}");
        let mut a = without_rules(&v);
        let mut b = without_rules(&missing);
        a["path"] = Value::Null;
        b["path"] = Value::Null;
        assert_eq!(a, b, "{path}");
    }
    for path in ["", "users", "users/other-user"] {
        let v = asked(path);
        assert!(!v.to_string().contains("private reason 5d2"), "{path}: {v}");
        assert!(!v.to_string().contains("client-other"), "{path}: {v}");
    }
    let own = asked("users/sample-user/personal");
    assert_eq!(own["commits"], json!([]));
}

#[test]
fn kb_history_holds_no_note_text() {
    let s = history_store();
    for path in ["", "projects", "projects/alpha/overview.md"] {
        let v = ok(history_call(&s, &reader(), path, "2000-01-01", None));
        let text = without_rules(&v).to_string();
        for m in MARKERS {
            assert!(!text.contains(m), "{path}: {m}: {text}");
        }
        assert!(!text.contains("tighten the plan at"), "{path}: {text}");
        assert!(!text.contains("kb edit"), "{path}: {text}");
    }
}

#[test]
fn kb_history_asks_the_storage_once_and_reads_no_notes() {
    let c = Counting::new(history_store());
    ok(history_call(
        &c,
        &reader(),
        "projects/alpha",
        "2026-12-01",
        None,
    ));
    assert_eq!(c.histories.get(), 1);
    assert!(c.calls.get() <= 12, "{} storage calls", c.calls.get());
}

/// A store that forwards the four calls every store has and nothing else.
struct Plain(MemoryStore);

impl Storage for Plain {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.0.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        self.0.read(at, path).await
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.0.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        self.0.commit(parent, changes, message).await
    }
}

#[test]
fn kb_history_on_a_store_without_a_commit_listing_says_so() {
    let p = Plain(history_store());
    let f = failed(history_call(&p, &reader(), "projects", "2026-12-01", None));
    assert_eq!(
        f.error,
        ToolError::Storage(StorageError::Adapter {
            what: "this storage cannot list commits",
            status: None
        })
    );
    assert_eq!(
        f.error.to_string(),
        "storage failed: this storage cannot list commits"
    );
}

#[test]
fn kb_history_description_states_its_limits() {
    let d = TOOLS
        .iter()
        .find(|t| t.name == "kb_history")
        .expect("kb_history")
        .description;
    for part in ["50", "YYYY-MM-DD", "logs", "proposals", "never"] {
        assert!(d.contains(part), "{part}: {d}");
    }
    let spec = TOOLS.iter().find(|t| t.name == "kb_history").expect("spec");
    assert!(!spec.writes);
}

#[test]
fn read_of_other_proposals_answers_like_missing() {
    let s = seeded_proposals();
    let h = head(&s);
    let paths = [
        "users/other-user/proposals/2026-12.md",
        "Users/other-user/Proposals/2026-11.md",
        "USERS/other-user/PROPOSALS/2026-10.md",
        "users/Sample-User/proposals/2026-09.md",
    ];
    all_answer_like_missing(&s, &paths, None, ToolError::FileNotFound);
    all_answer_like_missing(&s, &paths, Some(h.as_str()), ToolError::FileNotFound);
    let own = ok(call(
        &s,
        &reader(),
        "kb_read",
        json!({ "path": "users/sample-user/proposals/2026-12.md" }),
    ));
    assert!(own.to_string().contains("OWN-PRIVATE-7c1"));
}

#[test]
fn outline_of_other_proposals_answers_like_missing() {
    let s = seeded_proposals();
    for c in [reader(), writer()] {
        let missing = failed(call(
            &s,
            &c,
            "kb_outline",
            json!({ "path": READABLE_MISSING }),
        ));
        for path in [
            "users/other-user/proposals/2026-12.md",
            "Users/other-user/Proposals/2026-11.md",
        ] {
            let got = failed(call(&s, &c, "kb_outline", json!({ "path": path })));
            assert_eq!(got.to_json(), missing.to_json(), "{path}");
            assert!(!got.to_json().to_string().contains("OTHER-PRIVATE"));
        }
    }
    let own = ok(call(
        &s,
        &reader(),
        "kb_outline",
        json!({ "path": "users/sample-user/proposals/2026-12.md" }),
    ));
    assert_eq!(own["path"], json!("users/sample-user/proposals/2026-12.md"));
}
