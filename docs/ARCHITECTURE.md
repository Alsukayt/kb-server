# Knowledge Base Template: Architecture

22 November 2026

## Overview

The template gives an AI assistant one private, lasting memory of a person or a team. The memory is plain markdown in a git repository. A small server with a login sits in front of it, tells the assistant which file to read, gives it the owner's rules, and writes changes back as commits.

The problem it solves: every new chat starts by explaining the same context again, and separate assistant projects cannot see each other. One repository, read from any device and any client that supports remote MCP connectors, removes that.

Version 0.2 is for a base that has grown. A large note costs a whole read for one line, and a note that is only ever appended to keeps its current truth under its history. Version 0.2 adds a section Now that is replaced, month logs for history, tools that read one section or one area, size limits that the write tools enforce, and a monthly tidying procedure (docs/TIDYING.md). The sections Note structure, Size limits and Tools and write guards describe it.

Version 1 is built for one person. Every interface is designed so it can carry a team or an organization later (see Extending to organizations).

Design principles:

- **Git is the source of truth.** The server is a cache that can be rebuilt. If it is abandoned, the notes and their full history survive.
- **Structure before search.** A hand written index file sends each question to a path. Versions 1 and 0.2 have no embeddings and no ranking. Version 0.3 adds search by meaning as one more tool, for a question that no router line covers. It never replaces the router.
- **Rules travel with every answer.** kb_router returns the owner's standing rules whole, and every other answer but kb_status's carries the short absolute rules, rather than leaving them in a file the assistant may skip.
- **Every write is guarded.** A write that could land in the wrong place fails and says why.
- **Measure before building.** Each part was kept only after a test whose failure would have changed what got built.
- **Replaceable parts.** The hosting platform and the storage provider sit behind adapters.

## How it works

```
Assistant (any client with remote MCP support)
    |
    |  MCP call
    v
Server
    Login check            <---->  GitHub login (confirms who signs in)
    Router and standing rules
    Fourteen tools, write guards
    Storage adapter
    |
    |  reads, commits
    v
Notes repository (private git, markdown, the only lasting copy)
    ^
    |  git push
    |
Editors (local editor or the web)
```

The assistant signs in once, then every call passes the login check, gets the router and the rules, and reaches the notes only through the storage adapter. People edit the same repository directly with any editor; the server does not care how a change arrived.

## Components

Seven parts. Only the notes repository holds anything that cannot be rebuilt.

| Component | What it does | Where it lives |
| --- | --- | --- |
| Notes repository | Markdown notes and their history. The only lasting layer. | A private git repository |
| Router, README.md | Trigger phrases pointing at file paths. Holds no facts. One at the root and one in each top level folder. | Root of the notes repository |
| Standing rules, users/<login>/preferences.md and rules/ | Each person's rules for every output (format, language, tone, what to ask first), plus an organization's rules when there is one. | Each person's folder, and rules/ for the organization |
| Server | Remote MCP server: login, routing, rules injection, guarded writes. | A serverless platform. Cloudflare Workers first. |
| Storage adapter | Reads files and commits changes. | Inside the server. GitHub first. |
| Checks | Integrity and safety checks on every push. | CI in the notes repository |
| Client | Any assistant that supports remote MCP connectors. | The user's side |

The server keeps no copy of the notes. Every response is read from the repository at request time.

## Note structure

The folder a note sits in is its metadata. A project lookup becomes a few path reads, and listing every open item becomes a file pattern, with no tags to maintain.

```
README.md               root router: shared notes, lists the areas
glossary.md             shared terms a new assistant would need explained
rules/                  organization rules, empty for one person
skills/                 skills for everyone, one folder per skill, reviewed before release
projects/<slug>/        overview.md, decisions.md, open-threads.md
    log/YYYY-MM.md      the history of the project, one file for each month
users/<login>/          one folder per person, even when there is only one
    README.md           the person's router
    profile.md          name, role, team: readable by everyone in the base
    preferences.md      the person's own rules: writing style, language, answer shape
    about-me.md         who the person is, beyond the profile
    stack.md            the person's tools, machines, versions
    personal/           private notes
    proposals/YYYY-MM.md  facts the assistant proposed, waiting for the owner (not notes)
people/<slug>.md        one person outside the base: Now, aliases, where they appear (optional)
orgs/<slug>.md          one organisation, the same shape (optional)
logs/<name>/YYYY-MM.md  run logs of agents and the like, one file for each month
archive/                raw source documents, opened only when named
docs/                   how the system itself works
.kb/                    identities.toml, schema.toml, limits.toml (settings, not notes)
```

Conventions:

- **Two frontmatter fields only:** title and updated. Every extra field is one more thing to keep true by hand, and it decays into false data.
- **Three files per project:** overview.md, decisions.md and open-threads.md, and a log/ folder once there is history. Extra files such as architecture.md are optional.
- **Now, then history.** Every note starts with a section `## Now`: a few lines on what is true today. It is replaced as a whole with kb_replace_section and never appended to; kb_append refuses it, in any letter case, and points to kb_replace_section. History does not wait under it. It goes to the month log of the project, `projects/<slug>/log/YYYY-MM.md`, added to with kb_append. A correction replaces the false text. Git keeps the old text.
- **One entry for each decision.** In decisions.md, one heading that names the topic, then the date, the decision, the reason and the source, in about fifteen lines. Check 9 warns on an entry with more than 15 lines under its heading. Closed threads stay in open-threads.md, marked closed, so a question answered is not asked again.
- **Headings name topics.** A heading that names a session or a date ("Session of 3 December") is a warning of check 9. A log is ordered by date on purpose, so logs, archive/, skills/ and a project's log/ folder are not checked for this.
- **Run logs apart from notes.** `logs/<name>/YYYY-MM.md` (name: lowercase letters, month 01 to 12) holds the output of agents and similar writers. It is in no router and kb_router never reads it. kb_read opens it. Only kb_append changes it: it adds under the heading `## Entries`, and creates a missing month file with the title `# <name> log` and that heading. kb_edit, kb_replace_section, kb_write and kb_move refuse every path under logs/, as source and as destination. Logs have their own limits (see Size limits): check 9 warns above `log_warn_bytes` (64 KiB by default) and kb_append refuses a result above `log_max_bytes` (128 KiB by default). kb_find skips logs/ unless the area is logs/ or a folder inside it.
- **People and organisations.** One file for each person or organisation the notes mention, `people/<slug>.md` or `orgs/<slug>.md`. It holds a `## Now` section, one line `Aliases: a, b, c` with the other spellings in Arabic and English, and links to the notes where the entity appears. The folders are optional and need no migration. Check 11 warns when two entity files share an alias, compared without case, and when a router names an entity that has no file. A person who signs in keeps their own folder under users/; a people/ file is about someone, not for them.
- **Proposals, not notes.** An assistant that hears something worth keeping, which the owner did not ask to record, calls kb_propose instead of writing a note. The fact goes into `users/<login>/proposals/YYYY-MM.md` of the caller, with a status. See Proposals below.
- **Closing a piece of work.** The skill teaches a last step before an assistant says that work is done: record what was decided and done in the file each belongs to, with the reason and the date the person said it, update `open-threads.md` of every project it touched, and write these now through the write tools (with a read grant only, list them for the person). The server does not enforce it, because it cannot see when a chat ends. The rule is in the skill and in the example preferences.md, not in the text the server adds to answers, because that text is the owner's rules, not the template's.
- **Archive quarantine.** Raw documents go into archive/ and the router says never to open them unless the user names them. The write tools refuse archive/, except for renames.
- **Plain path names.** Lowercase ASCII with hyphens between words. Names in other scripts go inside notes, never in a path. Two file names keep their capitals: `README.md`, the router of an area, and `SKILL.md`, only as `skills/<name>/SKILL.md`, because a skill folder needs that name.
- **Two dates, kept apart.** A note records the date a fact was stated. It records the date it happened only if someone gave that date.

**Retiring a note.** A note that is no longer true is moved into archive/ and its router line is removed. Its history stays in git. The first check warns when a router line still points into archive/.

**One router per area.** Each area, such as projects/ and each person's folder under users/, keeps its own router file, README.md inside that folder. The root README.md covers the root notes and lists the areas. Without an argument kb_router assembles all of them into one response, as in version 0.1. With `area` (`root`, `projects`, or `users/` and the caller's own folder) it returns that one router, the rules and the list of areas. The skill tells the assistant to read the root, then the one area it needs. Another person's folder is never an area. Which of the two is the default is not decided: it waits for a measurement on a large base. When an area is moved to another knowledge base, its router goes with it and nothing has to be picked out line by line.

**A light router.** A router line holds trigger phrases and a path, nothing else. The story of a line, when and why it was added, belongs in its commit message. Check 2 warns on a router line with a date or longer than 300 characters, outside code fences and frontmatter.

**Two layers of rules.** users/<login>/preferences.md holds the person's own rules. In an organization a second file, rules/org.md, holds the organization's rules. kb_router returns both whole, and the other answers carry the absolute rules of both, the organization's first, and a personal rule never overrides an organization rule. Version 1 ships only the personal file, but the server already reads a list of rule files.

**A folder per person from the start.** Even with one owner, personal files live under users/<login>/ rather than at the root. A second person then means a second folder, not a migration of the first person's files.

## Retrieval

The assistant reads the router, matches what the user typed against its trigger phrases, and reads the file the matching line names, by path. The router path has no index, no ranking and no embedding model in the loop. Search by meaning (kb_search, below) is a separate tool that the assistant calls only when the router does not name a file.

Why no search index: on the reference build, the router found the right file in every measured run, six of six at 11 notes and twelve of twelve at 30 notes. The storage provider's code search returned nothing for the private repository throughout, and it never changed an answer. A search stack was planned, then cut, because nothing measured justified it. Version 0.3 adds one for bases that grew, as an extra tool over a derived index. The router stays the first step.

The matching happens in the model. The server only returns the router and the file; it has no matcher of its own.

Rules for writing a router that keeps working:

1. **One destination per phrase.** Overlapping rules are the most frequent defect: three collisions appeared in three days at 11 notes. When a phrase fits two files, split by what the question is about.
2. **Add a new term the day it appears.** A missing trigger makes every later lookup for that term worse.
3. **Name the default for an ambiguous word.** For example, a bare "the connector" goes to one named folder.
4. **Facts never go in the router.** It points; the notes hold.

Where this stops working: one author writes the router in their own words. Many authors break that. See Extending to organizations.

### Reading part of a file: kb_outline and the section of kb_read

A note that grows past a few kilobytes costs a whole read for one line. Version 0.2 adds two ways to read less. kb_outline(path, at) returns the headings of one file at one commit: for each section the heading line, its level, its size in bytes and its first and last line, with the file's blob sha, its size, and the rules. kb_read takes an optional `section`, a whole heading line as the outline lists it, and returns only that section (from its heading to the next heading of the same or a higher level), with the file's blob sha, the commit and the rules. A heading that is missing is refused with the list of headings, and so is one that appears twice. Both follow the read rule of kb_read: another person's personal folder answers as if the file were missing, and an encrypted file is outlined and cut from its plain text. A read grant has both. The usual order is the root router, one area router, kb_outline, then kb_read with a section.

### Search inside one area: kb_find

Version 0.2 adds one search tool for bases too large to read file by file. It is plain text search: the exact text, letter case included, inside one area (a folder) at one commit. No pattern language, no index, no embeddings. Each hit gives the path, the nearest heading above it, the line number and a short snippet, and the assistant then reads the file with kb_read. An answer holds at most 50 hits and 16 KiB of paths, headings and snippets. When it stops at one of those caps it says so: `complete` is false and `stopped` names the cap. It never presents a part as the whole.

What it never searches: another person's `users/<login>/personal/` (in any letter case; an area inside it is answered exactly like an area that does not exist), dot folders and dot files, `archive/` unless the area itself is in an archive folder, the top level `logs/` unless the area is `logs` or inside it (logs are noise for a question about notes), and any folder marked sensitive (it or a folder above it holds `.sensitive`). Notes in a sensitive folder, and notes that are still encrypted, are skipped and counted in `skipped_sensitive`; kb_read opens them one by one with its own rules.

How it reads the area depends on the Cloudflare plan, set with `KB_FIND_PLAN`:

| Plan | Setting | How kb_find reads | Limits | Above the limits |
| --- | --- | --- | --- | --- |
| Free (10 ms of CPU, 50 subrequests) | `free`, the default | Trees plus blobs: one listing per folder, one read per note. | At most 22 listings and reads together, so the whole call stays within the request budget of 33; at most 2 MiB of notes. | Refused before any note is read, with a message that points to the router, kb_outline and kb_read by section. |
| Paid (30 s of CPU by default) | `paid` | One archive of the commit: the tarball endpoint (2 subrequests: the redirect, then the download without the token), gzip (one member only, as GitHub sends it) and tar unpacked in the Worker in pure Rust. | 16 MiB packed (the download stops at the cap), 64 MiB unpacked, 8 MiB and 5,000 notes kept. | Refused whole. |

The budget guard counts bytes and requests, not time: on Workers the clock does not move while code runs. Each limit is checked before the work it bounds or while it runs, so the server refuses before the platform would end the request. The limits are invented and not yet measured on a deployed Worker.

### Search by meaning: kb_search

Version 0.3 adds a second search tool. kb_find matches exact words. kb_search matches meaning, so a question in Arabic finds an English note and the reverse. It is for a question that no router line covers and whose words the assistant cannot guess. The router stays the first step.

How it works:

- The unit is one section: a heading line down to the next heading of the same or a higher level, as kb_read cuts a section. Lines before the first heading are one more section. At most 8 KiB of a section are embedded.
- Workers AI makes the embedding with the model `@cf/baai/bge-m3` (1024 dimensions). A Vectorize index named `kb-search`, cosine, keeps the vectors. Both are bindings of the Worker, named `AI` and `VECTORIZE`.
- The index is derived data. Git stays the source of truth. Setting `KB_SEARCH_REBUILD` to `head` or to a full commit id makes the whole index again from git at that commit, on the next hourly run.
- Every write through the server re-embeds the sections it changed, after its commit lands. A failed re-embed never fails the write. An hourly trigger (minute 17, the same trigger as the login sweep) compares the indexed commit with the branch head and embeds what changed outside the server, a few notes at a time, so a large base takes several runs. The indexed commit moves only when a whole pass has finished, so after a write kb_search says `behind_head` until the next run, although the written sections are already new.
- The sync walks the tree one folder per request and reads one note per request, and it resumes. The index state, which the Worker already keeps in the Durable Object of the index, holds the cursor of the pass in progress: the commit the pass began at, the folders not listed yet, the notes found so far, the folders that hold a marker, and then the notes still to read. A run spends at most its budget of storage requests (30 on the free plan, 2,000 on the paid plan, set with `KB_FIND_PLAN`), saves the cursor and stops. The next hourly run goes on from it. The listing stops six requests short of the budget (one note read and the calls of one embed), so a run that lists always leaves room for the rest to move. Only when the budget is too small to list one folder does the run fail. The folders marked sensitive are cut from the found notes when the whole tree is listed, with the markers saved in the cursor, so a marker found in one run still covers the notes found in another.
- A pass reads at the commit it began at, which is fixed in the cursor. A head that moves meanwhile changes nothing for the pass: no file of that commit is missed, and no file read is newer than the pass, so the index at the end is exactly that commit. The indexed commit moves only then. The next run sees that the head differs, starts a new pass at the new head, skips the notes whose blob sha is unchanged, and at its end deletes the vectors of notes that are gone. A write through the server meanwhile removes its paths from the cursor and keeps them apart, so the pass never embeds them again with older text. The alternative, restarting from the new head whenever it moves, was refused: on a base that changes more often than a pass lasts, it would never finish.
- Per run, on the free plan: up to 23 folders listed, or about 22 notes read (each note of up to 32 sections). The numbers come from the request budget and are not measured on a deployed Worker. A base of 40 folders and 400 notes takes about 21 hourly runs. While a pass runs, a kb_search answer says `behind_head` and holds `sync`, counts only: `folders_listed`, or `files_done` and `files_total`. kb_status does not report it, because the status tool has no access to the index.

What an answer holds: up to 10 sections, nearest first, each with its path, heading, first and last line, score and a short snippet (200 bytes), read from git at the head; the short absolute rules; `indexed_commit`; `behind_head`; `complete`, and `stopped` when it is false. A query is one line of at most 500 bytes. One answer reads at most 30 folders and notes. The index returns 50 nearest vectors before the filters, so many hits in logs or in other people's folders can crowd out notes; `complete` says so.

What it never does:

- Embed anything under a folder marked sensitive (every encrypted folder is one) or a file that is still sealed. The scheduled sync reads through the plain store, never the encrypting one, and a folder marked after it was indexed loses its vectors at the next update.
- Put note text in vector metadata. The metadata is the path, the first and last line, the commit and the kind, and nothing else. The heading is note text, so it is not stored.
- Return another person's `users/<login>/personal/` or proposals, dot folders or `archive/`. Run logs and the caller's own proposals only when asked (`include_logs`, `include_proposals`).

The text of each section leaves the notes repository only to Workers AI, inside the owner's Cloudflare account.

Allowances, read on 14 December 2026 on Cloudflare's pages. Workers AI gives 10,000 Neurons a day on both plans, and `bge-m3` costs 1,075 Neurons per million input tokens; past the allowance the service fails with an error until 00:00 UTC. Vectorize on the free plan allows 30 million queried and 5 million stored dimensions a month, about 4,800 sections at 1024 dimensions; its page does not say what happens past that. Any error of the service that names a limit, a quota, an allowance or a rate limit counts as used up. Then kb_search refuses and points to kb_find and kb_outline, and kb_related falls back to words. Writes still land. Not configured, not built yet and used up are three different answers, and each says so.

Not measured: the calls to Workers AI and Vectorize have not run against the real services. The tests use a fake embedder that hashes words and an in memory index, so the ranking by meaning, and the quality of `bge-m3` on Arabic and English pairs, are not measured.

### Notes that may disagree: kb_related

The checks find broken structure. They cannot see two notes that say opposite things in different words. kb_related helps a reader look for them: given a note and one whole heading line, it returns up to 5 sections of other notes that are nearest to that section, each with its path, heading, line range, score, a short snippet and the commit. The server runs no language model and judges nothing. The answer says that these are candidates only, and the assistant reads both sections before it says that they disagree. The monthly tidy uses it (docs/TIDYING.md).

How it finds them, named in `method`:

- `meaning`: the section is embedded as it is at the head and the index of kb_search gives the nearest sections. The answer names `indexed_commit` and says `behind_head` when a recent change may be missing.
- `words`: when search by meaning is not configured, when the index was never fully built, or when a free allowance is used up or rate limited, the notes are read as kb_find reads them, on the plan's limits, and ranked by the words they share with the section. `fallback` says so and why. On the free plan at most 22 listings and reads and 256 KiB of notes are compared, less than kb_find reads, because cutting notes into words costs more CPU. A base past the limits is refused with both reasons, never answered from a part.

A service that fails for any other reason is a refusal.

What it holds:

- The note asked about. One the caller may not read is answered exactly like a missing file. One in a folder marked sensitive, one still encrypted, and one in archive/ are refused before any text leaves the server. Only the section asked for is sent to the embedding service, never the rest of the note.
- The candidates. Never another person's personal/ or proposals/, the caller's own proposals, `logs/`, `archive/`, dot folders, a folder marked sensitive or an encrypted file. No option includes them. The markers are read at the head, so a folder marked after it was indexed is dropped at once.
- The text. Headings and snippets are read at the head. A note that is gone, or a section that no longer starts on its line, is dropped until the next sync.
- The budget. By meaning, the folders and notes read for one answer are at most 22, the source's included. The note asked about may lie in at most 10 folders; a deeper one is refused before it is read. Measured on the simulated GitHub with the dearest bases the limits allow, the index calls and the login included: 34 requests by meaning, 32 by words, 46 when the words are refused.
- What may be missing. `complete` is false, and `stopped` says why, when the budget ended the answer early, when the 50 nearest sections of the index ran out before the answer was full, or when the section holds text that words cannot compare (only words under 3 characters, or a script written without spaces). `section_cut` is true when the section is longer than 8 KiB, so only its start was compared.
- Nothing is written: no vector, no metadata, no state.

### Who changed what: kb_history

kb_history lists the commits that touched a file or a folder since a date: the commit id, its date, and the reason and the client the commit message records. It never returns note text or a diff. The listing is read from the first parent chain of one commit, newest first, one request for each page of 100 commits and at most 2 pages. A range with 200 commits or more is refused, and a listing shows at most 50. A client that wants an older range narrows it with `since`, `until` or a deeper path. When GitHub sends a `Link` header, the adapter follows its `next` entry, so a short page that is not the last one does not end the listing. Without that header, a page shorter than the page size ends it.

What it leaves out: another person's `users/<login>/personal/` is answered like a path with no history, and a wide listing never lists a commit whose message says it touched that folder. Commits that touched `logs/` or a proposals folder are counted in `omitted` and listed only when the path is inside them. In a wide listing, a commit that was not made through this server cannot be checked, so it is counted in `omitted_unrecorded`. In a listing that is not wide, a commit that was made by hand shows its reason and client only when the path in its first line is the path asked for or is inside it.

What it accepts, as metadata only. A commit made by hand that touched another person's personal folder as well as the path asked for still shows its id and date in a listing that is not wide, because the server cannot see which files a commit touched without reading it. The refusal at 200 commits counts the commits that are hidden from the caller, so a wide query can show that another folder holds 200 commits or more in that range. Neither shows a note, a path or a reason. The first cause is that git lists a commit by any file it touched, and the second is that the count is made before the commits are filtered.

### Proposals: kb_propose

The memory is the record of what is true and accepted. An assistant that hears something worth keeping, which the owner did not ask to record, must not write it into a note. It calls kb_propose. The tool appends one entry to the caller's own file for the current month, `users/<login>/proposals/YYYY-MM.md`, and makes the file when it is missing. The caller never names the file: the folder comes from the login and the month from the server's clock. An entry is:

```
- id: p-0123456789ab
  status: proposed
  stated: 2026-12-13
  proposed: 2026-12-14
  target: projects/alpha/decisions.md
  client: <client>
  source: <one line>
  fact:
    <the fact, each line indented by four spaces>
```

`stated` is the day the person said it, not after today. `target` is the note the fact should go into; it may not exist yet, and it must be a note the caller may write, outside archive/, logs/ and proposals folders. `source` is one line of 1 to 300 bytes. The fact holds no heading line, no line that is only Now and no control character but a line feed.

Proposals are not notes. kb_router never routes them. kb_find skips them unless the area is a proposals folder, and kb_search unless `include_proposals` is set. Another person's proposals are as private as their personal folder: kb_read, kb_outline and kb_find answer as if the file did not exist, and kb_history as a path with no history. Check 2 does not ask a router to name them. They hold to the log size limits.

Only the owner accepts. The tidying procedure (docs/TIDYING.md) lists them. To accept one, the assistant writes the fact into the target note with the normal write tools, then marks the entry with kb_edit: `  status: proposed` becomes `  status: accepted <full commit id>`. To reject one, it becomes `  status: rejected`. kb_edit in a proposals file changes exactly that one line and nothing else, and only from proposed, so an entry is never deleted, reworded or taken back. kb_append, kb_replace_section, kb_write and kb_move refuse proposals files.

Known limit, kept for version 2: any write grant can mark an entry accepted, because kb_edit on the caller's own folder needs only a write grant. The owner's approval is a procedure in the skill, not a permission. Real approval by a person arrives with agent identities.

## Tools and write guards

Fourteen tools. Eight read (kb_status, kb_router, kb_read, kb_find, kb_search, kb_related, kb_outline, kb_history) and six write (kb_append, kb_edit, kb_replace_section, kb_write, kb_move, kb_propose). All six writes go through one commit function, so there is exactly one write path to test. A read grant is never shown the write tools.

| Tool | What it does | What it refuses |
| --- | --- | --- |
| kb_status | Diagnostics only: build marker, whether the repository credential is set and its length (never its value), head commit. | Returns no note content. |
| kb_router | Returns the standing rules and the routers, all read at one commit that it names. With `area`, only that router, the rules and the list of areas. | A name that is not root, projects or the caller's own users/ folder. Another person's folder is never an area. Everything in one answer comes from one version of the repository. |
| kb_read | Returns one file at a given commit, its blob sha, and the rules. With `section`, only that section. | A path outside the read rule. Another person's users/<login>/personal/ folder, answered as if the file were missing. A section heading that is missing (it lists them) or that appears twice. |
| kb_outline | Returns the headings of one file at one commit with level, bytes and line range, the blob sha, and the rules. | The same paths as kb_read. |
| kb_find | Searches one area for an exact text at one commit: path, heading, line and snippet per hit, capped, and says when it stopped at a cap. See Retrieval. | Another person's personal folder, answered like a missing area. Dot folders, archive/ unless named, folders marked sensitive. An area too large for the plan. |
| kb_search | Searches the base by meaning (version 0.3): up to 10 sections with path, heading, line range, score and snippet, the rules, the commit the index was built at and whether it is behind the head. Logs and proposals only when asked. The index is derived data, rebuilt from git at any commit; writes re-embed after their commit, an hourly sync catches the rest. One answer reads at most 30 folders and notes, dropped hits included; `complete` is false, and `stopped` says why, when that or the 50 nearest sections ran out first. | Embedding a folder marked sensitive or a sealed file. Note text in vector metadata. Another person's personal folder, archive/, dot folders. A used up or rate limited allowance: it refuses and names kb_find and kb_outline. |
| kb_related | Returns up to 5 sections of other notes nearest to one section, as candidates for a disagreement, by meaning or, without the index, by shared words, and says which. See Retrieval. | A note the caller may not read, answered like a missing file. A note in a folder marked sensitive, encrypted, in archive/ or in more than 10 folders. A heading that is missing (it lists them) or appears twice. A base too large to compare by words on the plan. |
| kb_history | Lists the commits that changed one file or folder from a date, newest first, at most 50: the commit id, its date, and the reason and the client of its message. `since` is required, `until` optional, each `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SSZ` in UTC. Answers "what changed in project X this week". See Who changed what. | Note text or a diff, never returned. Another person's personal folder, answered as a path with no history. A path outside the base, a date that is not a real day. A range with 200 commits or more. Commits to logs or proposals, unless the path is inside them. |
| kb_append | Adds text at the end of a named section. | A heading that does not exist (it lists the ones that do). A heading that appears twice. Only ATX headings are read. The section Now (it points to kb_replace_section). archive/. A proposals file. A result above the size limit, unless the file gets smaller. In logs/, a path outside logs/<name>/YYYY-MM.md, a text that holds a heading, and any heading but `## Entries`. |
| kb_edit | Replaces one exact passage. In a proposals file it only marks an entry. | A passage found zero times or more than once. In a proposals file, any change but one line `  status: proposed` to `  status: accepted <full commit id>` or `  status: rejected`. A stale expect_sha. A file with Windows line endings, rather than rewriting every line. A result above the size limit, unless the file gets smaller. archive/. Anything under logs/. |
| kb_replace_section | Replaces the body of one section by its heading and keeps the heading line. Made for Now. | A heading that is missing (it lists them) or appears twice. A stale expect_sha. Windows line endings. A proposals file. A text that holds a heading of the same or a higher level, or leaves a code fence open. A result under half the old length of the file, unless allow_shrink is set. A result above the size limit, unless the file gets smaller. archive/. Anything under logs/. |
| kb_write | Creates or replaces a whole file. | A proposals file. Replacing an existing file without its sha. A replacement under half the old length, unless allow_shrink is set. A result above the size limit, unless the file gets smaller. archive/. Anything under logs/. |
| kb_move | Renames a file in one commit. | A destination that exists. A source that reads back empty. A router destination above its router limit. Anything under logs/ or a proposals folder, as source or destination. |
| kb_propose | Appends one proposed fact to the caller's own file `users/<login>/proposals/YYYY-MM.md` with an id and the status proposed, and returns the id. See Proposals. | A fact with a heading line, a line that is only Now, a control character other than a line feed, or Windows line endings. A source that is empty, over 300 bytes or on several lines. A target the caller may not write, or in archive/, logs/ or a proposals folder. A stated day after today or not a real day. A result above the log size limit. |

Every write commits with a check that the branch has not moved, so a change made elsewhere at the same moment makes the write fail rather than overwrite it. The write tools also refuse rules/ and every folder under users/ except the caller's own, so a planted note can never change the organization rules. Rules are edited in git. When rules/org.md exists but cannot be read, every write is refused.

Every commit message records which client wrote it, in which session, and why. Git history becomes the record of who changed what, without adding a frontmatter field.

The whole standing rules come only from kb_router. Every other response, success or error, sends only the short absolute rules: the Absolute rules section of each rule file, in the owner's order, organization first. kb_status is the one exception: it returns no note content at all, so neither its result nor its errors carry rules. On the reference build, a long rules block attached to an error was once refused by the model as untrusted text, and a long English block on every answer pulled the replies to an Arabic speaker into English. The block keeps the owner's order, so the rule broken most often belongs on the last line of the section. A rule file with text but no such section fails closed: its first section of level 2 stands in, or its body after the title. A section that is there but empty sends nothing from that file.

Each rule file has its own cap, so one file never pushes out the rules of another: 1000 bytes for an Absolute rules section, 300 bytes for text that stands in. Whole lines are kept from the top; a first line longer than the cap is cut between characters. `left_out_lines` counts the lines left out or cut. Above 0, the assistant calls kb_router for the whole rules.

## Security model

The server is closed by default. Identity comes from the storage provider's login, and the server's own credential can reach the notes repository and nothing else.

**Two separate login relationships.** To the assistant, the server is an OAuth server, and the assistant identifies itself with a Client ID Metadata Document, which the MCP specification of 28 July 2026 prefers. Dynamic client registration stays only as a fallback, because that revision deprecates it. To GitHub, the server is an OAuth client, registered by hand. The callback reads the GitHub account and compares its permanent numeric id, never the login name, against an allowed list. Only a match gets a grant, and only if the identity map names a folder for that id. A consent page, shown before the GitHub sign in, names the app and asks for read or write.

What the template enforces:

- **No mode without login.** The server refuses to start without its login settings. A test server with no login must never point at real notes.
- **Read or write, per grant.** Each grant carries one scope. A grant with read scope is never shown the write tools at all.
- **A narrow repository credential.** A fine grained token scoped to the notes repository alone, with an expiry date. The server cannot edit its own code.
- **Secrets declared as required.** A deploy fails when a required secret is missing, instead of deploying a server that fails at run time.
- **S256 only for PKCE.** The plain method is not advertised.
- **Unknown paths return 404.** Never a catch all success page.
- **A revoke command.** The allowed list is checked when a grant is issued, not on every request, so removing a name does not cut a token already issued. Revoking means deleting the grant, and the template ships a command for it.

What the owner must do, and the setup guide checks:

- Turn on two factor authentication for the storage account, with a security key or an authenticator app rather than SMS. Whoever holds that account can sign in to the server and read every note.
- Accept that the notes pass through three providers: the storage provider, the hosting platform and the assistant's provider.

What version 1 does not do: apart from another person's personal/ folder and the write limits above, a rule such as "keep personal notes out of work answers" is a request to the model, not a permission. Real permissions per folder arrive with organizations. The at argument of kb_read accepts any commit GitHub serves, so a note that was outside personal/ in an older commit stays readable there. Keep private notes in personal/ from the first commit.

## Optional encryption

Off by default, chosen per folder. A folder is encrypted when it, or a folder above it, is listed in the platform setting KB_ENCRYPTED_FOLDERS, kept as a secret, never in the repository, so nothing committed to the notes can turn encryption on or off. Each listed folder holds an empty marker file, .sensitive, committed in git. The server decrypts at read time and encrypts every write into a listed folder before it reaches the one commit function. Each file is sealed with AES-256-GCM under a data key for its folder, and the associated data binds the file to its path. The server's first encrypted write into a folder makes its data key and writes it, wrapped by the master key, into the marker. The master key (KB_MASTER_KEY) is a platform secret, needed only when a folder is listed. Every encrypted write is refused until the owner has confirmed a backup of the master key, by setting KB_MASTER_KEY_BACKUP_SHA256 to the SHA-256 of the backed up copy. Reads and plain writes are not affected.

What the server refuses in an encrypted folder: a write into a listed folder whose marker is missing; a write into a folder whose marker holds a key but which is not listed; a marker it cannot read, or one the master key does not open; a change to a marker through the server; a move out of an encrypted folder into a plain one; content that is already an encrypted file; and a first key for a listed folder whose marker is empty while encrypted files already sit below it. Before that first key the server looks below the folder at most 12 times and refuses beyond that, so the first encrypted write should come while the folder holds few files. A plain note already in a listed folder is encrypted at its next write. The reason a client gives is withheld from the commit message of any commit that touches an encrypted folder; the paths, the client and the session stay.

| Threat | Protected? | Why |
| --- | --- | --- |
| The repository leaks from the storage provider | Yes | The files hold ciphertext only. |
| A local clone is copied from a lost or shared laptop | Yes | Same reason. |
| The owner's storage login is taken | No | The thief signs in to the server, and the server decrypts for them. |
| The hosting platform account is taken | No | The key lives there. |
| Someone reads file names, note lengths or the time of each change | No | Only file content is encrypted. |
| Someone who can write to the repository deletes or empties a marker file | Yes, for a listed folder | Writes into a listed folder without its marker are refused, and an emptied marker over encrypted files is never given a new key. A folder that is not listed is plain. |
| An old master key leaks after a rotation | No | Rotation rewraps the data keys and does not re-encrypt files, and history keeps the old wrapped keys. |
| Text written before a folder was listed | No | Older commits keep it in plain text. List a folder before private notes go into it. |

What it costs: encrypted files cannot be read by local editors, by a direct repository connector, or by the checks, and their history shows no readable changes.

Guidance in the template: encrypt little, and do not store what the assistant never needs, such as identity numbers or bank account numbers. The best protection for those is to leave them out.

The server uses the platform's Web Crypto and runs published test vectors through it before its first use; when one fails, the MCP endpoint answers 503. The key tool kb-keys runs on the owner's computer and uses a pure Rust implementation (the RustCrypto aes-gcm and sha2 crates). It makes a master key, computes the backup digest, and rotates: in a clean, up to date clone of the notes it rewraps every marker from the old master key to the new one in one commit, and the files are not re-encrypted. A lost master key loses the encrypted notes for good.

## Size limits

Every write that changes a file is held to a size limit, so a note cannot grow without end. The limits are read from `.kb/limits.toml` at the head of the branch. Sizes are bytes of plain text, before any encryption, and CRLF counts as LF.

| Key | Default | Meaning |
| --- | --- | --- |
| `version` | 1 | The format of the file. |
| `note_warn_bytes` | 16384 | Check 10 warns on a note above this. |
| `note_max_bytes` | 32768 | The write tools refuse a note above this. |
| `root_router_max_bytes` | 8192 | The root README.md. Check 10 fails the push above it, and the write tools refuse it. |
| `area_router_max_bytes` | 16384 | projects/README.md and users/<login>/README.md. Same as above. |
| `log_warn_bytes` | 65536 | Check 9 warns on a log (a file under logs/) above this. |
| `log_max_bytes` | 131072 | kb_append refuses a log above this. A log is held to this limit, not to the note limits. |

Rules:

- A write that would leave a file above its limit is refused, unless the new file is smaller than the old one. A file already above the limit can therefore still be cut down. The refusal says to split the note: put a section in a new note, shorten this one, route the new note.
- A router is held to its own limit by kb_append, kb_edit, kb_replace_section, kb_write and, for a router destination, kb_move. A write through the server never leaves a router that check 10 fails.
- The file is optional. When it is missing, the defaults hold. When it is present it is read strictly: comments and blank lines, then each of the five keys once, digits only (the two log keys may be left out and then take their defaults, so a file from before them still parses; given, they follow the same rules), each value from 1 byte to 16 MiB, `version = 1`, each warn limit not above its max (a missing log key counted at its default), no CR except CRLF on every line, no byte order mark or control character. A file that breaks any of these **fails closed**: every write that changes a size is refused with the kind of the problem, and check 10 fails. The server never falls back to the defaults on a broken file.
- The write tools never touch `.kb/`. The owner changes limits in git.
- Each size changing write costs one more storage read, for this file.

The defaults are chosen, not measured on a real base.

## Checks

Eleven mechanical checks run in CI on every push to the notes repository, and on demand. Each writes one line per finding into a report for that run. The table is in the order of the check numbers in the report, 1 to 11.

| Check | Fails the push? | Catches |
| --- | --- | --- |
| Every path named in a router exists, and none points into archive/ | Yes for a missing path, warns for archive/ | A broken route, or a route to a retired note |
| Every note under projects/ and users/ is named in a router, and no router line holds a date or runs over 300 characters | No, warns | A note nobody can find, a router that tells stories |
| The updated field is not older than the file's last commit | No, warns | A stale date |
| Frontmatter holds only title and updated | No, warns | Schema creep |
| No shared note links into a person's private notes under users/<login>/personal/ | No, warns | A shared note that would break, or leak private context, when the base is split or shared |
| No secrets in notes (tokens, keys, passwords) | Yes | A credential pasted into a note |
| No personal data in folders not marked sensitive (phone numbers, identity numbers, bank account numbers) | No, warns | Private data in the wrong place |
| No text aimed at instructing the assistant inside notes | No, warns | A prompt injection planted in a note |
| Names and logs: logs follow logs/<name>/YYYY-MM.md and stay under the log warn limit; decision entries stay within 15 lines; no heading names a session or a date; every project folder has overview.md, decisions.md and open-threads.md | No, warns | Notes named after a session, a stray log, a project missing a file |
| Sizes, with the limits of `.kb/limits.toml`: a note above the warn limit; the root router or an area router above its limit; a settings file the server would refuse | Yes for a router or the settings file, warns for a note | A note that grew too large, a router every question pays for |
| People and organisations: two files under people/ or orgs/ share an alias; a router names an entity that has no file | No, warns | One person filed twice under two spellings, a route to a person nobody wrote up |

The last three follow the first tier of NVIDIA SkillEvaluator, an open source framework whose static checks look for schema problems, secrets, personal data and prompt injection before any agent runs ([documentation](https://docs.nvidia.com/skills/skillevaluator/)). Every skill in skills/, and the skill that ships with the template, is run through SkillEvaluator in CI before it is released.

Not in version 1: the live comparison of the same questions answered with and without a change. That needs an agent that runs without a person, a definition of a pass when the right answer is a refusal, and a cost per run low enough to gate a one line edit. All three are unresolved.

## Adapters

The core holds routing, rules injection, the tools, the write guards and the login logic. It never imports a platform or provider library directly. Everything outside it goes through two small interfaces.

| Interface | What it must provide | Version 1 | Later |
| --- | --- | --- | --- |
| Storage | Resolve the head commit. Read a file at a commit with its blob sha. List a folder. Commit several file changes at once, refusing if the branch moved. Read the whole commit as one archive within set limits (optional; kb_find on the paid plan). | GitHub, through the Git Data API (the tarball endpoint for the archive) | GitLab, a self hosted git server, Cloudflare Artifacts |
| Platform | Receive HTTP requests. Read secrets. A store for login grants that applies each change once (a Durable Object on Cloudflare). A deploy step that fails when a required secret is missing. | Cloudflare Workers | Any serverless or container host |

On GitHub, one commit costs seven API requests however many files it carries: read the branch, read the parent commit, read the tree, create a tree, create the commit, read the branch again, move the branch with force off. That is what lets a rename be one commit.

A new adapter is accepted only when the same test suite that proves the guards on the first adapter passes on it unchanged.

Cloudflare Artifacts is git compatible storage that Cloudflare runs, with short lived read or write tokens per repository ([product page](https://www.cloudflare.com/product/artifacts/)). It is in closed beta ([documentation](https://developers.cloudflare.com/artifacts/index.md)), so it waits until it is generally available. It would let the whole template run on one platform.

## Extending to organizations

Designed now, built after version 1. Each item below has a place reserved in the interfaces so it can be added without rewriting the core.

The sign in path for organizations is now a standard. The MCP Enterprise-Managed Authorization extension, stable since June 2026, lets an organization's identity provider decide who may use an MCP server, with one sign in for every connected server ([MCP blog](https://blog.modelcontextprotocol.io/posts/enterprise-managed-auth/)). Anthropic made it generally available for Claude Team and Enterprise connectors on 24 August 2026 ([WorkOS](https://workos.com/blog/enterprise-managed-auth-ga-mcp-server-builders)). The template supports that extension rather than building its own single sign on.

Three layers, from widest to narrowest: what the whole organization shares (rules, policies, glossary, common projects), what one team shares, and what belongs to one person. On every call the server knows who signed in, and builds that person's view from the three. For example, the organization may require formal documents in English while a person asks to be answered in Arabic: the person is answered in Arabic, and the formal document is written in English.

**Rules and skills for everyone are different things.** A rule applies to every answer, such as formal documents being in English, so kb_router returns the organization's rules whole and every other answer but kb_status's carries its absolute rules. A skill is a procedure used only when the task calls for it, such as how to write a price quote for a client. For skills the template does not build its own delivery. Claude already lets Team and Enterprise owners provision skills for the whole organization, and Enterprise can limit a skill to a group ([Claude help](https://support.claude.com/en/articles/13119606)). A skill delivered that way is loaded as an instruction, while text returned by a server tool may be treated as content and set aside, which the reference build saw happen. So skills live in skills/ in the repository as the source of truth, every change goes through review, SkillEvaluator checks them in CI, and an owner publishes them through Claude's organization settings. Whether that publishing step can be automated was not checked.

**Agents are members of the base, not part of the template.** A department may run a whole team of agents, for example one for development and one for marketing. Those teams are built and released as separate projects, usually as a Claude plugin per department that bundles the agents and their skills. The template's part is the memory they share, and the rules for how they use it:

- Each agent team has its own identity, listed in the identity file like a person, with its own grant.
- It signs in through the same server and passes the same permissions. A development agent team reads and writes only the development team's folder, and never reaches anyone's folder under users/.
- Every write by an agent lands on a branch as a pull request, and a person on that team approves it before it reaches the main branch. A team that comes to trust one agent can let it write straight to named files.
- Every commit names the agent, the session and the reason, as for any writer.
- A team can revoke its agents' grant at any time without touching anyone else's access.

The approval step is there because an agent can be wrong, and because a planted instruction in a note can steer an agent into writing something false. Agents never get access to the template's code, only to the notes.

| Need | Version 1, one person | Organization |
| --- | --- | --- |
| Who may connect | One allowed login | Each person signs in through the organization's identity provider, using the MCP Enterprise-Managed Authorization extension |
| What a reader may see | Everything except another person's personal/ folder, which answers as missing. Writes refuse rules/ and other people's folders. The rest is a request to the model, not a permission. | A permissions file maps folders to groups, for reading and for writing. The server enforces it on every read and write. |
| The person's own layer | One folder under users/ | One folder per person. Its profile is readable by everyone. Its rules and private notes are readable only by that person. |
| The router a reader gets | The whole router | Only the lines that point at paths the reader may open, plus the reader's own folder |
| The rules a reader gets | The person's rules | The organization's rules first, then the reader's own. A personal rule never overrides an organization rule. |
| Skills for everyone | The person's own skills in skills/ | Kept in skills/, reviewed and checked, then published by an owner through Claude's organization settings, to everyone or to one group |
| How a change lands | Straight on the main branch | A write by anyone other than the folder's owner lands on a branch as a pull request and waits for approval |
| Who changed what | Git history, one author | Every commit carries the real person. A log records who read which file and when. |
| Keeping notes current | The owner | An owner per folder and a review date, flagged by the checks |
| Router quality | One vocabulary | A check that refuses two triggers pointing at different files |

What the reference build cannot answer, because it has one author:

- **Whether a router survives many authors.** One vocabulary and one memory of what exists made it work. Both go with the second author. The plan is to log what a server side matcher would have chosen, without acting on it, and add a matcher only if that log shows it would help.
- **Whether the archive rule holds at volume.** It works at about 200 KB of source documents. It is untested where most of the value sits inside the archive.
- **What owns freshness.** A stale note looks the same as a current one.

## Moving knowledge in and out

A knowledge base will not stay in one place for life. People arrive with notes kept elsewhere, and a person who changes jobs, or brings work notes into an organization, needs to move one part out while the rest stays.

| Case | Example | Version 1 | Version 2 |
| --- | --- | --- | --- |
| Moving in | Notes from Obsidian, or any folder of markdown files | Possible by hand, following the note conventions | A command that brings the folder in, proposes paths and router lines, and leaves the owner to approve them |
| Moving out | The work part of a personal base moves into an organization's base | The structure keeps it possible: one router per area, a folder per person, and a check against links from shared notes into private ones | A command that takes one area with its router and its full git history into a new repository |
| Joining | A person keeps a personal base and reads the organization's base too | Not covered | Planned with organizations: two bases behind one sign in, each with its own permissions |

The structural part costs little and is in version 1, because adding it after a base has grown means taking one router apart line by line. The commands are new tools and wait for version 2.

**Ownership comes before moving.** Notes about an employer's projects may belong to the employer. The setup guide tells the owner to settle what is theirs and what is the organization's before moving or publishing any of it. This is a question for the people involved, not something the template can decide.

## Running it over time

A base outlives the version of the template it started on, and in an organization it outlives the people who wrote it. These are the items that decide whether it can be kept running. The first six are cheap now and expensive later, so they are in version 1.

| Item | When | Why |
| --- | --- | --- |
| A stable identity: a file maps each account's permanent id to its folder under users/ | Version 1 | A changed username must not break the link between a person and their notes |
| A schema version file in every base, and migration scripts with each release | Version 1 | A later template can upgrade every base without anyone editing files by hand |
| A backup of the encryption key, required before the first encrypted write | Version 1 | A lost key loses the encrypted notes for good |
| Logs never hold note content, tokens or query strings | Version 1 | Logs are kept longer and read by more people than the notes |
| Numbered releases with a changelog, a security policy for reporting flaws, and contribution rules with a sign off on every commit | Version 1 | People who adopt the template need to know what changed and where to report a problem |
| Two writes at the same moment | Version 1, already covered | The branch check refuses a write when someone else committed first |
| A person leaving | Version 2 | A written rule decides whether their private folder is deleted, handed to them or archived, and their grants are revoked the same day |
| Real deletion | Version 2 | Git keeps history, so deleting a file does not erase it. Real deletion needs a history rewrite, or encrypting the file and destroying its key. |
| A GitHub App instead of one shared token | Version 2 | One token shared by everyone hits the request limit and hides who acted. An app gives its own limits and acts for each person. |
| The prompt injection check blocks the push in organizations | Version 2 | In a shared base, one person's note reaches everyone's assistant |
| Where the data is stored | Version 2 | Some organizations require their data to stay in their country, which decides the platform and the storage. Not checked against Saudi rules. |

## Evidence from the reference build

The template is drawn from a personal knowledge base built and measured between August and November 2026. Pass criteria for each test were written down before it ran.

| Date | Test | Result |
| --- | --- | --- |
| 30 Aug 2026 | A whole editing session through the tools alone | Passed. Nine commits across six files, no local editing. |
| 30 Aug 2026 | Six write failures forced on purpose | All six refused correctly, plus a seventh found along the way. |
| 27 Aug 2026 | Rules injected into every tool response | The formatting question that had failed three times passed all four criteria. One run, not a suite. |
| 27 Aug 2026 | Login, both branches | The allowed login got a grant. A different login was refused with no grant written. |
| 21 Aug 2026 | Six questions at 30 notes, with and without a skill carrying the rules | 4 of 6 in both arms. Retrieval correct in 12 of 12 runs. The skill made no difference. |
| 19 Aug 2026 | Six questions at 11 notes | 4 of 6. Retrieval correct in 6 of 6. Code search returned nothing and changed no answer. |

What the numbers say: finding the right file was never the problem. The failures came from a router rule that contradicted itself, a scoring criterion written too strictly, and formatting rules the model was shown and still broke.

## Related work

Git backed markdown served over MCP is a crowded idea in 2026. This template does not claim to be first. It differs in three ways: nothing to host, a router before any search, and measured evidence for that choice. Search by meaning exists since 0.3, as a second step over an index that git can always rebuild.

| Project | Storage | Runs where | Finding notes | Teams | Licence |
| --- | --- | --- | --- | --- | --- |
| [Basic Memory](https://github.com/basicmachines-co/basic-memory) | Markdown plus a local SQLite index | Local, or a paid hosted plan | Index and knowledge graph | Through the hosted plan | AGPL v3 |
| [Engram](https://mcpservers.org/servers/rwnalds/engram) | Markdown in git, no database | One container on a host with a disk | Full text index in memory | Read or write token per agent, git attribution | MIT |
| [Memex](https://glama.ai/mcp/servers/ronmasuary/Memex) | Markdown in git | Local only | Keyword index | Not yet | MIT |
| [Krimto](https://mcpservers.org/servers/krimto-labs/krimto) | Markdown in git, scoped by user, team and org | Node server or container | Keyword and vector | Scopes enforced by the server | Apache 2.0 |
| [AKB](https://github.com/dnotitia/akb/wiki) | PostgreSQL. Git is a legacy backend. | Docker Compose or Kubernetes | Keyword and vector | Grants per vault, audit log, single sign on | BSL 1.1, paid from 100 seats |
| [GBrain](https://github.com/garrytan/gbrain) | Markdown, moved to Postgres at scale | Own machine or host | Search and a knowledge graph | Scoped by login | Not checked |
| This template | Markdown in git | Serverless, nothing to host | A hand written router | Designed, built after version 1 | Apache 2.0 |

What this template takes from them:

- **Read or write scope per grant,** with write tools hidden from read grants. From Engram.
- **Retiring a note instead of leaving it to look current.** Engram withholds superseded notes from search. Here a retired note moves to archive/.
- **Who wrote it, from where, and why, on every write.** Memex records the agent, session, time and reason for each write. Here it goes in the commit message.
- **Approval before a team edit lands.** Krimto plans a pull request approval flow for version 0.3.

One standard to note for later: Claude's memory tool on the API is client side, so an application decides where memory lives, including encrypted files ([Claude docs](https://platform.claude.com/en/docs/agents-and-tools/tool-use/memory-tool)). The same notes repository could back it.

## Known limits

- **Answer shape cannot be enforced.** In a chat client nothing sits between the model and the screen, so the server never sees the final answer. Rules can be delivered and influence it; they cannot be guaranteed.
- **Limits are bytes, not meaning.** A size limit stops growth. It does not say what to cut. The monthly tidy (docs/TIDYING.md) is a person's decision, with the assistant's proposal.
- **A full log is split by hand.** kb_append refuses a log above the log hard limit (128 KiB by default). A month file that fills up needs the owner to split it by hand.
- **The router default is open.** kb_router without an area still returns every router. Whether the default becomes the root only waits for a measurement on a large base.
- **One call changes one file.** A change across several files is several commits, with inconsistent states in between. Renames are the exception.
- **The router does not scale on its own.** It is written by hand in one author's vocabulary.
- **The rules arrive twice.** Calling the router and then reading a file returns the rules both times. A server that keeps no state cannot know the first call happened.
- **Pinned reads go stale for writers.** Reads are pinned to one commit so an answer stays consistent. A session that intends to write must read at head first.
- **A local clone does not see server commits.** Pull before editing locally, or the local edit works against an old file.

**Git at volume.** GBrain's author moved off plain git after his notes reached about 7,500 markdown files and 2.3 GB, writing that git does not scale past about 5,000 files ([his notes](https://gist.github.com/garrytan/49c88e83cf8d7ae95e087426368809cb)). A personal knowledge base is far below that. An organization may not be.

## Roadmap

Four phases, each closed by a test that a broken result would fail. No dates are set.

1. **This document.** Done when every section is agreed.
2. **Version 1 of the template.** A new public repository built from nothing: the core, the seven tools, login that follows the MCP specification of 28 July 2026, read and write scopes, one router per area, two layers of rules, the GitHub and Cloudflare adapters, the eight checks, a skills/ folder checked by SkillEvaluator, optional encryption with a required key backup, stable identities, a schema version with migrations, logs that hold no note content, numbered releases with a changelog and a security policy, an example notes repository with invented content, and a setup guide in English with a short Arabic guide. Done when a stranger's account can go from clone to a working connector by following the guide alone.
3. **The reference build moves onto it.** The author's own knowledge base switches to the template. Done when every earlier measurement passes again and a scan of the public repository finds none of the author's data or settings.
4. **Version 2 and organizations.** The live comparison of answers with and without a change, run in CI. A tool that commits changes to several files at once. Commands to move an area out with its history and to bring notes in. A rule for a person leaving, real deletion, a GitHub App in place of one shared token, skills published to the organization from skills/, agent identities with grants limited to one team's folder and writes that wait for approval, the prompt injection check blocking the push, and a stated place where the data is stored. Sign in through the Enterprise-Managed Authorization extension, permissions per folder, approval before a team edit lands, the access log, and a personal base read alongside the organization's. More storage adapters, Cloudflare Artifacts first once it leaves beta.

Licence: Apache 2.0, chosen for its explicit patent grant.

## ملخص بالعربي

هذا القالب يعطي المساعد الذكي ذاكرة خاصة ودائمة لشخص أو فريق.

الملاحظات ملفات نصية في مستودع خاص، وكل تعديل محفوظ بتاريخه.

قدام المستودع خادم صغير يطلب تسجيل الدخول، ويدل المساعد على الملف المناسب، ويرفق قواعد صاحب القاعدة مع كل جواب، ويحفظ التعديلات.

الطريق الأساسي ملف فهرس يكتبه صاحب القاعدة بيده، وكل عبارة فيه تشير لملف واحد. وفي التجارب وصل المساعد للملف الصحيح في كل مرة.

وفي النسخة 0.3 أداة اختيارية للبحث بالمعنى، تجد الملاحظة الإنجليزية من سؤال بالعربية والعكس. فهرسها مشتق من المستودع، ويمكن بناؤه من جديد في أي وقت، ولا يحفظ نص الملاحظات.

وفيها أداة تقترح معلومة على صاحب القاعدة بدل أن تكتبها في ملاحظة، فلا تصير ملاحظة إلا إذا قبلها.

الأمان: الدخول إلزامي، ومفتاح الخادم يوصل لمستودع الملاحظات فقط، والتشفير خيار للمجلدات الحساسة.

النسخة الأولى لشخص واحد، والتصميم جاهز يتوسع للمنظمات: مستخدم لكل شخص، وصلاحيات لكل مجلد، وسجل لمن قرأ ومن عدّل.
