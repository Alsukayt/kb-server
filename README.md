# kb-server

A template that gives an AI assistant a private and lasting memory. The
memory is a curated record of what is true and accepted, kept as plain
markdown notes in a git repository that you own. It is not an automatic log
of everything said. A small server with a login sits in front of the notes.
It tells the assistant which file to read, gives it your rules, and writes
changes back as commits.

## What it does

- Login before any access: an allowed list of accounts, and a read or write
  grant for each sign in. A read grant never sees the write tools.
- One memory for any MCP client.
- Your rules travel with the answers: whole from the router, and as a short
  block of absolute rules with every other answer. Only kb_status, the
  diagnostic tool, carries none.
- Routing from short router files, an outline of a file, reading one
  section, and exact keyword search inside one area.
- Search by meaning, in Arabic and English: `kb_search` finds the sections
  nearest to a question, and `kb_related` finds sections of other notes
  nearest to one section, to look for notes that disagree. The index is
  derived data that the server rebuilds from git.
- Proposals: `kb_propose` saves a fact that the owner did not ask to record
  in a separate file. It becomes a note only when the owner accepts it.
- History: `kb_history` lists the commits that changed a file or a folder
  since a date, with the reason and the client of each.
- Pages for people and organisations (`people/`, `orgs/`), and a check that
  warns when two of them share an alias.
- Every write is a git commit that records the reason and the client, so
  nothing is lost and any change can be rolled back.
- Write guards and size limits refuse a blind overwrite, a stale edit and a
  note that has grown too large.
- Optional encryption per folder.
- Fourteen tools: eight read and six write. A read grant sees only the read
  tools.
- Runs on the Cloudflare free plan. There, keyword search reads a small area
  note by note and refuses an area that needs more than 22 reads
  (KB_FIND_PLAN in docs/SETUP.md).
- Search by meaning needs Workers AI and a Vectorize index in the same
  Cloudflare account (docs/SETUP.md, step 8). Without them the server
  works, and `kb_search` says that search is not configured. When a free
  allowance is used up it refuses and points to `kb_find` and `kb_outline`.

## Tested with

ChatGPT (the Codex desktop app): a full walk from setup to a write that
landed as a commit.

It should work with any client that supports remote MCP connectors. Other
clients have not been walked through.

Version 0.3 was tested with a simulated GitHub, a fake embedder and index,
and a local Worker without the search bindings. Search by meaning has not
yet run against real Workers AI and Vectorize.

## What you need

- A GitHub account.
- A Cloudflare account. The free plan works.
- Node.js and Git. Rust only for the checks by hand, encryption and
  migrations.
- Time: the build of the Worker takes 3 to 10 minutes on Windows. The rest
  is account steps.

Follow docs/SETUP.md, from clone to a working connector. A short Arabic
guide is in docs/SETUP.ar.md.

## Status

Version 0.2.0 is released. This repository also holds version 0.3, which is
not released yet. It adds search by meaning, proposals, history, pages for
people and organisations, a search for notes that disagree, a short block of
rules on every answer but the router, and a closing step in the skill. See
CHANGELOG.md, section Unreleased. Updating from 0.2 needs a step by hand:
docs/SETUP.md, step 17.

## Layout

```
src/core/                       core, no platform code
src/adapters/                   GitHub storage and Cloudflare Workers
checks/                         the eleven checks for a notes repository
example-notes/                  invented notes that show the conventions
docs/                           architecture, setup guides, tidying
skill/kb-notes/                 skill that teaches an assistant the tools
scripts/                        local checks and the guard removal harness
```

The design is in docs/ARCHITECTURE.md. To report a flaw, read SECURITY.md.
To help, read CONTRIBUTING.md.

## Run the checks

In PowerShell from the repository root:

```
powershell -ExecutionPolicy Bypass -File scripts/check.ps1
```

On Linux or macOS use `bash scripts/check.sh`. Details go to logs/check.log.

## Licence

Apache License 2.0. See LICENSE.
