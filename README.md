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
- Every write is a git commit that records the reason and the client, so
  nothing is lost and any change can be rolled back.
- Write guards and size limits refuse a blind overwrite, a stale edit and a
  note that has grown too large.
- Optional encryption per folder.
- Runs on the Cloudflare free plan. There, keyword search reads a small area
  note by note and refuses an area that needs more than 22 reads
  (KB_FIND_PLAN in docs/SETUP.md).

## Tested with

ChatGPT (the Codex desktop app): a full walk from setup to a write that
landed as a commit.

It should work with any client that supports remote MCP connectors. Other
clients have not been walked through.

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

Version 0.2.0 is released. See CHANGELOG.md.

Planned for 0.3. None of this is built yet:

- search by meaning, in Arabic and English
- proposals that the owner accepts before they become notes
- history of changes by date
- pages for people and organisations

## Layout

```
src/core/                       core, no platform code
src/adapters/                   GitHub storage and Cloudflare Workers
checks/                         the ten checks for a notes repository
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
