# kb-server

A template that gives an AI assistant a private and lasting memory. The
memory is plain markdown notes in a git repository. A small server with a
login sits in front of it, tells the assistant which file to read, attaches
the owner's rules to every answer, and writes changes back as commits.

Git is the source of truth. The hosting platform and the storage provider sit
behind adapters.

Status: version 0.1.0 is the first release. Version 0.2, for notes bases
that grow large, is in progress. See CHANGELOG.md.

## Layout

```
src/core/                       platform independent core (crate kb-core)
src/adapters/storage/github/    GitHub storage adapter (crate kb-storage-github)
src/adapters/platform/cloudflare/  Cloudflare Workers adapter (crate kb-platform-cloudflare)
checks/                         the ten checks for a notes repository
example-notes/                  invented notes that show the conventions
docs/                           architecture, setup guides and the tidying procedure
skill/kb-notes/                 the skill that teaches an assistant to use the tools
scripts/                        local checks and the guard removal harness
.github/workflows/              CI for this repository
```

The design is in docs/ARCHITECTURE.md.

## Set it up

Follow docs/SETUP.md, from clone to a working connector. A short Arabic
guide is in docs/SETUP.ar.md. To report a flaw, read SECURITY.md. To help,
read CONTRIBUTING.md.

## Run the checks

From the repository root, in PowerShell. The flag lets the script run for this one command when the machine blocks scripts:

```
powershell -ExecutionPolicy Bypass -File scripts/check.ps1
```

On Linux or macOS use `bash scripts/check.sh`. Both print one PASS or FAIL
line per step and write details to logs/check.log. The toolchain is pinned in
rust-toolchain.toml.

## Licence

Apache License 2.0. See LICENSE.
