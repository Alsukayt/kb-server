# Changelog

All notable changes are listed here, newest first. The versions follow
semantic versioning. Before 1.0.0 a minor version may change the structure of
a notes repository. A release that does so ships a migration and says so here.

## 0.4.3 (20 December 2026)

No migration, no new secret and no new setting. A saved index state loads
as before.

### Fixed

- The search sync no longer deletes vector ids it never wrote. A first build
  used to clear up to 64 ids past every file, about 7,000 ids for a base of
  116 notes, and Vectorize refused that delete, so the run failed after its
  upserts and every hourly run embedded the whole base again. A file now
  clears only the ids from its new section count up to the count the state
  recorded for it; a removed file clears all its ids; a new file clears
  none. The sweep up to 64 ids is kept only for a file whose old count is
  unknown: a rebuild after the state was lost, or a saved state without a
  count.
- Deletes go in calls of at most 100 ids. Vectorize documents no limit for
  deleteByIds, so the value is chosen low. The calls count in the budget of
  a run, so a run never passes it; ids past the budget wait in the state.
- A delete that fails no longer loses the run's work. The state is saved
  with the embedded files indexed before their unused ids are deleted.
  Those ids stay in the state as pending and a later run deletes them, also
  when the index is already at the head.
- A run that embeds over 1000 sections reserves one upsert call per 1000
  vectors, so pending deletes can no longer push it past its budget.

## 0.4.2 (20 December 2026)

No migration, no new secret and no new setting.

### Fixed

- The scheduled search sync failed at its first embedding call on a real
  notes base, logged as `class=RustError-0`. That label was wrong: worker
  0.8.7 turns a JavaScript Error into a variant the 0.4.1 code did not read,
  so a refusal by Workers AI itself was labelled RustError and lost its name
  and code. The Worker now calls the Workers AI binding as a JavaScript
  object, as it already did for Vectorize. A refusal keeps its error name and
  marked code in the log field, and the answer is read through JSON, with
  rows that arrive as typed arrays turned into plain lists.
- A call that Workers AI refuses as too large (too long, too large, too many
  tokens, context length, codes 3006 or 413) is tried again once, in two
  halves. A second refusal fails the run. The calls reserved for each run
  include that retry, so a run still stays inside its request budget.

### Changed

- One embedding call now holds at most 16 sections and 16 KB of text, half
  the earlier caps. The bge-m3 page states a context window of 60,000 tokens
  and no batch limit; 16 KB of Arabic is about 8,000 tokens at worst.

## 0.4.1 (20 December 2026)

No migration, no new secret and no new setting.

### Changed

- A failed scheduled search sync now adds one field to its log line, for
  example `CRON /search-sync 500 45904ms subrequests=165
  fail=embed,items=32,bytes=30120,class=InferenceUpstreamError-3006`. It names
  the stage (read, embed, upsert, delete, state_load, state_save), the item
  and byte counts of the failed call, and the error class. The class is the
  error name from a fixed list (any other name is `Other`) and a code: a
  Workers AI code only right after `AiError: ` or `AiGatewayError: ` and only
  when it is on the Workers AI error list, or a Vectorize code only right
  after `code = ` or `code: ` with four or five digits starting with 4 or 5.
  Otherwise the code is 0. Digits elsewhere in a message are never taken. A
  storage error logs `class=Storage-<status>,store=<label>`, a fixed label
  per error kind, never its text. Only failures inside the scheduled sync
  set the field, never a search request.

## 0.4.0 (19 December 2026)

No migration, no new secret and no new setting.

### Added

- `scripts/setup-codex.ps1` and `scripts/setup-codex.sh` set up Codex on another
  machine: they add the server entry to the Codex config, copy the template
  skill (and one extra skill folder if named), write a marked block in
  `AGENTS.md` and run `codex mcp login`. They back up the files they change,
  and a rerun changes nothing. `--dry-run` shows the changes. They handle no
  token. The setup guides describe them.
  They stop and change nothing when a file is in a shape they do not fully
  understand: a begin marker without its end marker, a multi line value in
  the entry to replace, an entry written in another TOML form, or mixed line
  endings. They keep the file's line endings and replace the block in place.

### Fixed

- Search by meaning failed on every call. The Worker handed Workers AI its
  input as a map, which the runtime turns into a JavaScript `Map`, so the
  model found no `text` and `kb_search` and the index sync both answered
  "the search provider failed". The input is now a typed struct, which
  becomes a plain object. The scripted Worker test now runs the real
  conversion against a stand in binding (item 20), which the unit tests of
  the JSON shape could not do. One embed call is also capped at 32 KB of
  text as well as 32 texts, so a batch of long sections cannot pass the
  context window of the model. A new guard, `break_search_embed_bytes`.
- The search index sync no longer fails partway on a large note. A run now
  counts the embed calls of every note it reads before it takes the note, and
  leaves the note for the next run when the calls do not fit. A note that
  could not fit even an empty run (about 100 sections of 8 KB on the free
  plan) is skipped, so the rest of the notes still get indexed. `kb_search`
  then answers with `skipped_files`, a count and never a path. A new guard,
  `break_search_embed_calls`.

### Changed

- The search index sync resumes. Before, a notes repository of 30 or more
  folders never got its index on the Workers Free plan, because one hourly
  run could not list the whole tree. Now the cursor of the walk is kept in
  the index state, and each run lists and reads what its request budget
  allows, then the next run goes on, until the whole tree is indexed. A
  base of 40 folders and 400 notes takes about 21 hourly runs on the free
  plan. The pass reads at the commit it began at, so a head that moves
  meanwhile misses nothing; the next pass brings the index to the new head
  and drops deleted notes. Folders marked sensitive and encrypted folders
  are still never indexed, across runs too. A `kb_search` answer holds
  `sync` while a pass runs, with counts only. No migration: an index state
  saved by the older version is read as it is. A new guard,
  `break_search_walk_markers`.
- A write accepts a skill file at `skills/<name>/SKILL.md`, with `<name>`
  in lowercase. Before, the path rule refused every capital but
  `README.md`, so a skill could not be written through the server.
  `SKILL.md` stays refused anywhere else, and `Skill.md`, `SKILL.MD` and
  capitals in folder names stay refused.
- The path rule refuses a last segment equal to `skill.md` in any case,
  such as `skill.md` or `Skill.md`, except exactly `SKILL.md` at
  `skills/<name>/`. `skill.md` and `SKILL.md` are one file on Windows and
  macOS, as `readme.md` and `README.md` are.
- docs/SETUP.md and docs/SETUP.ar.md have a section on connecting ChatGPT,
  and say that Codex signs in on each machine with `codex mcp login`.

- The skill in `skill/kb-notes` and the example `preferences.md` say where a
  fact is saved: in the note of its subject, in one place, moved and not
  copied when it was misplaced.
- The monthly tidy in docs/TIDYING.md and in the skill tells the assistant to
  flag a section whose nearest sections by `kb_related` all sit in one other
  note, as a likely misplaced fact. The owner decides.
- docs/SETUP.md and docs/SETUP.ar.md say that the server sends the section
  `## Absolute rules` of `preferences.md` with every answer, and what is sent
  without it.

## 0.3.1 (16 December 2026)

No migration, no new secret and no new setting. The release build of 0.3.0
stalled before it started, so 0.3.0 has a tag and no download. This release
holds everything in 0.3.0.

### Added

- `kb-migrate` lists the lines it finds that still name a path it moves, with
  the file and the line number, after the first run and on a dry run. It does
  not change them. A path with a space in its name is not found in plain text
  or backticks.
- `kb-migrate` says at the end of the first run on a flat base that a second
  run is needed, and prints the command. docs/SETUP.md and docs/SETUP.ar.md
  describe both runs in step 15, with what to look at in the notes after them.
- Check 1 warns on a missing path that a router names in plain text. Before,
  only links, wikilinks and backticks were read.

### Changed

- Check 6 no longer reports a value that was cut short with three or more
  dots, or with the one character ellipsis, when fewer than 12 characters of
  it are left (3 for a password in an address). A note of plain words in
  brackets right after the dots, such as `...[truncated token]`, does not
  count as part of the value. The value is still reported when another word
  on its line could be the rest of it.

### Security

- Check 6 reports a whole token or password with four or more dots in a row
  beside or inside it. Before, four dots hid the value. A push that passed
  may now fail: if so, replace the secret, then remove it from the note.

## 0.3.0 (15 December 2026)

Version 0.3. A server at 0.3 works on a base at schema version 2, so there is
no migration and no new secret. Nothing in your `wrangler.toml` has to change
for the server to run: without the two search bindings it works as 0.2, and
`kb_search` says that search is not configured. To get search, copy the
search block of the new `wrangler.toml` into yours and create the index
first (docs/SETUP.md, step 17). Calls to Workers AI and Vectorize have not
yet run against the real services; the tests use fakes.

### Added

- `kb_search(query, include_logs, include_proposals)`: search by meaning
  over a Vectorize index of section embeddings from Workers AI
  (`@cf/baai/bge-m3`). Read grants have it. Each hit names the path, the
  heading, the line range, a score and a snippet read from git; the answer
  names the indexed commit and whether it is behind the head. Folders
  marked sensitive are never embedded, and vector metadata never holds
  note text. Writes re-embed what they changed; the hourly trigger syncs
  the rest; `KB_SEARCH_REBUILD` rebuilds from git. One answer reads at
  most 30 folders and notes; `complete` and `stopped` say when there may
  be more. New bindings `AI` and
  `VECTORIZE`: create the index first (docs/SETUP.md, step 8).
- `kb_related(path, section)`: up to 5 sections of other notes nearest to
  one section, to look for notes that disagree. Read grants have it. The
  answers are candidates and say so; the server judges nothing. It uses
  the index of `kb_search`. Without the index, or when the allowance is
  used up or rate limited, it compares shared words over the notes
  `kb_find` may read and says why. It never returns logs, proposals, `archive/`, folders marked
  sensitive or another person's private notes, and never embeds a note
  from a marked folder. `complete`, `stopped` and `section_cut` say what
  an answer may miss. No new binding and no new setting.
- `kb_propose(fact, source, stated, target, reason)`: a write tool that
  appends one proposed fact to the caller's own file
  `users/<login>/proposals/YYYY-MM.md` and returns its id. A proposal holds
  the fact, its source, the day it was stated, the day it was proposed, the
  note it should go into, the client and the status `proposed`. Proposals
  are not notes: `kb_router` never routes them, `kb_find` skips them unless
  the area is a proposals folder, `kb_search` unless `include_proposals` is
  set, and another person's proposals are private like `personal/`. Only
  the owner accepts one: the assistant writes the fact into the target
  with the normal tools, then marks the entry with `kb_edit`, changing
  `status: proposed` to `status: accepted <commit>` or `status: rejected`.
  `kb_edit` in a proposals file changes that one line and nothing else, so
  an entry is never deleted. The other write tools refuse proposals files.
  The server needs its clock for the month, so the Worker sets it.
  kb-checks: check 2 does not ask a router to name a proposals file, check 9
  warns on a wrong layout or a size above the log warn limit, and check 10
  skips them. The monthly tidy lists the open proposals
  (docs/TIDYING.md).
- `kb_history(path, since, until)`: the commits that changed one file or
  folder between two dates, newest first, at most 50, each with its id, its
  date, and the reason and the client of its commit message. Read grants
  have it. It never returns note text or a diff. A range with 200 commits or
  more is refused. Another person's personal folder is answered as a path
  with no history. Commits to logs and proposals are left out unless the
  path is inside them. It answers "what changed in project X this week".
- Closing a piece of work, in `skill/kb-notes` and in the example
  `preferences.md`: before an assistant says that work is done, it records
  what was decided and done, with the reason and the date, in the file each
  belongs to, updates `open-threads.md` of every project it touched, and
  writes these now (with a read grant only, it lists them for the person).
  Nothing in the server enforces it, because a server cannot see when a
  chat ends.
- The skill now teaches all fourteen tools, including `kb_search`,
  `kb_propose` and `kb_history`, and the use of proposals.
- The monthly tidy has a step that looks for notes that disagree, in
  `skill/kb-notes` and docs/TIDYING.md. It lists the pairs and fixes
  nothing by itself.
- People and organisations: an optional convention, `people/<slug>.md` and
  `orgs/<slug>.md`, each with a Now section, one line of aliases and links
  to where the entity appears. kb-checks check 11 warns when two entity
  files share an alias, compared without case, and when a router names an
  entity that has no file. No migration: the folders are optional.
- The setup guides: docs/SETUP.md step 8 and docs/SETUP.ar.md create the
  search index and say what happens without it; step 17 has a part for
  updating from 0.2 to 0.3. The ARCHITECTURE document has sections on
  search by meaning and on proposals, and a row in the tool table for each
  new tool.

### Changed

- Only kb_router returns the standing rules whole. Every other tool, on
  success as on error, returns only the short absolute rules under
  `absolute_rules`: the Absolute rules section of each rule file, in the
  owner's order. The success key `rules` is gone from those tools. Each
  rule file has its own cap: 1000 bytes for the section, 300 bytes for the
  first section that stands in when there is none. An empty section sends
  nothing. `left_out_lines` above 0 means: call kb_router for the whole
  rules. Put the rule broken most often on the last line of the section.
  kb_status carries no rules, as before.

## 0.2.0 (14 December 2026)

Version 0.2, for notes bases that grow large. A server at 0.2 works on a base
at schema version 1. To get `.kb/limits.toml` and schema version 2, run
`kb-migrate <folder>` on a clean clone (docs/SETUP.md, step 17). Nothing new
has to be set up: no new secret and no new required setting.

### Added

- `kb_outline(path, at)`: the headings of one file at one commit, with the
  level, the size in bytes and the first and last line of each section,
  the file's blob sha and the rules. Read grants have it. The read rule and
  the private folders work as for `kb_read`. An encrypted file is outlined
  from its plain text.
- `kb_read` takes an optional `section`: a heading line, matched as
  `kb_append` matches it. It returns only that section, with the file's
  blob sha, the commit and the rules. A missing heading lists the headings;
  a heading found twice is refused.
- `kb_replace_section(path, heading, text, expect_sha, reason)`: a write
  tool that replaces the body of one section and keeps its heading line. It
  has every guard of `kb_edit`, and refuses a missing or repeated heading
  and a text that would change the outline (a heading of the same or a
  higher level, or an unclosed code fence). Write grants only.
- The section "Now": `kb_append` refuses it and points to
  `kb_replace_section`. Each project `overview.md` in `example-notes/`
  starts with one.
- Tool descriptions say to outline a large file first and read one
  section, and that "Now" is replaced, never appended to.
- Size limits in `.kb/limits.toml`: a warn limit and a hard limit for a
  note, and a limit for the root router and for an area router. Defaults
  when the file is missing: 16384, 32768, 8192 and 16384 bytes. The file is
  read strictly; a malformed file refuses every write that changes a size,
  and fails kb-checks.
- `kb_append`, `kb_edit`, `kb_replace_section` and `kb_write` refuse a
  result above the limit of the file, unless the write makes the file
  smaller. A router holds to its router limit. The refusal says to split
  the note. Sizes are bytes of plain text, before encryption.
- kb-checks check 10: a note above the warn limit warns; the root router or
  an area router above its limit fails. archive/ and encrypted files are
  skipped.
- Schema version 2: `kb-migrate <folder> [--dry-run]` on a base at version
  1 adds `.kb/limits.toml` with the defaults and sets the schema version to
  2. Nothing else changes. `example-notes/` is at version 2.
- `kb_router` takes an optional `area` (`root`, `projects`, or `users/` and
  your own folder). With it, the answer holds only that router, the rules
  and the list of areas. Without it, the answer is the same as in version
  0.1. Another person's folder is never an area. The default is not
  changed: it waits for a measurement on a large base.
- Check 2 also warns on a router line that holds a date or is longer than
  300 characters. Code fences and frontmatter are not looked at.
- New read tool `kb_find(text, area, at)`: exact text search inside one
  area at one commit. Each hit gives path, heading, line and a snippet.
  At most 50 hits and 16 KiB per answer; `complete` is false and
  `stopped` names the cap when it stops early. Read grants see it.
- `kb_find` skips the top level `logs/` unless the area is `logs` or a
  folder inside it.
- `kb_find` never searches another person's `personal/` folder (an area
  inside one answers like a missing area), dot folders, `archive/` unless
  the area is in it, or folders marked sensitive (counted in
  `skipped_sensitive`).
- New optional setting `KB_FIND_PLAN`: `free` (the default) reads small
  areas note by note and refuses an area that needs more than 22 reads;
  `paid` reads the commit as one archive for the Workers Paid plan. A
  budget guard counts bytes and requests and refuses before the platform
  would end the request.
- Storage interface: a new `archive` operation with a default, implemented
  by the in memory store and by the GitHub adapter (tarball endpoint, the
  download fetched without the token, gzip and tar unpacked in pure Rust).
- Run logs: `logs/<name>/YYYY-MM.md`, not routed and never read by
  `kb_router`, readable by `kb_read`. Only `kb_append` changes them, and it
  creates a missing month file with the title `# <name> log` and the
  heading `## Entries`. `kb_edit`, `kb_write` and `kb_move` refuse any path
  in `logs/`, as source or destination.
- Logs get their own limits in `.kb/limits.toml`: `log_warn_bytes`
  (65536) and `log_max_bytes` (131072). Both may be left out and then take
  their defaults; given, they are read as strictly as the other keys.
  `kb_append` refuses a log above `log_max_bytes`; notes keep the note
  limits. `kb-migrate` writes the two keys.
- Check 9, names and logs (warns): a log path outside the layout, a log
  file above `log_warn_bytes`, a decision entry in a project's
  `decisions.md` with more than 15 lines under its heading, a heading that names a session or a date, and a project
  folder missing `overview.md`, `decisions.md` or `open-threads.md`.
  Headings in logs, `archive/`, `skills/` and a project's `log/` folder are
  not looked at, and a date in a heading of a project's `decisions.md` is
  allowed.
- The skill `skill/kb-notes/SKILL.md`: how an assistant reads (the root
  router, then one area, `kb_outline` before `kb_read` with a section,
  `kb_find` for exact text), how it writes (`kb_replace_section` for Now,
  history to the month log, a size refusal answered by splitting) and the
  monthly tidy.
- `docs/TIDYING.md`: the monthly tidying procedure. For each large note the
  assistant proposes a new Now, moves old entries to the month logs or to
  `archive/`, and splits what is too big. The owner approves before
  anything is written. It is a procedure, not server code.

### Changed

- The server now has ten tools: five read (`kb_status`, `kb_router`,
  `kb_read`, `kb_find`, `kb_outline`) and five write (`kb_append`,
  `kb_edit`, `kb_replace_section`, `kb_write`, `kb_move`). A read grant sees
  only the first five.
- Every write that changes a size reads `.kb/limits.toml` first: one more
  storage request. The scripted test counts a write at 23 to 24 requests.
- `kb_move` holds a router destination to its router limit. A move of a
  note is not held to the note limit.
- The tool descriptions of `kb_append`, `kb_read`, `kb_router` and
  `kb_outline` say how to read one section and that Now is replaced.
- `example-notes/` shows the 0.2 conventions: a section Now in each project
  overview, a month log under `projects/<slug>/log/`, router lines for the
  logs, and `.kb/limits.toml`. It still reports 0 fail and 0 warn.
- `docs/ARCHITECTURE.md`, `docs/SETUP.md` and `docs/SETUP.ar.md` describe
  version 0.2: the note structure, the new tools, the size limits and how
  they fail closed, the ten checks, and the update from 0.1.
- `wrangler.toml` carries a comment on the fetch redirect default that
  changes for compatibility dates from 2026-12-22. The project sets the
  redirect mode of every request, so it does not depend on the default. The
  compatibility date is unchanged.
- The report format of the checks and `checks/README.md` count ten checks.

### Known limits of version 0.2

- A month log that reaches the log hard limit must be split by hand.
- Check 10 cannot see the size of an encrypted note. The server still holds
  every write to the limit.
- The size limits and the `kb_find` budgets are chosen, not measured on a
  large base or on a deployed Worker.

## 0.1.0 (12 December 2026)

The first release. Before it, a full setup was followed end to end on
Cloudflare's free plan: a deploy from source, a sign in, and a write that
landed as a commit, with ChatGPT (Codex) as the client. The storage adapter
also ran against a private GitHub repository. The number moves to 1.0.0
after wider use.

### What it contains

- The core, with no platform or provider library in it: routing, the seven
  tools (`kb_status`, `kb_router`, `kb_read`, `kb_append`, `kb_edit`,
  `kb_write`, `kb_move`), the write guards, rules injection, and the login
  logic.
- One router per area: the root `README.md`, `projects/README.md` and each
  `users/<login>/README.md`, put together by `kb_router` at one commit.
- Two layers of rules: the person's `preferences.md` and an organization
  file `rules/org.md`, organization first. Write tools refuse `rules/` and
  other people's folders. Error answers carry only the short absolute rules.
- Storage adapter for GitHub, through the Git Data API with a branch check
  right before the move.
- Platform adapter for Cloudflare Workers, with the login store in a Durable
  Object and an hourly sweep.
- Login that follows the MCP specification of 28 July 2026: Client ID
  Metadata Documents, dynamic registration off by default, PKCE with S256
  only, a consent page with a read or write choice, GitHub as the sign in,
  an allowed list on the permanent account id, and a revoke command.
- A folder per person under `users/`, a stable identity map
  `.kb/identities.toml`, and a schema version file `.kb/schema.toml`.
- The eight checks (`kb-checks`) and a workflow for a notes repository.
- `kb-migrate`, which moves a flat base (schema 0) into the first schema.
- Optional encryption per folder, off until folders are listed in the
  secret `KB_ENCRYPTED_FOLDERS`: AES-256-GCM per file, a data key per
  folder wrapped by a master key, writes refused until a backup of the key
  is confirmed. `kb-keys` makes the key, its backup digest, and rotates.
- A release bundle with the built Worker, `wrangler.toml`, and
  `package.json` with its lock for `npm ci`.
- An example notes repository with invented content.
- The setup guide in English and a short one in Arabic.

### Known limits

- The Worker pins workers-rs 0.8, because the MCP library it uses
  (turbomcp-wasm 3.7.2) does. Version 0.9 is not used.
- `kb_read` with `at` accepts any commit that GitHub serves for the
  repository, including one no branch reaches. The privacy rule looks at the
  path at that commit, so a note that was outside `personal/` in an older
  commit and was moved in later stays readable at that older commit. Keep
  private notes in `personal/` from the first commit. A check and real
  deletion come in version 2.
- A narrow race in the GitHub adapter: a branch reset to an ancestor of the
  head, landing between the adapter's last head check and the move, is not
  caught.
- One call changes one file. A change over several files is several commits,
  with inconsistent states in between. Renames are one commit.
- Real deletion does not exist. Git keeps history.
- A kb_edit or kb_append heading must be an ATX heading. Setext headings are
  not read.
- Dynamic client registration, when turned on, is kept only as a fallback.
- The login store is one Durable Object for every request. It is enough for
  one person or a small team.
- A metadata document host name that resolves to a private address is not
  caught. Details are in SECURITY.md.
- Check 6 does not find a token split over two lines, or the body of a
  private key without its first line.
- A link or a submodule in the notes repository is refused, not followed.
- The tool schemas and descriptions have not been shown to a real MCP client
  and the sign in has not run in a real browser against Cloudflare. The setup
  walk is the first test of that.
- Encryption: see the encryption section of docs/SETUP.md. Names, lengths
  and timing stay visible, rotation does not protect against a leaked old
  key, and text written before a folder was listed stays readable in older
  commits. Before a listed folder's first key the server looks below it at
  most 12 times, so the first encrypted write must come while the folder
  holds few files.
- Skills in `skills/` are not yet run through SkillEvaluator in CI. That step
  waits for the owner's decision on installing Python in CI.
