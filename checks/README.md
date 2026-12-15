# The eleven checks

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
| check | 1 to 11 |
| level | `fail` or `warn` |
| path | the note, relative to the root of the notes. `.` for the folder itself |
| line | the line number, or `-` when the finding has no line |
| message | the kind and the position. It never quotes what was found |

Lines are sorted by path, then line, then check. Control characters in a path
or message are replaced by `?`.

## The rules

| Check | Level | Rule |
| --- | --- | --- |
| 1 | fail for a missing path, warn for archive/ and plain text | Every path named in a router exists. A path that exists but sits under archive/ warns. A missing path in plain text warns. |
| 2 | warn | Every note under projects/ and users/ is named in a router. A proposals file (`users/<login>/proposals/`) is not a note and is not asked for. A router line that holds a date or is longer than 300 characters warns. Code fences and frontmatter are skipped. |
| 3 | warn | The `updated` field is a date `YYYY-MM-DD` and is not older than the day of the file's last commit. |
| 4 | warn | Frontmatter holds only `title` and `updated`, and is closed. |
| 5 | warn | No note outside a person's own folder points into `users/<login>/personal/`. |
| 6 | fail | No secrets. |
| 7 | warn | No personal data outside folders marked sensitive. Markers and encrypted files agree. |
| 8 | warn | No text aimed at instructing the assistant. |
| 9 | warn | Names and logs, see below. |
| 11 | warn | People and organisations, see below. |
| 10 | fail for a router or the settings file, warn for a note | Sizes, with the limits in `.kb/limits.toml` (defaults when it is missing). A note above the warn limit warns. Logs are measured by check 9. The root router above its limit, or an area router (`projects/README.md`, `users/<login>/README.md`) above its limit, fails. A settings file the server would refuse fails: malformed, not UTF-8, mixed line endings, a folder, a link, or a file that cannot be read. CRLF on every line is read as LF. Sizes count CRLF as LF. archive/ and encrypted files are skipped. |

### Routers and how a path is recognised (checks 1 and 2)

Routers are the root `README.md`, `projects/README.md` and
`users/<login>/README.md`. In a router, a path is recognised in four places
outside fenced code blocks: the target of a markdown link `[text](path)`, a
reference definition `[label]: path`, an Obsidian wikilink `[[path]]` (also
`[[path|alias]]`, `[[path#heading]]` and `![[path]]`), and a backticked span
`` `path` ``. After cutting a `#fragment` or `?query`, the
text is a path when it ends in `.md`, has no scheme such as `https://`, and
holds none of `< > * { } $`. Those characters mark a placeholder or a pattern,
for example `users/<login>/README.md`. A leading `./` or `/` is dropped. Paths
are relative to the root of the notes, the way the tools read them, never
relative to the router's folder. A path with a `..` segment counts as missing.

A wikilink is read the same way, root relative. Obsidian leaves out `.md`, so
`[[projects/a/overview]]` names `projects/a/overview.md`. A wikilink to a file
with another extension, such as `![[diagram.png]]`, names no note.

A missing path fails when it holds a `/` or was written as a markdown link. A
bare name with no `/` in backticks or a wikilink, for example "each project
holds `overview.md`", only warns when there is no such file at the root,
because prose often names a file without its folder.

Check 1 also reads the plain text of a router, and there a missing path only
warns. A word counts as a path when it ends in `.md`, or when it has a `/` and
starts with a top folder that holds notes or is one of archive, logs, orgs,
people, projects, rules, skills and users. So `projects/garden` is a path and
`and/or` is not. Not read: web addresses, paths on a drive, words that hold a
placeholder (`<login>`, `*`, `{name}`, `$NAME`, `[slug]`, `YYYY`, `...`), code
blocks, frontmatter, a folder written with its last `/`, and files of another
kind. Plain text does not route a note: check 2 still asks for a link or
backticks.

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
- Checks 1 to 5, 7 and 8 read the `.md` files only. They never read folders
  whose name starts with a dot, never follow symbolic links, and stop 64
  folders deep.
- Check 6 has its own walk, see below.
- Text is decoded the same way for every check. A UTF-8 byte order mark is
  removed. A file that starts with a UTF-16 byte order mark is decoded as
  UTF-16. Other bytes that are not valid UTF-8 are replaced, and the rest of
  the text is still read.
- Encrypted files cannot be read by any check. `looks_encrypted` in
  `kb-checks/src/notes.rs` recognises exactly the server's format (see
  `src/core/src/seal.rs`): a first line `kb-sealed 1 <32 lowercase hex>`,
  then standard base64 in lines of 76 characters, the last one 1 to 76,
  decoding to at least 28 bytes, and a final line break. The same file with
  every line ending in CRLF, as a clone on Windows may hold it, counts too;
  mixed line endings do not. Every check skips
  such a file and check 6 warns that it was not scanned. A note that only
  starts with the same words is read as text.
- Check 10 skips encrypted files, so it cannot see the size of an encrypted
  note. This is a known limit. The server still holds every write to the
  limit, measured on the plaintext before encryption.

### People and organisations (check 11)

Version 0.3 adds check 11. Every finding warns. The folders are optional.

- An entity file is `people/<slug>.md` or `orgs/<slug>.md`, directly in
  the folder and not `README.md`. It holds a `## Now` section, one line
  `Aliases: a, b, c` with the other spellings in Arabic and English, and
  links to where the entity appears.
- Two entity files that share an alias warn, once on each file, at the
  aliases line, and name the other file. Aliases are compared without case,
  with runs of spaces made one space. An Arabic comma also separates.
  Arabic diacritics, tatweel, alef variants and Unicode composition are not
  folded, so two spellings that differ only in those count as different.
- The aliases line may start with list, quote or emphasis marks, such as
  `- Aliases: a`, `> Aliases: a` or `**Aliases:** a, b`. The key is read
  without case. Every aliases line in the file counts, and a finding sits on
  the first one. Frontmatter is not read for aliases.
- A path under `people/` or `orgs/` named in a router that has no file
  warns. Check 1 judges the same path as a route.
- archive/ is skipped.

### Names and logs (check 9)

Version 0.2 adds check 9. Every finding warns.

- A file in the top level `logs/` folder is `logs/<name>/YYYY-MM.md`, with
  `<name>` one word of lowercase letters and a month from 01 to 12. This is
  the rule the server applies: only `kb_append` changes a log, and it creates
  a missing month file with the title `# <name> log` and the heading
  `## Entries`.
- A log file is at most `log_warn_bytes` from `.kb/limits.toml` (65536
  bytes by default), read with the same parser as check 10. Check 10 does
  not measure logs against the note limits. An encrypted log has no size
  check.
- In `projects/<slug>/decisions.md`, a decision entry (a `##` heading and
  the lines up to the next heading of level 1 or 2) holds at most 15 lines
  under its heading, leading and trailing blank lines not counted. The
  warning points at the heading line. Code fences are not read for
  headings.
- A heading names a topic, not a session or a date. It warns when the
  heading holds a date (`2026-12-01`, `2026-12`, `3/12/2026`,
  `December 2026`, `4 Dec`) or starts with one of the words session,
  meeting, call, standup, sync, today, yesterday, tomorrow or "notes from".
  Headings in logs, archive/, skills/ and a project's `log/` folder are not
  checked, because a log is ordered by date on purpose.
- A file in a proposals folder (version 0.3) is exactly
  `users/<login>/proposals/YYYY-MM.md`, with a month from 01 to 12, and is
  at most `log_warn_bytes`. Check 10 does not measure it, as for logs.
- Every project folder `projects/<slug>/` holds `overview.md`,
  `decisions.md` and `open-threads.md`. Its `log/` folder is not required,
  because it appears with its first entry.

Logs and proposals are not routers and are outside the scope of check 2, so
checks 1 and 2 never ask for them to be routed. Checks 6 and 7 still read them.

### Secrets (check 6)

Check 6 reads every regular file in the folder, whatever its name or
extension, dot folders such as `.obsidian/` and `.trash/` and files such as
`.env` included. Only `.git` is left out. Nothing is skipped in silence. Each
of these gives a warning for check 6, with no line number:

| Message | When |
| --- | --- |
| file is UTF-16 text, scanned after decoding | a UTF-16 byte order mark. The file is still scanned |
| file is not UTF-8 text, scanned after lossy decoding | bytes that are not UTF-8. The file is still scanned |
| binary file, not scanned | a NUL byte in the first 8192 bytes, and no UTF-16 byte order mark |
| file is larger than the scan limit, not scanned | more than 4 MiB |
| symbolic link, not followed | a symbolic link or a Windows junction |
| name is not UTF-8, not scanned | a file or folder name that is not UTF-8. The path shows the replacement character U+FFFD |
| folder is deeper than the walk limit, not scanned | a folder more than 64 levels below the root |
| file looks encrypted, not scanned | the file is in the server's encrypted file format |
| not a regular file, not scanned | a device, a socket or a pipe |
| file cannot be read, not scanned | or a folder: a read error |

The message of a finding names the kind. Patterns, on one line each:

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
| url-with-password | `scheme://user:password@host` with a password that is not a placeholder. The user may be empty. The password runs to the last `@` before the host, so it may hold `@` or `/`. A password of digits followed by `/`, `?`, `#` or nothing is a port, not a password |
| credential-assignment | a name, then `:` or `=`, then a value of 12 or more characters that looks random. The names: `password`, `passwd`, `pwd`, `secret`, `api_key`, `apikey`, `access_token`, `auth_token`, `token`, `client_secret`, `secret_key`, `private_key`, `aws_secret_access_key`. A name may end a longer name joined by `_` or `-` (`GITHUB_TOKEN`, `DB_PASSWORD`, `MY_API_KEY`), and may stand in quotes or markdown emphasis (`**token**:`). It must not follow a letter or digit (`dbpassword` is not matched) |

A random looking value has a letter, a digit and at least 3.0 bits of entropy
per character. A value holding `://` is skipped for credential-assignment.

A value is a placeholder, and is skipped, when:

- it is a template or a reference: `<name>`, `{{ name }}`, `%NAME%`, or it
  starts with `$` (`$NAME`, `${NAME}`);
- it is masked: four of the same `*`, `#` or bullet in a row, or words
  made only of x (`xxxx-xxxx`);
- it was cut short with three or more dots or the one character ellipsis, and
  fewer than 12 characters are left, or fewer than 3 for a password in an
  address. The characters on both sides of the dots count together. A whole
  token with dots before, after or inside it is reported. A note in brackets
  right after the dots, as in `...[truncated token]`, is not part of the
  value when it holds plain words only (letters, no word of 12 or more, no
  capital inside a word, a number of up to three digits) and the value does
  not go on after it. A cut value is still reported when another word on its
  line could be the rest of it;
- it is one placeholder word, or it is 40 characters or shorter and one of
  its words is a placeholder word. A word is a run of letters and digits, so
  `your-token-here` is a placeholder and `yourZq8w...` is not.

The placeholder words: example, changeme, placeholder, your, dummy, sample,
redacted, todo, password, passwd, pass, secret, here, fake, none, null,
hidden, masked.

Accepted trade-offs: a secret cut into pieces that are each shorter than 12
characters is not found, and neither is the real start of a cut secret. In
return, a cut value is reported when an unrelated long code, such as a commit
sha, stands on its line.

Known limits: a token split across two lines is not found, and neither is
the body of a private key whose `-----BEGIN` line was removed.

### Personal data (check 7)

| Kind | Shape |
| --- | --- |
| phone-number | `+` and a country code with 9 to 15 digits in all. Or `NNN NNN NNNN` with optional brackets, dots, dashes or spaces. Or a ten digit local mobile number starting `05` |
| bank-account-iban | two letters, two digits, then 11 to 30 letters and digits that pass the IBAN check (the number left after dividing by 97 is 1) |
| identity-number | `NNN-NN-NNNN`. Or a run of 7 to 12 digits on a line that also holds one of: national id, identity, iqama, passport, ssn, social security, id number, and the Arabic words for identity, residence permit and passport |

A folder is marked sensitive by a file named `.sensitive` inside it. The file
may be empty. The mark covers every note below that folder. Check 7 skips
those notes. A `.sensitive` file at the root marks everything.

An empty marker only allows personal data. Encryption is a separate choice:
the server encrypts a folder only when the owner lists it in the setting
`KB_ENCRYPTED_FOLDERS`. Its first encrypted write then puts the folder's
wrapped key into the same marker file (see `src/core/src/seal.rs`). A
marker with a line `wrapped = ...` holds a key: its folder is encrypted.
A byte order mark and CRLF line endings in the marker are allowed.

Check 7 also warns, with no line number, when the markers and the files do
not agree:

| Message | When |
| --- | --- |
| encrypted file with no folder key on its path | a note in the encrypted format, and no marker on its path holds a key: it was moved, or its marker was deleted or emptied |
| plain note in an encrypted folder | a note that is not encrypted, below a marker that holds a key: written before the folder was encrypted, or by hand. The server encrypts it on its next write; its plain text stays in git history |
| file named like the .sensitive marker but not exactly .sensitive, it marks nothing | a file such as `.Sensitive` or `.sensitive.txt` |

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
kb-checks. CI runs the guard removal in shards (KB_GUARD_SHARD and
KB_GUARD_SHARDS, see CONTRIBUTING.md); every line still runs on every push.

## In a notes repository

checks/notes-ci.yml is a workflow to copy into a notes repository as
`.github/workflows/notes-checks.yml`. It runs the checks on every push and on
demand, and fails the run when check 1 or check 6 has a finding.
