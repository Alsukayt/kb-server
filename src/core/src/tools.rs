//! The tools, in plain Rust: their definitions, a strict check of
//! their arguments, and one dispatch function.
//!
//! The platform (slice 5) wires these to MCP. It lists
//! [`tool_definitions`] for the caller's scope and passes every call to
//! [`dispatch`], which returns a JSON result or a [`ToolFailure`].
//!
//! Scope: a read grant sees kb_status, kb_router, kb_read, kb_find,
//! kb_search, kb_related, kb_outline and kb_history only. When it
//! calls a write tool by name, the answer is exactly the answer to a tool
//! that does not exist, so it learns nothing about the write tools.
//!
//! Rules: kb_router's response carries the full standing rules, read at the
//! same commit as the routers. Every other response, success or error,
//! carries only the short absolute rules, under `absolute_rules`; see the
//! rules module. kb_read reads them at the
//! head and names that commit as `rules_commit`, so a file read at an old
//! commit never comes with old rules that miss a newer absolute rule; without
//! `at` the file and the rules are read at the same head. A write reads them
//! at its new commit. Every error carries only the short absolute rules, read
//! at the head. kb_status is the exception: it returns no note content at
//! all, so neither its result nor its errors carry rules.
//!
//! Unreadable rules: when rules/org.md exists but cannot be read, as a
//! link, a submodule, an outage or any other read error, the four write
//! tools refuse before any storage write with one fixed error, so nothing
//! is written while the organization rules cannot be shown. Only a missing
//! rules/org.md lets them go on. The read tools still answer a link and
//! report it under `unreadable`; any other failure to read a rule file
//! fails them as before. The caller's own preferences.md being a link is
//! only reported; any other failure to read it refuses a write too.
//! `rules_unavailable` on a write means only that the rules could not be
//! read after the write had landed.
//!
//! Protected paths: the write tools refuse anything under `rules/` and
//! anything under another person's `users/<folder>/`, before any storage
//! call, so the answer never says whether the file exists. See
//! [`Caller::may_write`].
//!
//! Reads: kb_read takes any path that follows the read rule
//! ([`ReadPath`]), wider than the write rule, so notes moved in from before
//! the template can be read. Another person's `users/<folder>/personal/` is
//! answered exactly like a missing file. See [`Caller::may_read`]. Known
//! limit: with an old `at`, a note that lived outside `personal/` in that
//! older commit stays readable at that commit. Real deletion from history
//! is version 2 work.
//!
//! Size: every text argument holds at most [`MAX_TEXT_ARG_BYTES`] bytes,
//! checked with the schema, before any storage call.
//!
//! The core does not log. Responses never hold a token, a credential or a
//! query string: the credential reaches kb_status as a [`Secret`] and only
//! its length leaves.
//!
//! [`Secret`]: crate::server::Secret

use crate::caller::Caller;
use crate::commit::CommitContext;
use crate::find::{self, FindError, FindRefusal};
use crate::history;
use crate::markdown;
use crate::path::{ReadPath, ReadRule};
use crate::proposals::{self, ProposeRequest};
use crate::related::{self, RelatedError};
use crate::router;
use crate::rules::{AbsoluteRules, ORG_RULES, Rules};
use crate::search::{self, Backend, Embedder, NoEmbedder, NoIndex, SearchError, VectorIndex};
use crate::server::ServerInfo;
use crate::storage::FileAtCommit;
use crate::storage::{CommitId, Storage, StorageError};
use crate::writes::{
    self, AppendRequest, EditRequest, MoveRequest, ReplaceSectionRequest, WriteError, WriteOutcome,
    WriteRequest,
};
use serde_json::{Map, Value, json};
use std::fmt;

/// The most bytes a text argument may hold: content, text, passage,
/// replacement and every other one. The platform also caps the request
/// body.
pub const MAX_TEXT_ARG_BYTES: usize = 1_048_576;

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
    description: "Why the change is made, in one line. Recorded in the commit message, which is kept in plain git history; for a change in an encrypted folder the reason is withheld and not recorded.",
};

const PATH: Field = Field {
    name: "path",
    kind: Kind::Text,
    required: true,
    description: "The file, relative to the repository root, for example projects/alpha/overview.md.",
};

const EXPECT_SHA: &str = "The blob sha of the file as you last read it with kb_read or kb_outline.";

const AT: Field = Field {
    name: "at",
    kind: Kind::Text,
    required: false,
    description: "A full commit id to read at. Default: the head. Read at the head before you write.",
};

/// The tools, in the order they are listed.
pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "kb_status",
        description: "Diagnostics only: the build marker, whether the repository credential is set and its length, and the head commit. Returns no note content.",
        writes: false,
        fields: &[],
    },
    ToolSpec {
        name: "kb_router",
        description: "Returns the standing rules and the routers of the knowledge base (the root, projects and your own area), all read at one commit, which it names. Call it first, match the request against the router lines, then read the file a line names with kb_read. Optional area (root, projects or users/ and your own folder) returns only that router, the rules and the list of areas, which is lighter: read the root first, then the one area you need. Follow the rules in every answer.",
        writes: false,
        fields: &[Field {
            name: "area",
            kind: Kind::Text,
            required: false,
            description: "One area: root, projects or users/<your folder>. Default: all routers, as in version 1.",
        }],
    },
    ToolSpec {
        name: "kb_read",
        description: "Returns one file at one commit, its blob sha and that commit, with the short absolute rules read at the head and the commit they were read at (rules_commit). For a large file, call kb_outline first, then read only the section you need with section. Files under archive/ are opened only when the user names them.",
        writes: false,
        fields: &[
            PATH,
            AT,
            Field {
                name: "section",
                kind: Kind::Text,
                required: false,
                description: "The whole heading line of one section, for example ## Now, as kb_outline lists it. Returns only that section, up to the next heading of the same or a higher level. Refuses a heading that is missing (it lists the headings) or that appears more than once.",
            },
        ],
    },
    ToolSpec {
        name: "kb_find",
        description: "Searches one area for an exact text (letter case counts; no patterns) at one commit. Returns path, heading, line and a short snippet per hit, with the short absolute rules. complete is false when it stopped at a cap. Another person's personal folder, folders marked sensitive, dot folders and archive/ (unless the area is in archive/) are never searched. Read a hit with kb_read. On a large area it may refuse: then use the router, kb_outline and kb_read by section.",
        writes: false,
        fields: &[
            Field {
                name: "text",
                kind: Kind::Text,
                required: true,
                description: "The exact text, on one line, at most 200 bytes.",
            },
            Field {
                name: "area",
                kind: Kind::Text,
                required: true,
                description: "The folder to search, for example projects/alpha or users/<your folder>. An empty text searches the whole base.",
            },
            Field {
                name: "at",
                kind: Kind::Text,
                required: false,
                description: "A full commit id to search at. Default: the head.",
            },
        ],
    },
    ToolSpec {
        name: "kb_search",
        description: "Searches the whole base by meaning, not by exact words: a question in Arabic finds an English note and the reverse. Returns up to 10 sections, nearest first, each with path, heading, first and last line, a score and a short snippet, with the short absolute rules. It names the commit the index was built at and says whether the index is behind the head; then a recent change may be missing, so check with kb_read. complete false means that there may be more results, and stopped says why. Run logs and proposals are skipped unless asked. Read a hit with kb_read and section. When search is unavailable, use kb_find and kb_outline.",
        writes: false,
        fields: &[
            Field {
                name: "query",
                kind: Kind::Text,
                required: true,
                description: "What you look for, in plain words, on one line, at most 500 bytes.",
            },
            Field {
                name: "include_logs",
                kind: Kind::Flag,
                required: false,
                description: "Also search the run logs under logs/. Default false.",
            },
            Field {
                name: "include_proposals",
                kind: Kind::Flag,
                required: false,
                description: "Also search the proposals under users/<login>/proposals/. Default false.",
            },
        ],
    },
    ToolSpec {
        name: "kb_related",
        description: "Given one section of one note, returns up to 5 sections of other notes that are nearest to it, nearest first, each with path, heading, first and last line, a score, a short snippet and the commit, with the short absolute rules. Use it to look for notes that disagree: the results are candidates only, so read both sections with kb_read and judge yourself. method says how they were found: meaning, or words when search by meaning is unavailable, and then fallback says why. behind_head true means that a recent change may be missing. complete false means that there may be more, and stopped says why. section_cut true means that only the start of a long section was compared. Run logs, proposals, archive/, folders marked sensitive and other people's personal folders are never returned, and a note in a folder marked sensitive or in archive/ is refused. It changes nothing.",
        writes: false,
        fields: &[
            PATH,
            Field {
                name: "section",
                kind: Kind::Text,
                required: true,
                description: "The whole heading line of the section, for example ## Now, as kb_outline lists it. Refuses a heading that is missing (it lists the headings) or that appears more than once.",
            },
        ],
    },
    ToolSpec {
        name: "kb_outline",
        description: "Returns the headings of one file at one commit: for each section its heading line, level, size in bytes and first and last line, with the file's blob sha and the short absolute rules. Call it first for a large file, then read only the section you need with kb_read and section.",
        writes: false,
        fields: &[PATH, AT],
    },
    ToolSpec {
        name: "kb_history",
        description: "Lists the commits that changed one path between two dates, newest first, at most 50. Each shows its commit id, its date, and the reason and the client from its commit message (both null for a commit not made through this server). Answers \"what changed in project X this week\". The path is a file or a folder (an empty text is the whole base). since is required and until is optional, each YYYY-MM-DD (the whole day) or YYYY-MM-DDTHH:MM:SSZ in UTC. It never returns note text or a diff: read a note with kb_read. Another person's personal folder is answered as a path with no history. Commits to logs and proposals are left out unless the path is inside them. Refuses a range with 200 commits or more: narrow it with a later since, an earlier until, or a deeper path. complete is false when it stopped at the cap of 50.",
        writes: false,
        fields: &[
            Field {
                name: "path",
                kind: Kind::Text,
                required: true,
                description: "A file or a folder, for example projects/alpha or users/<your folder>. An empty text is the whole base.",
            },
            Field {
                name: "since",
                kind: Kind::Text,
                required: true,
                description: "The start, YYYY-MM-DD (from the start of that day) or YYYY-MM-DDTHH:MM:SSZ in UTC.",
            },
            Field {
                name: "until",
                kind: Kind::Text,
                required: false,
                description: "The end, YYYY-MM-DD (to the end of that day) or YYYY-MM-DDTHH:MM:SSZ in UTC. Default: no end.",
            },
        ],
    },
    ToolSpec {
        name: "kb_append",
        description: if cfg!(feature = "break_append_atx_description") {
            "Adds text at the end of one section of a file. Refuses a heading that is missing (it lists the headings) or that appears more than once. Run logs live at logs/<name>/YYYY-MM.md and only this tool changes them: append under ## Entries; a missing month file is created with that heading."
        } else {
            "Adds text at the end of one section of a file. Only ATX headings count as section headings: lines that start with #, such as ## Decisions. A heading underlined with = or - is not one. Refuses a heading that is missing (it lists the headings) or that appears more than once. Refuses the section Now: it holds what is true today and is replaced with kb_replace_section, never appended to. Run logs live at logs/<name>/YYYY-MM.md and only this tool changes them: append under ## Entries; a missing month file is created with that heading."
        },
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
        name: "kb_replace_section",
        description: "Replaces the body of one section of a file and keeps its heading line. Use it for the section Now, which holds what is true today: replace it, never append to it. The section runs to the next heading of the same or a higher level. Refuses a heading that is missing (it lists the headings) or that appears more than once, a stale expect_sha, Windows line endings, a text that holds a heading of the same or a higher level than the section or leaves a code fence open, and any file under archive/. A result under half the old length of the file needs allow_shrink.",
        writes: true,
        fields: &[
            PATH,
            Field {
                name: "heading",
                kind: Kind::Text,
                required: true,
                description: "The whole heading line of the section, for example ## Now.",
            },
            Field {
                name: "text",
                kind: Kind::Text,
                required: true,
                description: "The new body of the section, without its heading line, with LF line endings. Headings inside it must be of a lower level than the section.",
            },
            Field {
                name: "expect_sha",
                kind: Kind::Text,
                required: true,
                description: EXPECT_SHA,
            },
            Field {
                name: "allow_shrink",
                kind: Kind::Flag,
                required: false,
                description: "Set to true to allow a result under half the old length of the file.",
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
        description: "Renames a file in one commit. Refuses a destination that exists, a source that is missing or empty, and a move out of an encrypted folder into one that is not. To retire a note, move it into archive/ and remove its router line.",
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
    ToolSpec {
        name: "kb_propose",
        description: "Proposes one fact for the owner to accept or reject, instead of writing it into a note. Use it for anything worth keeping that the owner did not ask to record. It is appended to your own proposals file for this month, users/<your folder>/proposals/YYYY-MM.md, with an id and the status proposed; you never name that file. Proposals are not notes: the router does not route them and kb_find skips them unless the area is the proposals folder. The owner accepts one by writing the fact into the target note, then marks it with kb_edit: status: accepted <commit> or status: rejected. Refuses a heading line or a line that is only Now in the fact, Windows line endings, a target outside the notes you may write, and a stated day after today.",
        writes: true,
        fields: &[
            Field {
                name: "fact",
                kind: Kind::Text,
                required: true,
                description: "The fact, short and complete, with LF line endings and no heading line.",
            },
            Field {
                name: "source",
                kind: Kind::Text,
                required: true,
                description: "Where the fact came from, in one line: the conversation (its topic) or the file path.",
            },
            Field {
                name: "stated",
                kind: Kind::Text,
                required: true,
                description: "The day the fact was stated, as YYYY-MM-DD, not after today.",
            },
            Field {
                name: "target",
                kind: Kind::Text,
                required: true,
                description: "The note the fact should go into, for example projects/alpha/decisions.md. It may not exist yet.",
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
    /// `area` is not one the caller may ask for.
    BadArea,
    /// A text argument is longer than [`MAX_TEXT_ARG_BYTES`].
    TooLong {
        /// The argument.
        field: &'static str,
    },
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
            ArgProblem::BadArea => f.write_str(
                "argument area must be root, projects or users/ followed by your own folder name",
            ),
            ArgProblem::TooLong { field } => write!(
                f,
                "argument {field} is longer than {MAX_TEXT_ARG_BYTES} bytes"
            ),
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
    /// kb_read: the path breaks the read rule.
    InvalidPath(ReadRule),
    /// kb_read: the commit does not exist.
    CommitNotFound,
    /// kb_read: the file does not exist at that commit, or it lies in
    /// another person's `personal/` folder. The two are one answer.
    FileNotFound,
    /// A write tool named a path under `rules/` or under another person's
    /// folder. The same answer whether the file exists or not.
    Protected,
    /// A write tool was called while the organization's rule file exists
    /// but cannot be read as a file.
    OrgRulesUnreadable,
    /// A write was refused or failed.
    Write(WriteError),
    /// The storage failed.
    Storage(StorageError),
    /// kb_find refused the search.
    Find(FindRefusal),
    /// kb_search refused or failed.
    Search(SearchError),
    /// kb_related refused or failed.
    Related(RelatedError),
    /// kb_history refused the listing.
    History(history::Refusal),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolError::UnknownTool => f.write_str("unknown tool"),
            ToolError::Arguments(p) => write!(f, "{p}"),
            ToolError::InvalidPath(rule) => write!(f, "path refused: {rule}"),
            ToolError::CommitNotFound => f.write_str("the commit does not exist"),
            ToolError::FileNotFound => f.write_str("the file does not exist at that commit"),
            ToolError::Protected => f.write_str(
                "this path cannot be changed through the server: rules/ and other people's folders under users/ are changed in git",
            ),
            ToolError::OrgRulesUnreadable => {
                f.write_str("the organization rules cannot be read, so writes are refused")
            }
            ToolError::Write(e) => write!(f, "{e}"),
            ToolError::Storage(e) => write!(f, "{e}"),
            ToolError::Find(r) => write!(f, "{r}"),
            ToolError::Search(e) => write!(f, "{e}"),
            ToolError::Related(e) => write!(f, "{e}"),
            ToolError::History(r) => write!(f, "{r}"),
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

impl From<RelatedError> for ToolError {
    /// The answers kb_read also gives are the same errors.
    fn from(e: RelatedError) -> Self {
        match e {
            RelatedError::Path(rule) => ToolError::InvalidPath(rule),
            RelatedError::NotFound => ToolError::FileNotFound,
            RelatedError::Section(e) => ToolError::Write(e),
            RelatedError::Storage(e) => ToolError::Storage(e),
            e => ToolError::Related(e),
        }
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

/// The checked arguments of one call, borrowed from the request.
struct Args<'a>(Option<&'a Map<String, Value>>);

impl<'a> Args<'a> {
    /// Checks `raw` against the schema of `spec`. `null` counts as no
    /// arguments. Nothing is copied.
    fn check(spec: &ToolSpec, raw: &'a Value) -> Result<Self, ArgProblem> {
        let map = match raw {
            Value::Null => None,
            Value::Object(m) => Some(m),
            _ => return Err(ArgProblem::NotObject),
        };
        let known = |k: &str| spec.fields.iter().any(|f| f.name == k);
        if map.is_some_and(|m| m.keys().any(|k| !known(k)))
            && !cfg!(feature = "break_args_unknown_field")
        {
            return Err(ArgProblem::Unknown {
                allowed: spec.fields.iter().map(|f| f.name).collect(),
            });
        }
        for f in spec.fields {
            match map.and_then(|m| m.get(f.name)) {
                None if f.required && !cfg!(feature = "break_args_required") => {
                    return Err(ArgProblem::Missing(f.name));
                }
                Some(v) if !f.kind.fits(v) && !cfg!(feature = "break_args_types") => {
                    return Err(ArgProblem::WrongType {
                        field: f.name,
                        expected: f.kind,
                    });
                }
                Some(Value::String(t))
                    if t.len() > MAX_TEXT_ARG_BYTES && !cfg!(feature = "break_args_text_cap") =>
                {
                    return Err(ArgProblem::TooLong { field: f.name });
                }
                _ => {}
            }
        }
        Ok(Self(map))
    }

    /// A text argument, or `None` when absent.
    fn opt(&self, name: &str) -> Option<&'a str> {
        self.0.and_then(|m| m.get(name)).and_then(Value::as_str)
    }

    /// A required text argument. Already checked; empty when a break_
    /// feature removed the check.
    fn text(&self, name: &str) -> &'a str {
        self.opt(name).unwrap_or("")
    }

    /// A flag, false when absent.
    fn flag(&self, name: &str) -> bool {
        self.0
            .and_then(|m| m.get(name))
            .and_then(Value::as_bool)
            .unwrap_or(false)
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
    dispatch_with::<S, NoEmbedder, NoIndex>(store, server, caller, name, args, None).await
}

/// [`dispatch_with`], where the re-embed after a write and kb_related read
/// the notes through `plain`, the store below any encrypting layer, so text
/// still encrypted is never decrypted for the embedder.
pub async fn dispatch_with_plain<S: Storage, P: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    plain: &P,
    server: &ServerInfo,
    caller: &Caller,
    name: &str,
    args: &Value,
    search: Option<&Backend<'_, E, V>>,
) -> Result<Value, ToolFailure> {
    let Some(spec) = find(name, caller) else {
        return Err(failure(store, caller, ToolError::UnknownTool).await);
    };
    let status = spec.name == "kb_status";
    let result = match Args::check(spec, args) {
        Ok(a) => run(store, plain, server, caller, spec, &a, search).await,
        Err(p) => Err(p.into()),
    };
    match result {
        Ok(v) => Ok(v),
        Err(e) if status && !cfg!(feature = "break_status_rules_on_error") => Err(ToolFailure {
            error: e,
            absolute_rules: None,
        }),
        Err(e) => Err(failure(store, caller, e).await),
    }
}

/// [`dispatch`] on a server with search: kb_search answers from `search`,
/// and every write re-embeds the paths it changed after its commit landed.
/// Without `search`, kb_search refuses as not configured and writes say
/// nothing about the index.
pub async fn dispatch_with<S: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    server: &ServerInfo,
    caller: &Caller,
    name: &str,
    args: &Value,
    search: Option<&Backend<'_, E, V>>,
) -> Result<Value, ToolFailure> {
    dispatch_with_plain(store, store, server, caller, name, args, search).await
}

/// A failure carrying the short absolute rules at the head. When the head
/// or the rules cannot be read, the error goes out with an empty list.
async fn failure<S: Storage>(store: &S, caller: &Caller, error: ToolError) -> ToolFailure {
    let absolute = match store.head().await {
        Ok(h) => Rules::read(store, &h, caller)
            .await
            .map(|r| r.absolute())
            .unwrap_or_default(),
        Err(_) if cfg!(feature = "break_failure_head_rules") => {
            return ToolFailure {
                error,
                absolute_rules: None,
            };
        }
        Err(_) => AbsoluteRules::default(),
    };
    ToolFailure {
        error,
        absolute_rules: Some(absolute),
    }
}

async fn run<S: Storage, P: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    plain: &P,
    server: &ServerInfo,
    caller: &Caller,
    spec: &ToolSpec,
    args: &Args<'_>,
    search: Option<&Backend<'_, E, V>>,
) -> Result<Value, ToolError> {
    match spec.name {
        "kb_status" => status(store, server, caller).await,
        "kb_router" => {
            let only = match args.opt("area") {
                Some(a) => Some(
                    router::area_path(caller, a)
                        .ok_or(ToolError::Arguments(ArgProblem::BadArea))?,
                ),
                None => None,
            };
            let light = only.is_some();
            let r = router::assemble(store, caller, only).await?;
            let mut v = json!({ "commit": r.commit.as_str(), "routers": r.areas_json() });
            if light {
                v["areas"] = json!(router::area_names(caller));
            }
            with_full_rules(&mut v, &r.rules);
            Ok(v)
        }
        "kb_read" => read(store, caller, args).await,
        "kb_find" => find_tool(store, server, caller, args).await,
        "kb_search" => search_tool(store, caller, args, search).await,
        "kb_related" if cfg!(feature = "break_related_plain_store") => {
            related_tool(store, store, server, caller, args, search).await
        }
        "kb_related" => related_tool(store, plain, server, caller, args, search).await,
        "kb_outline" => outline(store, caller, args).await,
        "kb_history" => history_tool(store, caller, args).await,
        "kb_append" => {
            refuse_protected(caller, args.text("path"))?;
            refuse_unreadable_org(store, caller).await?;
            let req = AppendRequest {
                path: args.text("path"),
                heading: args.text("heading"),
                text: args.text("text"),
            };
            let out = writes::append(store, &context(caller, args), req).await;
            let v = written(store, caller, out).await;
            indexed(store, plain, search, v, &[args.text("path")]).await
        }
        "kb_edit" => {
            refuse_protected(caller, args.text("path"))?;
            refuse_unreadable_org(store, caller).await?;
            let req = EditRequest {
                path: args.text("path"),
                expect_sha: args.text("expect_sha"),
                passage: args.text("passage"),
                replacement: args.text("replacement"),
            };
            let out = writes::edit(store, &context(caller, args), req).await;
            let v = written(store, caller, out).await;
            indexed(store, plain, search, v, &[args.text("path")]).await
        }
        "kb_replace_section" => {
            refuse_protected(caller, args.text("path"))?;
            refuse_unreadable_org(store, caller).await?;
            let req = ReplaceSectionRequest {
                path: args.text("path"),
                heading: args.text("heading"),
                text: args.text("text"),
                expect_sha: args.text("expect_sha"),
                allow_shrink: args.flag("allow_shrink"),
            };
            let out = writes::replace_section(store, &context(caller, args), req).await;
            let v = written(store, caller, out).await;
            indexed(store, plain, search, v, &[args.text("path")]).await
        }
        "kb_write" => {
            refuse_protected(caller, args.text("path"))?;
            refuse_unreadable_org(store, caller).await?;
            let req = WriteRequest {
                path: args.text("path"),
                content: args.text("content"),
                expect_sha: args.opt("expect_sha"),
                allow_shrink: args.flag("allow_shrink"),
            };
            let out = writes::write(store, &context(caller, args), req).await;
            let v = written(store, caller, out).await;
            indexed(store, plain, search, v, &[args.text("path")]).await
        }
        "kb_move" => {
            if !caller.may_write(args.text("from")) && !cfg!(feature = "break_protect_move_source")
            {
                return Err(ToolError::Protected);
            }
            if !caller.may_write(args.text("to"))
                && !cfg!(feature = "break_protect_move_destination")
            {
                return Err(ToolError::Protected);
            }
            refuse_unreadable_org(store, caller).await?;
            let req = MoveRequest {
                from: args.text("from"),
                to: args.text("to"),
            };
            let out = writes::move_note(store, &context(caller, args), req).await;
            let v = written(store, caller, out).await;
            indexed(
                store,
                plain,
                search,
                v,
                &[args.text("from"), args.text("to")],
            )
            .await
        }
        "kb_propose" => {
            let target = args.text("target");
            if !caller.may_write(target) && !cfg!(feature = "break_propose_target_protected") {
                return Err(ToolError::Write(WriteError::ProposalTarget));
            }
            refuse_unreadable_org(store, caller).await?;
            let req = ProposeRequest {
                folder: caller.folder(),
                today: server.today.as_deref().unwrap_or(""),
                fact: args.text("fact"),
                source: args.text("source"),
                stated: args.text("stated"),
                target,
            };
            let out = proposals::propose(store, &context(caller, args), req).await?;
            let mut v = written(store, caller, Ok(out.outcome)).await?;
            if let Some(m) = v.as_object_mut() {
                m.insert("id".to_owned(), json!(out.id));
            }
            Ok(v)
        }
        _ => Err(ToolError::UnknownTool),
    }
}

/// Refuses a path the caller may not change. It looks at the path only, so
/// the answer never says whether the file exists.
fn refuse_protected(caller: &Caller, path: &str) -> Result<(), ToolError> {
    if caller.may_write(path) {
        Ok(())
    } else {
        Err(ToolError::Protected)
    }
}

/// Checks the rule files at the head before a write, so a refusal comes
/// before any storage write. The organization's file: present or missing
/// goes on; any read error (a link, a submodule, an outage) refuses with
/// [`ToolError::OrgRulesUnreadable`]. The caller's preferences: a link is
/// only reported later, in the response; any other read error fails the
/// write.
async fn refuse_unreadable_org<S: Storage>(store: &S, caller: &Caller) -> Result<(), ToolError> {
    if cfg!(feature = "break_writes_org_unreadable") {
        return Ok(());
    }
    let head = store.head().await?;
    match store.read(&head, ORG_RULES).await {
        Ok(None) if cfg!(feature = "break_writes_org_absent") => {
            return Err(ToolError::OrgRulesUnreadable);
        }
        Ok(_) => {}
        Err(_) => return Err(ToolError::OrgRulesUnreadable),
    }
    match store.read(&head, &caller.preferences_path()).await {
        Ok(_) => Ok(()),
        Err(StorageError::NotAFile) if cfg!(feature = "break_writes_unreadable_any") => {
            Err(ToolError::OrgRulesUnreadable)
        }
        Err(StorageError::NotAFile) => Ok(()),
        Err(_) if cfg!(feature = "break_writes_prefs_outage") => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Puts the full rules block into kb_router's response.
fn with_full_rules(v: &mut Value, rules: &Rules) {
    if cfg!(feature = "break_success_rules") {
        return;
    }
    let Some(m) = v.as_object_mut() else { return };
    if cfg!(feature = "break_router_full_rules") {
        m.insert("absolute_rules".to_owned(), rules.absolute().to_json());
    } else {
        m.insert("rules".to_owned(), rules.to_json());
    }
}

/// Puts the short absolute rules into the success response of every tool
/// but kb_router, the same block an error carries.
fn with_rules(v: &mut Value, rules: &Rules) {
    if cfg!(feature = "break_success_rules") {
        return;
    }
    let Some(m) = v.as_object_mut() else { return };
    if cfg!(feature = "break_short_rules_success") {
        m.insert("rules".to_owned(), rules.to_json());
    } else {
        m.insert("absolute_rules".to_owned(), rules.absolute().to_json());
    }
}

fn context(caller: &Caller, args: &Args<'_>) -> CommitContext {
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
        if let Some(e) = store.encryption() {
            let backup = match e.backup {
                crate::encrypted::Backup::Confirmed => "confirmed",
                crate::encrypted::Backup::NotSet => "not confirmed: no digest set",
                crate::encrypted::Backup::Mismatch => {
                    "not confirmed: the digest is not of this master key"
                }
            };
            // The store gives a status only, never key material.
            let enc = json!({
                "master_key_set": e.master_key_set,
                "backup_confirmed": e.backup == crate::encrypted::Backup::Confirmed,
                "backup": backup,
            });
            m.insert("encryption".to_owned(), enc);
        }
        if cfg!(feature = "break_status_rules_on_success") {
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

/// A file as kb_read and kb_outline see it: the path, the commit it was
/// read at, the commit the rules were read at, the file and the rules.
struct Loaded {
    path: String,
    at: CommitId,
    rules_at: CommitId,
    file: FileAtCommit,
    rules: Rules,
}

/// Reads the file at `at` (default: the head) and the rules at the head,
/// for kb_read and kb_outline. The head is resolved once, so without `at`
/// the file and the rules come from the same commit.
///
/// The path follows the read rule ([`ReadPath`]), wider than the write rule.
/// A path in another person's `users/<folder>/personal/` gets exactly the
/// answer of a missing file: the commit is checked the same way, the file
/// itself is never opened, so no error it could raise tells that it exists.
async fn load<S: Storage>(
    store: &S,
    caller: &Caller,
    args: &Args<'_>,
) -> Result<Loaded, ToolError> {
    let raw = args.text("path");
    let path = match ReadPath::parse(raw) {
        Ok(p) => p,
        Err(_) if cfg!(feature = "break_read_path") => ReadPath::unchecked(raw),
        Err(rule) => return Err(ToolError::InvalidPath(rule)),
    };
    let asked = args.opt("at").map(commit_arg).transpose()?;
    let head = store.head().await?;
    let at = asked.unwrap_or_else(|| head.clone());
    if !caller.may_read(path.as_str()) {
        if cfg!(feature = "break_read_personal_answer") {
            return Err(ToolError::Protected);
        }
        if cfg!(feature = "break_read_personal_commit") {
            return Err(ToolError::FileNotFound);
        }
        return match store.list(&at, "").await {
            Ok(_) => Err(ToolError::FileNotFound),
            Err(StorageError::NotFound) => Err(ToolError::CommitNotFound),
            Err(e) => Err(e.into()),
        };
    }
    let file = match store.read(&at, path.as_str()).await {
        Ok(Some(f)) => f,
        Ok(None) => return Err(ToolError::FileNotFound),
        Err(StorageError::NotFound) => return Err(ToolError::CommitNotFound),
        Err(e) => return Err(e.into()),
    };
    let rules_at = if cfg!(feature = "break_read_rules_at_head") {
        at.clone()
    } else if cfg!(feature = "break_read_rules_commit") {
        store.head().await?
    } else {
        head
    };
    let rules = Rules::read(store, &rules_at, caller).await?;
    Ok(Loaded {
        path: path.as_str().to_owned(),
        at,
        rules_at,
        file,
        rules,
    })
}

/// kb_read: the whole file, or with `section` only that section, with the
/// file's blob sha (the expect_sha the writes take), the commit and the
/// rules.
async fn read<S: Storage>(store: &S, caller: &Caller, args: &Args<'_>) -> Result<Value, ToolError> {
    let l = load(store, caller, args).await?;
    let section = args.opt("section");
    let content = match section {
        None => l.file.content.as_str(),
        Some(heading) => section_text(&l.file.content, heading)?,
    };
    let mut v = json!({
        "path": l.path,
        "commit": l.at.as_str(),
        "rules_commit": l.rules_at.as_str(),
        "sha": l.file.sha.as_str(),
        "content": content,
    });
    if let (Some(heading), Some(m)) = (section, v.as_object_mut()) {
        m.insert("section".to_owned(), json!(heading.trim()));
    }
    with_rules(&mut v, &l.rules);
    Ok(v)
}

/// The text of the section `heading` opens, its heading line included, up
/// to the next heading of the same or a higher level. A missing heading
/// lists the headings; a heading found more than once is refused.
fn section_text<'c>(content: &'c str, heading: &str) -> Result<&'c str, ToolError> {
    let lines = markdown::lines_of(content);
    let headings = markdown::headings(&lines);
    let target = match markdown::find(&headings, heading) {
        markdown::Found::One(h) => h,
        markdown::Found::Missing if cfg!(feature = "break_read_section_missing") => {
            return Ok(content);
        }
        markdown::Found::Missing => {
            return Err(ToolError::Write(WriteError::HeadingMissing {
                existing: headings.iter().map(|h| h.text.clone()).collect(),
            }));
        }
        markdown::Found::Repeated(_, first) if cfg!(feature = "break_read_section_repeated") => {
            first
        }
        markdown::Found::Repeated(count, _) => {
            return Err(ToolError::Write(WriteError::HeadingRepeated { count }));
        }
    };
    let end = markdown::section_end(&headings, target, lines.len());
    let starts = markdown::line_starts(content, &lines);
    Ok(&content[starts[target.line]..starts[end]])
}

/// kb_outline: every heading of the file with the level, the byte size and
/// the line range (from 1, both ends included) of its section, with the
/// file's blob sha, the commit and the rules. No note text but the heading
/// lines.
async fn outline<S: Storage>(
    store: &S,
    caller: &Caller,
    args: &Args<'_>,
) -> Result<Value, ToolError> {
    let l = load(store, caller, args).await?;
    let content = &l.file.content;
    let lines = markdown::lines_of(content);
    let headings = markdown::headings(&lines);
    let starts = markdown::line_starts(content, &lines);
    let sections: Vec<Value> = headings
        .iter()
        .map(|h| {
            let end = markdown::section_end(&headings, h, lines.len());
            json!({
                "heading": h.text,
                "level": h.level,
                "bytes": starts[end] - starts[h.line],
                "first_line": h.line + 1,
                "last_line": end,
            })
        })
        .collect();
    let line_count = if content.is_empty() { 0 } else { lines.len() };
    let mut v = json!({
        "path": l.path,
        "commit": l.at.as_str(),
        "rules_commit": l.rules_at.as_str(),
        "sha": l.file.sha.as_str(),
        "bytes": content.len(),
        "lines": line_count,
        "sections": sections,
    });
    with_rules(&mut v, &l.rules);
    Ok(v)
}

/// kb_find: the search at `at` (default: the head) and the rules at the
/// head, named as `rules_commit`, as kb_read does. See [`crate::find`].
async fn find_tool<S: Storage>(
    store: &S,
    server: &ServerInfo,
    caller: &Caller,
    args: &Args<'_>,
) -> Result<Value, ToolError> {
    let text = args.text("text");
    find::check_text(text).map_err(ToolError::Find)?;
    let area = find::check_area(args.text("area")).map_err(ToolError::Find)?;
    let asked = args.opt("at").map(commit_arg).transpose()?;
    let head = store.head().await?;
    let at = asked.unwrap_or_else(|| head.clone());
    let found = match find::find(store, server.find_plan, caller, text, &area, &at).await {
        Ok(f) => f,
        Err(FindError::Refused(r)) => return Err(ToolError::Find(r)),
        Err(FindError::CommitNotFound) => return Err(ToolError::CommitNotFound),
        Err(FindError::Storage(e)) => return Err(e.into()),
    };
    let rules = Rules::read(store, &head, caller).await?;
    let mut v = found.to_json(server.find_plan);
    if let Some(m) = v.as_object_mut() {
        m.insert("rules_commit".to_owned(), json!(head.as_str()));
    }
    with_rules(&mut v, &rules);
    Ok(v)
}

/// kb_search: the answer and the rules at the head.
async fn search_tool<S: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    caller: &Caller,
    args: &Args<'_>,
    search: Option<&Backend<'_, E, V>>,
) -> Result<Value, ToolError> {
    let query = args.text("query");
    search::check_query(query).map_err(ToolError::Search)?;
    let Some(b) = search else {
        return Err(ToolError::Search(SearchError::NotConfigured));
    };
    let include = search::Include {
        logs: args.flag("include_logs"),
        proposals: args.flag("include_proposals"),
    };
    let answer = match search::search(store, b, caller, query, include).await {
        Ok(a) => a,
        Err(SearchError::Storage(e)) => return Err(e.into()),
        Err(e) => return Err(ToolError::Search(e)),
    };
    let head = CommitId::new(answer.head.clone());
    let rules = Rules::read(store, &head, caller).await?;
    let mut v = answer.to_json();
    with_rules(&mut v, &rules);
    Ok(v)
}

/// kb_related: the candidates at the head, read through `plain`, and the
/// rules at the head. See [`crate::related`].
async fn related_tool<S: Storage, P: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    plain: &P,
    server: &ServerInfo,
    caller: &Caller,
    args: &Args<'_>,
    search: Option<&Backend<'_, E, V>>,
) -> Result<Value, ToolError> {
    let source = related::Source {
        path: args.text("path"),
        section: args.text("section"),
    };
    let head = store.head().await?;
    let answer = related::related(plain, server.find_plan, caller, source, &head, search).await?;
    let rules = Rules::read(store, &head, caller).await?;
    let mut v = answer.to_json();
    with_rules(&mut v, &rules);
    Ok(v)
}

/// kb_history: the commits of one path between two dates, from the head,
/// and the rules at the head, named as `rules_commit`. See
/// [`crate::history`].
async fn history_tool<S: Storage>(
    store: &S,
    caller: &Caller,
    args: &Args<'_>,
) -> Result<Value, ToolError> {
    let req = history::Request {
        path: args.text("path"),
        since: args.text("since"),
        until: args.opt("until"),
    };
    let head = store.head().await?;
    let found = history::history(store, caller, &head, &req, &history::Limits::DEFAULT).await;
    let found = match found {
        Ok(h) => h,
        Err(history::HistoryError::Refused(r)) => return Err(ToolError::History(r)),
        Err(history::HistoryError::CommitNotFound) => return Err(ToolError::CommitNotFound),
        Err(history::HistoryError::Storage(e)) => return Err(e.into()),
    };
    let rules = Rules::read(store, &head, caller).await?;
    let mut v = found.to_json();
    if let Some(m) = v.as_object_mut() {
        m.insert("rules_commit".to_owned(), json!(head.as_str()));
    }
    with_rules(&mut v, &rules);
    Ok(v)
}

/// After a write landed: re-embeds the paths it changed and says how that
/// went under `index`. A failure never undoes the write; the scheduled
/// sync repairs the index later.
async fn indexed<S: Storage, P: Storage, E: Embedder, V: VectorIndex>(
    store: &S,
    plain: &P,
    search: Option<&Backend<'_, E, V>>,
    v: Result<Value, ToolError>,
    paths: &[&str],
) -> Result<Value, ToolError> {
    let mut v = v?;
    let Some(b) = search else {
        return Ok(v);
    };
    let Some(commit) = v.get("commit").and_then(Value::as_str).map(CommitId::new) else {
        return Ok(v);
    };
    // Through the plain store, so the sealed backstop in reindex sees text
    // still encrypted rather than text the encrypting store opened.
    let result = if cfg!(feature = "break_search_plain_store") {
        search::reindex(store, b, &commit, paths).await
    } else {
        search::reindex(plain, b, &commit, paths).await
    };
    let note = match result {
        Ok(_) => "updated".to_owned(),
        Err(e) => format!("not updated, the scheduled sync retries: {e}"),
    };
    if let Some(m) = v.as_object_mut() {
        m.insert("index".to_owned(), json!(note));
    }
    Ok(v)
}

/// The response to a write: the new commit, the file and its new blob sha,
/// and the rules at the new commit. The write has landed even when the
/// rules cannot be read afterwards; the response then says so with
/// `rules_unavailable: true` and, when a second read succeeds, carries the
/// short absolute rules in `absolute_rules`.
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
    if let Ok(rules) = Rules::read(store, &out.commit, caller).await {
        with_rules(&mut v, &rules);
        return Ok(v);
    }
    let absolute = if cfg!(feature = "break_written_absolute_rules") {
        None
    } else {
        Rules::read(store, &out.commit, caller)
            .await
            .ok()
            .map(|r| r.absolute().to_json())
    };
    if let Some(m) = v.as_object_mut() {
        if !cfg!(feature = "break_written_rules_unavailable") {
            m.insert("rules_unavailable".to_owned(), json!(true));
        }
        if let Some(a) = absolute {
            m.insert("absolute_rules".to_owned(), a);
        }
    }
    Ok(v)
}
