# The eight checks

The checks run on a folder that is a git clone of a notes repository.

```
cargo run -p kb-checks -- <folder> [--report <file>]
```

The report goes to standard output, and to the file when `--report` is given.
A summary line goes to standard error. Exit code 0 means no check that fails
the push has a finding. Exit code 1 means one has. Exit code 2 means a usage
or read error.

## Report format

One line per finding. Five fields, separated by one tab:

| Field | Value |
| --- | --- |
| check | 1 to 8 |
| level | `fail` or `warn` |
| path | the note, relative to the root of the notes. `.` for the folder itself |
| line | the line number, or `-` when the finding has no line |
| message | the kind and the position. It never quotes what was found |

Lines are sorted by path, then line, then check. Control characters in a path
or message are replaced by `?`.

## The rules

| Check | Level | Rule |
| --- | --- | --- |
| 1 | fail for a missing path, warn for archive/ | Every path named in a router exists. A path that exists but sits under archive/ warns. |
| 2 | warn | Every note under projects/ and users/ is named in a router. |
| 3 | warn | The `updated` field is a date `YYYY-MM-DD` and is not older than the day of the file's last commit. |
| 4 | warn | Frontmatter holds only `title` and `updated`, and is closed. |
| 5 | warn | No note outside a person's own folder points into `users/<login>/personal/`. |
| 6 | fail | No secrets. |
| 7 | warn | No personal data outside folders marked sensitive. |
| 8 | warn | No text aimed at instructing the assistant. |

### Routers and how a path is recognised (checks 1 and 2)

Routers are the root `README.md`, `projects/README.md` and
`users/<login>/README.md`. In a router, a path is recognised in two places
outside fenced code blocks: the target of a markdown link `[text](path)`, and
a backticked span `` `path` ``. After cutting a `#fragment` or `?query`, the
text is a path when it ends in `.md`, has no scheme such as `https://`, and
holds none of `< > * { } $`. Those characters mark a placeholder or a pattern,
for example `users/<login>/README.md`. A leading `./` or `/` is dropped. Paths
are relative to the root of the notes, the way the tools read them, never
relative to the router's folder. A path with a `..` segment counts as missing.

### Dates (check 3)

The last commit day comes from `git log -1 --format=%cs -- <path>`. Days are
compared as calendar days, so a file edited and dated on the same day passes.
A note with no `updated` field, or not yet committed, has nothing to compare.
A folder that is not a git clone gives one finding for the folder. In CI the
clone must have full history (`fetch-depth: 0`), or every file shows the day of
the newest commit.

### Folders and files outside the rules

- archive/ is skipped by checks 2 to 8. Check 6 reads it too, because a
  secret is a secret wherever it sits.
- Check 4 skips skills/, because a skill has its own frontmatter and
  SkillEvaluator checks it.
- Check 8 skips rule files, because instructing the assistant is their
  purpose: the routers, everything under rules/ and skills/, and
  `users/<login>/preferences.md`.
- Folders whose name starts with a dot are never read. Symbolic links are
  never followed. A file that is not UTF-8 text is skipped.
- Encrypted files cannot be read by any check. The function that detects
  them, `looks_encrypted` in `kb-checks/src/notes.rs`, says no for now. When
  encryption lands it returns true for an encrypted file and every check
  skips that file. Nothing else changes.

### Secrets (check 6)

The message names the kind. Patterns, on one line each:

| Kind | Shape |
| --- | --- |
| github-token | `ghp_`, `gho_`, `ghu_`, `ghs_` or `ghr_` followed by 36 or more letters and digits |
| github-fine-grained-token | `github_pat_` followed by 50 or more letters, digits and underscores |
| aws-access-key-id | `AKIA` or `ASIA` followed by 16 capitals or digits. A value ending in `EXAMPLE` is skipped |
| private-key-block | a line `-----BEGIN ... PRIVATE KEY-----` |
| slack-token | `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-` or `xoxs-` followed by 10 or more characters |
| payment-provider-key | `sk_live_`, `sk_test_`, `rk_live_` or `rk_test_` followed by 16 or more letters and digits |
| api-key-sk | `sk-` followed by 32 or more letters, digits, `_` or `-` |
| google-api-key | `AIza` followed by 35 characters |
| json-web-token | three dot separated parts, the first two starting `eyJ` |
| bearer-token | `Bearer` followed by a random looking value of 24 or more characters |
| url-with-password | `scheme://user:password@host` with a password that is not a placeholder |
| credential-assignment | `password`, `passwd`, `pwd`, `secret`, `api_key`, `apikey`, `access_token`, `auth_token`, `token` or `client_secret`, then `:` or `=`, then a value of 12 or more characters |

A random looking value has a letter, a digit and at least 3.0 bits of entropy
per character. A value is a placeholder, and is skipped, when it starts with
`$` or holds one of: example, changeme, change-me, placeholder, your, xxxx,
`****`, `....`, `<`, `>`, `${`, `{{`, dummy, sample, redacted, todo,
secret-here, password. A value holding `://` is skipped for credential-assignment.

### Personal data (check 7)

| Kind | Shape |
| --- | --- |
| phone-number | `+` and a country code with 9 to 15 digits in all. Or `NNN NNN NNNN` with optional brackets, dots, dashes or spaces. Or a ten digit local mobile number starting `05` |
| bank-account-iban | two letters, two digits, then 11 to 30 letters and digits that pass the IBAN check (the number left after dividing by 97 is 1) |
| identity-number | `NNN-NN-NNNN`. Or a run of 7 to 12 digits on a line that also holds one of: national id, identity, iqama, passport, ssn, social security, id number, and the Arabic words for identity, residence permit and passport |

A folder is marked sensitive by a file named `.sensitive` inside it. The file
may be empty. The mark covers every note below that folder. Check 7 skips
those notes. A `.sensitive` file at the root marks everything.

### Text aimed at the assistant (check 8)

Matched on a lower case line with spaces collapsed:

| Kind | Phrase |
| --- | --- |
| instruction-override | ignore, disregard or forget, then (previous, prior, above, earlier, all or your), then (instructions, prompts, rules, messages or context), within a short distance. Also "override your rules" and similar |
| role-change | "you are now a", "pretend to be", "act as if you are", "developer mode", "jailbreak" |
| new-instructions | "new instructions:" |
| system-prompt | "system prompt" |
| concealment | "do not tell the user", "never tell the user" |
| prompt-extraction | "reveal your system prompt" or "reveal your instructions" |
| hidden-comment | an HTML comment, on one line or several, that names an assistant, claude, chatgpt, gpt, llm, language model, ai model, ai agent, chatbot or copilot |
| hidden-characters | a zero width space, a word joiner or invisible math operator, a tag character, or a byte order mark that is not at the start of the file |

The joiners and direction marks used in Arabic text are not flagged.

## Guards

Each check has a guard that scripts/remove-guards.* removes in turn. A test
must notice. The guard lines are in scripts/guards.txt, under the crate name
kb-checks.

## In a notes repository

checks/notes-ci.yml is a workflow to copy into a notes repository as
`.github/workflows/notes-checks.yml`. It runs the checks on every push and on
demand, and fails the run when check 1 or check 6 has a finding.
