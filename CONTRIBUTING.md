# Contributing

Thank you for helping. Read docs/ARCHITECTURE.md first. It says what the
template is for and what it leaves out.

## Sign off every commit

Every commit needs a Developer Certificate of Origin sign off. It says you
wrote the change, or have the right to submit it under the Apache License
2.0. Add it with:

```
git commit -s -m "Plain message"
```

That adds a line `Signed-off-by: Your Name <your-email>` using your git
settings. Use GitHub's private address if you do not want your own in the
history. A commit without it is not merged. To add it to the last commit, run
`git commit --amend -s --no-edit`.

## Run the checks before you send a change

From the root of the repository.

Windows PowerShell:

```
powershell -ExecutionPolicy Bypass -File scripts/check.ps1
```

Linux and macOS:

```
bash scripts/check.sh
```

Each prints one PASS or FAIL line per step and writes details to
`logs/check.log`. The steps are formatting, clippy, the tests, the wasm32
builds, the core dependency check, the guard removal, the docs style check
and the self test of the scripts. The Rust toolchain is pinned in
`rust-toolchain.toml`.

## Every guard has a test

A guard is a check or refusal that protects something: a write rule, a login
rule, a secret check. A guard is done only when its test passes, and fails
when the guard is removed. So a guard needs two things:

1. A test that passes with the guard in place.
2. A `break_` cargo feature in the crate that turns the guard off, and a
   line in `scripts/guards.txt` that names the crate and the feature. The
   guard removal script builds with that feature on and fails when no test
   notices.

The guard removal runs `cargo test` once per line, so it is slow. CI splits
it: the check job sets `KB_SKIP_GUARDS=1` (accepted only in CI) and six
guard jobs each run `scripts/remove-guards.sh` with `KB_GUARD_SHARD` (0 to 5)
and `KB_GUARD_SHARDS=6`. Line i of the guard list belongs to shard i mod 6,
so every line runs on every push. On your machine `check.sh` and `check.ps1`
run every guard. To run one shard yourself, set the two variables and run
`scripts/remove-guards.sh` or `scripts/remove-guards.ps1`.

Read the header of `scripts/guards.txt` for the line format. A pass criterion
that a broken system would also satisfy measures nothing.

## Build size

Every guard line builds its crate once more, so a full run writes many
gigabytes. The guard removal builds without incremental data in a folder of
its own, `guard-removal` inside the target folder, and removes it when it
ends. Set `KB_GUARD_TARGET_DIR` to use another folder. Set `CARGO_TARGET_DIR`
to build on another drive. The check scripts refuse to start with under 50 GB
free on that drive, or with a target folder over 20 GB. Change these limits
with `KB_DISK_MIN_FREE_GB` and `KB_TARGET_MAX_GB`. The dev and test profiles
keep line numbers only, so remove `debug` from `Cargo.toml` for a while if you
need a debugger. While you work on one crate, run its guards alone with
`bash scripts/remove-guards.sh --crate kb-core` or
`scripts/remove-guards.ps1 -Crate kb-core`. That is a partial run: run the
whole check before you send the change.

## Fixes start with failing tests

For a review finding or a bug, write the tests first. Run them and see them
fail. Commit them alone, with a message that says the tests fail. Then write
the fix and see them pass. Do not trust a report you did not rerun.

## Rules for the code

- The core never imports a platform or provider library. The core
  dependency check enforces it.
- No secrets, no real personal data and no real names or accounts in any
  committed file. Example notes are invented.
- Logs never carry note content, tokens or query strings.
- Test names are unique.

## Writing style for docs and comments

- Plain words and short sentences.
- No em dashes, no en dashes, no hyphens joining clauses and no emojis.
  `scripts/docs-style.ps1` and `scripts/docs-style.sh` fail on a dash or an
  emoji.
- English in the repository. The Arabic guide keeps Arabic and English on
  separate lines, with commands, file names and settings on their own line in
  English.
- Do not claim a thing works unless you ran it. Say what you did not check.

## Releases

A release is a version tag such as `v0.1.0`. The release workflow builds the
Worker, runs the checks and attaches the bundle and its checksum. Add the
entry to CHANGELOG.md first. A change to the structure of a notes repository
needs a migration and a schema version bump.
