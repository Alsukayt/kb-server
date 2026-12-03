//! Tests of the tools, the rules, the router and the scope, on the in
//! memory store. Every value here is invented.

use crate::caller::{Caller, FolderRefused, Scope};
use crate::commit::ContextField;
use crate::guard_suite::block_on;
use crate::memory::MemoryStore;
use crate::path::PathRule;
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
const BUILD: &str = "kb-template 0.1.0 test build";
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

const READ_TOOLS: [&str; 3] = ["kb_status", "kb_router", "kb_read"];
const ALL_TOOLS: [&str; 7] = [
    "kb_status",
    "kb_router",
    "kb_read",
    "kb_append",
    "kb_edit",
    "kb_write",
    "kb_move",
];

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
        "kb_read" => json!({ "path": "projects/alpha/overview.md" }),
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
            Err(FolderRefused),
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
    assert_eq!(names(&tool_definitions(Scope::Read)), READ_TOOLS.to_vec());
}

#[test]
fn write_grant_lists_all_seven_tools() {
    assert_eq!(names(&tool_definitions(Scope::Write)), ALL_TOOLS.to_vec());
}

#[test]
fn read_grant_calling_write_tool_is_unknown_tool() {
    let s = seeded();
    let unknown = failed(call(&s, &reader(), "kb_no_such_tool", json!({})));
    assert_eq!(unknown.error, ToolError::UnknownTool);
    let before = s.commit_count();
    for tool in ["kb_append", "kb_edit", "kb_write", "kb_move"] {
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
        ("kb_router", json!({ "secret-name-77": 1 }), vec![]),
        (
            "kb_read",
            json!({ "path": "README.md", "secret-name-77": "x" }),
            vec!["path", "at"],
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
    for tool in ["kb_append", "kb_edit", "kb_write", "kb_move"] {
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
    let want: [(&str, &[&str], &[&str]); 7] = [
        ("kb_status", &[], &[]),
        ("kb_router", &[], &[]),
        ("kb_read", &["path", "at"], &["path"]),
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
            "kb_write",
            &["path", "content", "expect_sha", "allow_shrink", "reason"],
            &["path", "content", "reason"],
        ),
        (
            "kb_move",
            &["from", "to", "reason"],
            &["from", "to", "reason"],
        ),
    ];
    let defs = tool_definitions(Scope::Write);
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
    let write = &defs[5].input_schema["properties"];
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
    let v = ok(call(&s, &writer(), "kb_read", valid_args("kb_read", "")));
    assert_eq!(v["rules"], standard_rules());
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
    assert_eq!(v["rules"], full_rules(&[(PREFS_PATH, PREFS)]));
    let s = MemoryStore::new();
    seed_files(&s, &[("a.md", "# A\n")]);
    let v = ok(call(&s, &writer(), "kb_read", json!({ "path": "a.md" })));
    assert_eq!(v["rules"], full_rules(&[]));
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
        }
    );
}

#[test]
fn success_carries_full_rules() {
    let s = seeded();
    let v = ok(call(&s, &writer(), "kb_router", json!({})));
    assert_eq!(v["rules"], standard_rules());
    let v = ok(call(&s, &writer(), "kb_read", valid_args("kb_read", "")));
    assert_eq!(v["rules"], standard_rules());
    for tool in ["kb_append", "kb_edit", "kb_write", "kb_move"] {
        let s = seeded();
        let v = ok(call(&s, &writer(), tool, valid_args(tool, &overview_sha())));
        assert_eq!(v["rules"], standard_rules(), "{tool}");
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
            "sha": overview_sha(),
            "content": OVERVIEW,
            "rules": standard_rules(),
        })
    );
}

#[test]
fn read_at_an_old_commit() {
    let s = seeded();
    let old = head(&s);
    let new_prefs = "# Preferences\n\nChanged later.\n";
    seed_files(
        &s,
        &[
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
    assert_eq!(v["commit"], json!(old.as_str()));
    assert_eq!(v["content"], json!(OVERVIEW));
    assert_eq!(v["sha"], json!(overview_sha()));
    assert_eq!(v["rules"], standard_rules());
    let v = ok(call(&s, &writer(), "kb_read", valid_args("kb_read", "")));
    assert_eq!(
        v["rules"],
        full_rules(&[(ORG_PATH, ORG), (PREFS_PATH, new_prefs)])
    );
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
    assert_eq!(v["content"], json!(OVERVIEW));
    assert_eq!(v["rules"], standard_rules());
}

#[test]
fn read_checks_path() {
    let s = seeded();
    let cases = [
        ("../x.md", PathRule::DotSegment),
        (".github/workflows/ci.md", PathRule::DotSegment),
        ("notes/a.txt", PathRule::NotMarkdown),
        ("Notes/a.md", PathRule::Uppercase),
        ("/README.md", PathRule::EmptySegment),
        ("a?b=c.md", PathRule::Character),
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
fn status_returns_no_note_content() {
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
    let f = failed(call(&s, &reader(), "kb_status", json!({ "verbose": true })));
    assert_eq!(f.absolute_rules, None);
    assert_eq!(keys(&f.to_json()), vec!["error"]);
    for text in [v.to_string(), f.to_json().to_string()] {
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
            "rules": standard_rules(),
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
            "rules": standard_rules(),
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
            "rules": standard_rules(),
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
            "rules": standard_rules(),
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
    let new_prefs = format!("{PREFS}\n## Language\n\nAnswer in short points.\n");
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
    assert_eq!(
        v["rules"],
        full_rules(&[(ORG_PATH, ORG), (PREFS_PATH, new_prefs.as_str())])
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
