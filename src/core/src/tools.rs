//! The seven tools, in plain Rust: their definitions, a strict check of
//! their arguments, and one dispatch function.
//!
//! The platform (slice 5) wires these to MCP. It lists
//! [`tool_definitions`] for the caller's scope and passes every call to
//! [`dispatch`], which returns a JSON result or a [`ToolFailure`].
//!
//! Scope: a read grant sees kb_status, kb_router and kb_read only. When it
//! calls a write tool by name, the answer is exactly the answer to a tool
//! that does not exist, so it learns nothing about the write tools.
//!
//! Rules: every successful response carries the full standing rules, read
//! at the same commit as the rest of the response. Every error carries only
//! the short absolute rules, read at the head. kb_status is the exception:
//! it returns no note content at all, so neither its result nor its errors
//! carry rules.
//!
//! The core does not log. Responses never hold a token, a credential or a
//! query string: the credential reaches kb_status as a [`Secret`] and only
//! its length leaves.
//!
//! [`Secret`]: crate::server::Secret

use crate::caller::Caller;
use crate::commit::CommitContext;
use crate::path::{NotePath, PathRule};
use crate::router;
use crate::rules::{AbsoluteRules, Rules};
use crate::server::ServerInfo;
use crate::storage::{CommitId, Storage, StorageError};
use crate::writes::{
    self, AppendRequest, EditRequest, MoveRequest, WriteError, WriteOutcome, WriteRequest,
};
use serde_json::{Map, Value, json};
use std::fmt;

/// The JSON type of an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A JSON string.
    Text,
    /// A JSON boolean.
    Flag,
}

impl Kind {
    fn schema_type(self) -> &'static str {
        match self {
            Kind::Text => "string",
            Kind::Flag => "boolean",
        }
    }

    fn fits(self, v: &Value) -> bool {
        match self {
            Kind::Text => v.is_string(),
            Kind::Flag => v.is_boolean(),
        }
    }
}

/// One argument of a tool.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    /// The argument name.
    pub name: &'static str,
    /// Its JSON type.
    pub kind: Kind,
    /// Whether it must be given.
    pub required: bool,
    /// What it is, for the input schema.
    pub description: &'static str,
}

/// One tool.
#[derive(Clone, Copy, Debug)]
pub struct ToolSpec {
    /// The tool name.
    pub name: &'static str,
    /// What it does, for the client.
    pub description: &'static str,
    /// True for the four write tools.
    pub writes: bool,
    /// Its arguments.
    pub fields: &'static [Field],
}

const REASON: Field = Field {
    name: "reason",
    kind: Kind::Text,
    required: !cfg!(feature = "break_args_reason_required"),
    description: "Why the change is made, in one line. Recorded in the commit message.",
};

const PATH: Field = Field {
    name: "path",
    kind: Kind::Text,
    required: true,
    description: "The file, relative to the repository root, for example projects/alpha/overview.md.",
};

const EXPECT_SHA: &str = "The blob sha of the file as you last read it with kb_read.";

/// The seven tools, in the order they are listed.
pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "kb_status",
        description: "Diagnostics only: the build marker, whether the repository credential is set and its length, and the head commit. Returns no note content.",
        writes: false,
        fields: &[],
    },
    ToolSpec {
        name: "kb_router",
        description: "Returns the standing rules and the routers of the knowledge base (the root, projects and your own area), all read at one commit, which it names. Call it first, match the request against the router lines, then read the file a line names with kb_read. Follow the rules in every answer.",
        writes: false,
        fields: &[],
    },
    ToolSpec {
        name: "kb_read",
        description: "Returns one file at one commit, its blob sha, that commit, and the standing rules at the same commit. Files under archive/ are opened only when the user names them.",
        writes: false,
        fields: &[
            PATH,
            Field {
                name: "at",
                kind: Kind::Text,
                required: false,
                description: "A full commit id to read at. Default: the head. Read at the head before you write.",
            },
        ],
    },
    ToolSpec {
        name: "kb_append",
        description: "Adds text at the end of one section of a file. Refuses a heading that is missing (it lists the headings) or that appears more than once.",
        writes: true,
        fields: &[
            PATH,
            Field {
                name: "heading",
                kind: Kind::Text,
                required: true,
                description: "The whole heading line of the section, for example ## Decisions.",
            },
            Field {
                name: "text",
                kind: Kind::Text,
                required: true,
                description: "The text to add, with LF line endings.",
            },
            REASON,
        ],
    },
    ToolSpec {
        name: "kb_edit",
        description: "Replaces one exact passage of a file. Refuses a passage found zero times or more than once, a stale expect_sha, and Windows line endings.",
        writes: true,
        fields: &[
            PATH,
            Field {
                name: "expect_sha",
                kind: Kind::Text,
                required: true,
                description: EXPECT_SHA,
            },
            Field {
                name: "passage",
                kind: Kind::Text,
                required: true,
                description: "The exact text to replace. It must appear once.",
            },
            Field {
                name: "replacement",
                kind: Kind::Text,
                required: true,
                description: "The text that takes its place.",
            },
            REASON,
        ],
    },
    ToolSpec {
        name: "kb_write",
        description: "Creates a file or replaces it whole. Replacing needs expect_sha. A result under half the old length needs allow_shrink.",
        writes: true,
        fields: &[
            PATH,
            Field {
                name: "content",
                kind: Kind::Text,
                required: true,
                description: "The whole new content, with LF line endings.",
            },
            Field {
                name: "expect_sha",
                kind: Kind::Text,
                required: false,
                description: "Required when the file exists. The blob sha of the file as you last read it with kb_read.",
            },
            Field {
                name: "allow_shrink",
                kind: Kind::Flag,
                required: false,
                description: "Set to true to allow a result under half the old length.",
            },
            REASON,
        ],
    },
    ToolSpec {
        name: "kb_move",
        description: "Renames a file in one commit. Refuses a destination that exists and a source that is missing or empty. To retire a note, move it into archive/ and remove its router line.",
        writes: true,
        fields: &[
            Field {
                name: "from",
                kind: Kind::Text,
                required: true,
                description: "The file to move.",
            },
            Field {
                name: "to",
                kind: Kind::Text,
                required: true,
                description: "The new path. It must not exist.",
            },
            REASON,
        ],
    },
];

/// A tool as the client sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolDefinition {
    /// The tool name.
    pub name: &'static str,
    /// What it does.
    pub description: &'static str,
    /// The JSON schema of its arguments.
    pub input_schema: Value,
}

impl ToolSpec {
    /// The JSON schema of the arguments: an object with exactly these
    /// properties, the required ones listed, nothing else allowed.
    pub fn input_schema(&self) -> Value {
        let mut props = Map::new();
        for f in self.fields {
            props.insert(
                f.name.to_owned(),
                json!({ "type": f.kind.schema_type(), "description": f.description }),
            );
        }
        let required: Vec<&str> = self
            .fields
            .iter()
            .filter(|f| f.required)
            .map(|f| f.name)
            .collect();
        let mut schema = json!({
            "type": "object",
            "properties": props,
            "additionalProperties": false,
        });
        if !required.is_empty()
            && let Some(m) = schema.as_object_mut()
        {
            m.insert("required".to_owned(), json!(required));
        }
        schema
    }
}

/// The tools a grant of this scope may see, in order.
pub fn tool_definitions(scope: crate::caller::Scope) -> Vec<ToolDefinition> {
    TOOLS
        .iter()
        .filter(|t| !t.writes || scope.allows_writes() || cfg!(feature = "break_scope_list"))
        .map(|t| ToolDefinition {
            name: t.name,
            description: t.description,
            input_schema: t.input_schema(),
        })
        .collect()
}

/// What is wrong with the arguments. Messages name only fields from the
/// schema, never a value or a name the client sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgProblem {
    /// The arguments are not a JSON object.
    NotObject,
    /// An argument is not in the schema. Lists the allowed ones.
    Unknown {
        /// The allowed argument names.
        allowed: Vec<&'static str>,
    },
    /// A required argument is missing.
    Missing(&'static str),
    /// An argument has the wrong JSON type.
    WrongType {
        /// The argument.
        field: &'static str,
        /// The type it must have.
        expected: Kind,
    },
    /// `at` is not a full commit id.
    BadCommit,
}

impl fmt::Display for ArgProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgProblem::NotObject => f.write_str("the arguments must be a JSON object"),
            ArgProblem::Unknown { allowed } if allowed.is_empty() => {
                f.write_str("this tool takes no arguments")
            }
            ArgProblem::Unknown { allowed } => write!(
                f,
                "an argument is not in this tool's schema; allowed: {}",
                allowed.join(", ")
            ),
            ArgProblem::Missing(name) => write!(f, "missing required argument: {name}"),
            ArgProblem::WrongType { field, expected } => {
                write!(f, "argument {field} must be a {}", expected.schema_type())
            }
            ArgProblem::BadCommit => {
                f.write_str("argument at must be a full commit id: 40 or 64 lowercase hex digits")
            }
        }
    }
}

/// Why a tool call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolError {
    /// No such tool for this grant. The same for a tool that does not exist
    /// and for a write tool called with a read grant.
    UnknownTool,
    /// The arguments break the schema.
    Arguments(ArgProblem),
    /// kb_read: the path breaks the path rule.
    InvalidPath(PathRule),
    /// kb_read: the commit does not exist.
    CommitNotFound,
    /// kb_read: the file does not exist at that commit.
    FileNotFound,
    /// A write was refused or failed.
    Write(WriteError),
    /// The storage failed.
    Storage(StorageError),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolError::UnknownTool => f.write_str("unknown tool"),
            ToolError::Arguments(p) => write!(f, "{p}"),
            ToolError::InvalidPath(rule) => write!(f, "path refused: {rule}"),
            ToolError::CommitNotFound => f.write_str("the commit does not exist"),
            ToolError::FileNotFound => f.write_str("the file does not exist at that commit"),
            ToolError::Write(e) => write!(f, "{e}"),
            ToolError::Storage(e) => write!(f, "{e}"),
        }
    }
}

impl From<ArgProblem> for ToolError {
    fn from(p: ArgProblem) -> Self {
        ToolError::Arguments(p)
    }
}

impl From<WriteError> for ToolError {
    fn from(e: WriteError) -> Self {
        ToolError::Write(e)
    }
}

impl From<StorageError> for ToolError {
    fn from(e: StorageError) -> Self {
        ToolError::Storage(e)
    }
}

/// A failed call: the error and, except for kb_status, the short absolute
/// rules. Its `Debug` output holds no rule text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolFailure {
    /// What went wrong.
    pub error: ToolError,
    /// The short absolute rules. `None` for kb_status.
    pub absolute_rules: Option<AbsoluteRules>,
}

impl ToolFailure {
    /// The error response: the message and the short absolute rules only.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("error".to_owned(), json!(self.error.to_string()));
        if let Some(a) = &self.absolute_rules {
            m.insert("absolute_rules".to_owned(), a.to_json());
        }
        Value::Object(m)
    }
}

impl fmt::Display for ToolFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.error)
    }
}

impl std::error::Error for ToolFailure {}

/// The checked arguments of one call.
struct Args(Map<String, Value>);

impl Args {
    /// Checks `raw` against the schema of `spec`. `null` counts as no
    /// arguments.
    fn check(spec: &ToolSpec, raw: &Value) -> Result<Self, ArgProblem> {
        let map = match raw {
            Value::Null => Map::new(),
            Value::Object(m) => m.clone(),
            _ => return Err(ArgProblem::NotObject),
        };
        let known = |k: &str| spec.fields.iter().any(|f| f.name == k);
        if map.keys().any(|k| !known(k)) && !cfg!(feature = "break_args_unknown_field") {
            return Err(ArgProblem::Unknown {
                allowed: spec.fields.iter().map(|f| f.name).collect(),
            });
        }
        for f in spec.fields {
            match map.get(f.name) {
                None if f.required && !cfg!(feature = "break_args_required") => {
                    return Err(ArgProblem::Missing(f.name));
                }
                Some(v) if !f.kind.fits(v) && !cfg!(feature = "break_args_types") => {
                    return Err(ArgProblem::WrongType {
                        field: f.name,
                        expected: f.kind,
                    });
                }
                _ => {}
            }
        }
        Ok(Self(map))
    }

    /// A text argument, or `None` when absent.
    fn opt(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(Value::as_str)
    }

    /// A required text argument. Already checked; empty when a break_
    /// feature removed the check.
    fn text(&self, name: &str) -> &str {
        self.opt(name).unwrap_or("")
    }

    /// A flag, false when absent.
    fn flag(&self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }
}

/// Finds the tool `name` among those `caller` may use. Names match
/// exactly.
fn find(name: &str, caller: &Caller) -> Option<&'static ToolSpec> {
    let spec = if cfg!(feature = "break_tool_name_exact") {
        let n = name.trim().to_ascii_lowercase();
        TOOLS.iter().find(|t| t.name == n)
    } else {
        TOOLS.iter().find(|t| t.name == name)
    }?;
    let allowed =
        !spec.writes || caller.scope().allows_writes() || cfg!(feature = "break_scope_call");
    allowed.then_some(spec)
}

/// Runs one tool call.
///
/// `args` is the JSON arguments object (or `null`). The result is the JSON
/// response, or a failure whose [`ToolFailure::to_json`] is the error
/// response.
pub async fn dispatch<S: Storage>(
    store: &S,
    server: &ServerInfo,
    caller: &Caller,
    name: &str,
    args: &Value,
) -> Result<Value, ToolFailure> {
    let Some(spec) = find(name, caller) else {
        return Err(failure(store, caller, ToolError::UnknownTool).await);
    };
    let status = spec.name == "kb_status";
    let result = match Args::check(spec, args) {
        Ok(a) => run(store, server, caller, spec, &a).await,
        Err(p) => Err(p.into()),
    };
    match result {
        Ok(v) => Ok(v),
        Err(e) if status && !cfg!(feature = "break_status_note_content") => Err(ToolFailure {
            error: e,
            absolute_rules: None,
        }),
        Err(e) => Err(failure(store, caller, e).await),
    }
}

/// A failure carrying the short absolute rules at the head. When the rules
/// cannot be read, the error goes out with none.
async fn failure<S: Storage>(store: &S, caller: &Caller, error: ToolError) -> ToolFailure {
    let absolute = match store.head().await {
        Ok(h) => Rules::read(store, &h, caller)
            .await
            .map(|r| r.absolute())
            .unwrap_or_default(),
        Err(_) => AbsoluteRules::default(),
    };
    ToolFailure {
        error,
        absolute_rules: Some(absolute),
    }
}

async fn run<S: Storage>(
    store: &S,
    server: &ServerInfo,
    caller: &Caller,
    spec: &ToolSpec,
    args: &Args,
) -> Result<Value, ToolError> {
    match spec.name {
        "kb_status" => status(store, server, caller).await,
        "kb_router" => {
            let r = router::assemble(store, caller).await?;
            let mut v = json!({ "commit": r.commit.as_str(), "routers": r.areas_json() });
            with_rules(&mut v, &r.rules);
            Ok(v)
        }
        "kb_read" => read(store, caller, args).await,
        "kb_append" => {
            let req = AppendRequest {
                path: args.text("path"),
                heading: args.text("heading"),
                text: args.text("text"),
            };
            let out = writes::append(store, &context(caller, args), req).await;
            written(store, caller, out).await
        }
        "kb_edit" => {
            let req = EditRequest {
                path: args.text("path"),
                expect_sha: args.text("expect_sha"),
                passage: args.text("passage"),
                replacement: args.text("replacement"),
            };
            let out = writes::edit(store, &context(caller, args), req).await;
            written(store, caller, out).await
        }
        "kb_write" => {
            let req = WriteRequest {
                path: args.text("path"),
                content: args.text("content"),
                expect_sha: args.opt("expect_sha"),
                allow_shrink: args.flag("allow_shrink"),
            };
            let out = writes::write(store, &context(caller, args), req).await;
            written(store, caller, out).await
        }
        "kb_move" => {
            let req = MoveRequest {
                from: args.text("from"),
                to: args.text("to"),
            };
            let out = writes::move_note(store, &context(caller, args), req).await;
            written(store, caller, out).await
        }
        _ => Err(ToolError::UnknownTool),
    }
}

/// Puts the full rules block into a success response.
fn with_rules(v: &mut Value, rules: &Rules) {
    if cfg!(feature = "break_success_rules") {
        return;
    }
    if let Some(m) = v.as_object_mut() {
        m.insert("rules".to_owned(), rules.to_json());
    }
}

fn context(caller: &Caller, args: &Args) -> CommitContext {
    CommitContext {
        client: caller.client().to_owned(),
        session: caller.session().to_owned(),
        reason: args.text("reason").to_owned(),
    }
}

async fn status<S: Storage>(
    store: &S,
    server: &ServerInfo,
    caller: &Caller,
) -> Result<Value, ToolError> {
    let head = store.head().await?;
    let cred = server.credential.as_ref();
    let mut v = json!({
        "build": server.build,
        "credential_set": cred.is_some_and(|c| !c.is_empty()),
        "credential_bytes": cred.map_or(0, |c| c.len()),
        "head": head.as_str(),
    });
    if let Some(m) = v.as_object_mut() {
        if cfg!(feature = "break_status_credential_value") {
            m.insert(
                "credential".to_owned(),
                json!(cred.map(|c| c.expose().to_owned())),
            );
        }
        if cfg!(feature = "break_status_note_content") {
            let rules = Rules::read(store, &head, caller).await?;
            m.insert("rules".to_owned(), rules.to_json());
        }
    }
    Ok(v)
}

/// A full commit id: 40 (sha1) or 64 (sha256) lowercase hex digits.
fn commit_arg(s: &str) -> Result<CommitId, ArgProblem> {
    let hex = s
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if (matches!(s.len(), 40 | 64) && hex) || cfg!(feature = "break_read_commit_format") {
        Ok(CommitId::new(s))
    } else {
        Err(ArgProblem::BadCommit)
    }
}

async fn read<S: Storage>(store: &S, caller: &Caller, args: &Args) -> Result<Value, ToolError> {
    let raw = args.text("path");
    let path = match NotePath::parse(raw) {
        Ok(p) => p,
        Err(_) if cfg!(feature = "break_read_path") => NotePath::unchecked(raw),
        Err(rule) => return Err(ToolError::InvalidPath(rule)),
    };
    let at = match args.opt("at") {
        Some(s) => commit_arg(s)?,
        None => store.head().await?,
    };
    let file = match store.read(&at, path.as_str()).await {
        Ok(Some(f)) => f,
        Ok(None) => return Err(ToolError::FileNotFound),
        Err(StorageError::NotFound) => return Err(ToolError::CommitNotFound),
        Err(e) => return Err(e.into()),
    };
    let rules_at = if cfg!(feature = "break_read_rules_commit") {
        store.head().await?
    } else {
        at.clone()
    };
    let rules = Rules::read(store, &rules_at, caller).await?;
    let mut v = json!({
        "path": path.as_str(),
        "commit": at.as_str(),
        "sha": file.sha.as_str(),
        "content": file.content,
    });
    with_rules(&mut v, &rules);
    Ok(v)
}

/// The response to a write: the new commit, the file and its new blob sha,
/// and the rules at the new commit. The write has landed even when the
/// rules cannot be read afterwards; the response then says so instead of
/// carrying them.
async fn written<S: Storage>(
    store: &S,
    caller: &Caller,
    out: Result<WriteOutcome, WriteError>,
) -> Result<Value, ToolError> {
    let out = out?;
    let mut v = json!({
        "commit": out.commit.as_str(),
        "path": out.path,
        "sha": out.sha.as_str(),
    });
    match Rules::read(store, &out.commit, caller).await {
        Ok(rules) => with_rules(&mut v, &rules),
        Err(_) => {
            if let Some(m) = v.as_object_mut() {
                m.insert("rules_unavailable".to_owned(), json!(true));
            }
        }
    }
    Ok(v)
}
