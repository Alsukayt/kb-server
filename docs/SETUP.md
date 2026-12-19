# Setup

This guide takes you from nothing to a working connector: a private notes
repository on GitHub, a server on Cloudflare Workers that sits in front of
it, and an assistant that reads and writes your notes through that server.

Every step says how to check that it worked. Do the steps in order. A short
Arabic guide is in SETUP.ar.md.

Words in angle brackets, such as `<your-github-login>`, are values you fill
in. Never paste a secret into a command line or into a file inside a
repository. Where a secret is needed, this guide puts it in the clipboard
first and sends it from there. The one file that holds secrets is made for
the first deploy in a temporary folder outside every repository, and deleted
right after it (step 8).

Facts taken from other companies' pages carry the page and the day it was
read. Pages change. If a step does not match what you see, trust the page
and report it under Troubleshooting.

On Windows, every command is for PowerShell, and Wrangler is called as
`npx.cmd wrangler`. Plain `npx` runs the script `npx.ps1`, which the default
execution policy of Windows PowerShell blocks. On macOS and Linux it is
`npx wrangler`.

Many programs write notices to stderr, for example git ("Cloning into"),
npm, cargo and Wrangler. Windows PowerShell 5.1 may show the notices of any
command in red as NativeCommandError. This is harmless when the check that
follows the command passes.

## 1. What you need

- A GitHub account. It owns the notes repository and signs you in.
- A Cloudflare account on the free plan. It runs the server.
- An assistant that supports remote MCP connectors, for example Claude's
  custom connectors. Plans: custom connectors are open to Free, Pro, Max,
  Ultra, Team and Enterprise, and a Free account is limited to one
  (https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp,
  read 3 December 2026).
- Node.js and npm. Wrangler, Cloudflare's command line tool, runs on them.
  Wrangler supports the Current, Active and Maintenance Node.js lines
  (https://developers.cloudflare.com/workers/wrangler/install-and-update/,
  read 3 December 2026).
- Git, with an identity set for commits: `git config --global user.name`
  and `git config --global user.email` must print a value. Use the private
  GitHub address of step 4 as the email.
- Windows 11, macOS or Linux. Commands are given for PowerShell on Windows
  and for a POSIX shell on macOS and Linux.
- A web browser, a password manager and a clipboard. Secrets pass from the
  password manager through the clipboard (step 8).
- Rust, for the checks by hand (step 3 and step 14), path B in step 8,
  encryption (step 12) and `kb-migrate` (step 15). You can skip it if you
  use path A and never run those. Install it from https://rustup.rs. On
  Windows the build of the Worker takes 3 to 10 minutes and is quiet until
  done, and `npm ci` under a minute.

Check: `node --version` and `git --version` print a version. If you
installed Rust, `cargo --version` too. By default rustup puts `cargo` on the
PATH of new shells. If you installed with `--no-modify-path`, or `cargo` is
not found, add it to the current shell. PowerShell:

```
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
```

macOS and Linux:

```
export PATH="$HOME/.cargo/bin:$PATH"
```

The build script `scripts\build-worker.ps1` adds that folder to its own
PATH, so it finds `cargo` either way.

### Settle ownership first

Notes about an employer's projects may belong to the employer. Before you put
any such note in this repository, settle with the people involved what is
yours and what is the organization's. This is a question for people, not
something the template can decide. If in doubt, leave the note out.

### What passes through other hands

Your notes pass through three providers: GitHub (storage), Cloudflare (the
server) and the company behind your assistant. Do not store what the
assistant never needs, such as identity numbers or bank account numbers. The
best protection for those is to leave them out.

### Get the template

Clone the template into a folder of your choice. This guide calls that
folder `<template-folder>`. The address of the template repository,
`<template-url>`, is the address of the GitHub page you are reading this
guide on, with `.git` added at the end:

```
git clone <template-url> <template-folder>
```

Check: `<template-folder>` holds `example-notes`, `docs` and `scripts`.

## 2. Turn on two factor authentication

Whoever holds your GitHub account can sign in to the server and read every
note, so protect it first. Use a security key or an authenticator app, not
SMS.

1. On GitHub, open your profile picture, Settings, Password and
   authentication.
2. Choose Enable two-factor authentication and set up an authenticator app.
3. Then add a security key under Security keys, Add, Register new security
   key. A security key and a passkey need an authenticator app or SMS set up
   first.

Source: https://docs.github.com/en/authentication/securing-your-account-with-two-factor-authentication-2fa/configuring-two-factor-authentication
(read 3 December 2026).

Check: GitHub, Settings, Password and authentication shows two factor
authentication as enabled.

Turn it on for your Cloudflare account too, in its own profile settings.

## 3. Create the notes repository

The notes live in their own private repository. It is not the template.

1. On GitHub choose New repository. Name it for example `notes`. Choose
   Private. Do not add a README.
2. Clone it next to the template. This guide calls the clone
   `<notes-folder>`:

   ```
   git clone https://github.com/<your-github-login>/notes.git <notes-folder>
   ```

3. Copy the content of `<template-folder>/example-notes` into it. Include
   the hidden `.kb` folder and the file `.gitattributes`. Do not copy any
   `.git` folder.

   PowerShell:

   ```
   Copy-Item -Recurse -Force <template-folder>\example-notes\* <notes-folder>\
   Copy-Item -Recurse -Force <template-folder>\example-notes\.kb <notes-folder>\
   ```

   macOS or Linux:

   ```
   cp -R <template-folder>/example-notes/. <notes-folder>/
   ```

   Check: `<notes-folder>` holds `.gitattributes`, `.kb` and `users`.

   Keep every note with LF line endings and no byte order mark. The server
   refuses to edit a note with CRLF line endings. The file `.gitattributes`
   makes git store LF. Set your editor to LF too. Windows PowerShell 5.1
   `Set-Content` and `Out-File` write CRLF and a byte order mark, so do not
   use them on notes. The commands in this guide write LF without a mark.

   On Windows, `git add` may print "LF will be replaced by CRLF" warnings in
   a folder that has no `.gitattributes`. The `.gitattributes` from the
   example tells git to keep LF in the repository and in your folder, so the
   warnings do not appear and no note gets CRLF.

   To try everything locally before you touch GitHub, make the folder with
   `git init` instead of the clone in item 2. Add the remote later, when you
   push:

   ```
   git init -b main <notes-folder>
   ```

4. Rename the person folder `users/sample-user` to `users/<your-folder>`.
   The folder name is one lowercase word made of a to z, 0 to 9, hyphen or
   underscore. It can be your login in lowercase. Use the same name below.
   The folder is not tracked by git yet, so rename it with the shell, not
   with `git mv`. The text `sample-user` is also inside three files:
   `users/<your-folder>/README.md` (five paths),
   `users/<your-folder>/proposals/2026-12.md` (three targets of the example
   proposals) and `.kb/identities.toml` (the `folder` line, which the
   identity map below sets again). No other file holds it.

   PowerShell:

   ```
   Rename-Item <notes-folder>\users\sample-user <your-folder>
   foreach ($n in "README.md", "proposals\2026-12.md") {
     $f = "<notes-folder>\users\<your-folder>\$n"
     [IO.File]::WriteAllText($f, [IO.File]::ReadAllText($f).Replace("sample-user", "<your-folder>").Replace("`r`n", "`n"), (New-Object Text.UTF8Encoding $false))
   }
   ```

   macOS or Linux:

   ```
   mv <notes-folder>/users/sample-user <notes-folder>/users/<your-folder>
   perl -pi -e 's/sample-user/<your-folder>/g' <notes-folder>/users/<your-folder>/README.md <notes-folder>/users/<your-folder>/proposals/2026-12.md
   ```

5. Open `users/<your-folder>/profile.md` and the other personal files and
   replace the invented text with your own, or empty them. Every example note
   is invented.
6. Delete the invented projects, glossary, `people/` and `orgs/` if you do
   not want them, and remove their lines from the routers (`README.md`,
   `projects/README.md`). The file `users/<your-folder>/proposals/2026-12.md`
   shows what proposals look like (version 0.3). Delete it too, or keep it
   until you have read it. A proposals file is not a note and no router
   names it.
7. Set the `updated:` date of every note to today. The examples carry the
   date they were written. Without this, check 3 (step 14) warns once for
   each note, "updated is older than the last commit", after your first
   commit. Those warnings are expected after a copy and harmless. This
   command removes them. It changes only the `updated:` line, and writes LF
   without a byte order mark.

   PowerShell:

   ```
   $today = Get-Date -Format yyyy-MM-dd
   Get-ChildItem <notes-folder> -Recurse -File -Filter *.md | Where-Object { $_.FullName -notmatch '[\\/]\.git[\\/]' } | ForEach-Object {
     $old = [IO.File]::ReadAllText($_.FullName)
     $new = ($old -replace '(?m)^updated: \d{4}-\d{2}-\d{2}(?=\r?$)', "updated: $today").Replace("`r`n", "`n")
     if ($new -ne $old) { [IO.File]::WriteAllText($_.FullName, $new, (New-Object Text.UTF8Encoding $false)) }
   }
   ```

   macOS or Linux:

   ```
   today=$(date +%F)
   find <notes-folder> -name '*.md' -not -path '*/.git/*' -exec perl -pi -e 's/\r?\n/\n/; s/^updated: \d{4}-\d{2}-\d{2}$/updated: '"$today"'/' {} +
   ```

### Keep private notes in personal/ from the first commit

Put anything private in `users/<your-folder>/personal/` from the first
commit. The server hides another person's `personal/` folder, but git keeps
history. A note you move into `personal/` later stays readable in its older
commits, and the tool that reads a file at an older commit can still reach
it. A note that was private from the start never has that problem.

The example's `personal/` folder holds an empty file named `.sensitive`.
It marks the folder as sensitive for check 7 (step 14), so personal data
there is not warned about. It encrypts nothing: encryption is on only for
folders you list in step 12. Keep the file.

### The identity map

The file `.kb/identities.toml` links an account to its folder. It uses the
permanent numeric id of the account, never the login name, so a renamed
account keeps its folder.

1. Find your numeric id. Open this address in a browser, with your own login:

   ```
   https://api.github.com/users/<your-github-login>
   ```

   Read the number after `"id":`. The documentation of that endpoint is
   https://docs.github.com/en/rest/users/users (read 3 December 2026).
2. Edit `.kb/identities.toml`:

   ```
   version = 1

   [[person]]
   account = "github:<your-numeric-id>"
   folder = "<your-folder>"
   ```

The file `.kb/schema.toml` holds `version = 2`. Leave it as it is. The file
`.kb/limits.toml` holds the size limits of notes and routers (step 13). Leave
it as it is too.

Write the file with an editor set to LF, or with this command. PowerShell:

```
[IO.File]::WriteAllText("<notes-folder>\.kb\identities.toml", "version = 1`n`n[[person]]`naccount = `"github:<your-numeric-id>`"`nfolder = `"<your-folder>`"`n", (New-Object Text.UTF8Encoding $false))
```

### Commit, check and push

From `<notes-folder>`:

```
git add -A
git commit -m "First notes"
```

Check, from `<template-folder>`, with Rust installed (step 1):

```
cargo run -p kb-checks -- <notes-folder> --report report.txt
```

The file `report.txt` is a scratch file. The command writes it in the folder
where you run it, here `<template-folder>`, and git ignores it there. Delete
it when you have read it. The output ends with `kb-checks: 0 fail, 0 warn`. The first run builds the
checks. It takes under a minute after the Worker build, and a few minutes on
a fresh machine. Run it after the first commit: before it,
check 3 says "git history is not available" and does not run. Step 14 has
more on the checks. Then, from `<notes-folder>`:

```
git push
```

The branch must be `main`, or set the setting `NOTES_BRANCH` in step 8 to
the branch you use. The repository needs at least one commit.

## 4. Commit author: use GitHub's private address

Every commit the server makes is signed with an author name and email. If
you leave them unset, GitHub uses the account of the token. To keep your own
address out of the history, use GitHub's private address.

1. On GitHub open Settings, Emails. Choose Keep my email addresses private.
   The page then shows your no reply address, of the form
   `<id>+<your-github-login>@users.noreply.github.com`.
2. You will set it as `COMMIT_AUTHOR_NAME` and `COMMIT_AUTHOR_EMAIL` in
   step 8. Both must be set together, or both left empty.

Source: https://docs.github.com/en/account-and-profile/how-tos/email-preferences/setting-your-commit-email-address
(read 3 December 2026). That page does not show the exact form of the address
itself. Copy it from your Emails settings page.

## 5. Make the repository token

The server reaches your notes with a fine grained token. The token can reach
the notes repository and nothing else, so a leak does not touch your other
repositories.

1. GitHub, Settings, Developer settings, Personal access tokens,
   Fine-grained tokens, Generate new token.
2. Name it for example `kb-server`.
3. Set an expiration. Choose a short one, such as 90 days. Write the date in
   your calendar.
4. Resource owner: your account.
5. Repository access: Only select repositories, then the notes repository.
6. Permissions: Contents, Read and write. Leave every other permission off.
   GitHub adds Metadata, Read-only, by itself. That is expected: leave it.
7. Generate token and copy it. GitHub shows it once.

Source: https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens
(read 3 December 2026).

Save the token in a password manager. Step 8 takes it from there.

### Rotate the token

GitHub's page describes no regenerate button. To rotate: make a new token
with the same settings, set it as `NOTES_TOKEN` (step 8, Change one secret
later), check `kb_status` (step 10), then delete the old token on the
Fine-grained tokens page.

## 6. Register the GitHub OAuth app

GitHub confirms who signs in. The server is an OAuth client of GitHub, which
you register by hand.

You need the server's address first. It has the form
`https://kb-server.<your-workers-subdomain>.workers.dev`. The subdomain is
shown in the Cloudflare dashboard under Workers and Pages. If your account
has none yet, Cloudflare asks you to choose one. The Worker name is
`kb-server`, set in `wrangler.toml`. Write the full address down as
`<base-url>`. It has no path and no trailing slash.

1. GitHub, Settings, Developer settings, OAuth apps, New OAuth App.
2. Application name: anything, for example `Notes server`.
3. Homepage URL: `<base-url>`.
4. Authorization callback URL: `<base-url>/callback`.
5. Register application. Then choose Generate a new client secret.
6. Save the Client ID and the client secret in your password manager.

Source for the registration steps:
https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/creating-an-oauth-app
(read 3 December 2026). That page does not cover the client secret. The
button name above is from memory and not verified. Use what you see on the
page.

## 7. The allowed list

`ALLOWED_ACCOUNTS` holds the permanent ids that may get a grant, written as
`github:<number>` and separated by commas. For one person it is
`github:<your-numeric-id>`, the number from step 3. Never put login names
there: the server refuses them, because a login name can change hands.

The list is checked when a grant is issued, not on every request. To cut off
someone already signed in, revoke the grant (step 11). The list cannot be
empty: with no account left, the server stops serving (step 16).

## 8. Deploy the server

Two paths. Path A uses a built Worker from a release and needs no Rust. Path
B builds the Worker from source. Both end in a folder this guide calls
`<worker-folder>`. The rest of this step runs there.

### Path A: from a release

Releases before 0.3 have no search block and fewer tools. Use 0.3 or later
with this guide.

1. Open the Releases page of the template repository and download the file
   `kb-server-worker-<version>.tar.gz` and its checksum file.
2. Check the checksum. macOS or Linux:

   ```
   sha256sum -c kb-server-worker-<version>.tar.gz.sha256
   ```

   macOS without `sha256sum`: `shasum -a 256 -c kb-server-worker-<version>.tar.gz.sha256`.
   PowerShell:

   ```
   (Get-FileHash kb-server-worker-<version>.tar.gz -Algorithm SHA256).Hash.ToLower()
   Get-Content kb-server-worker-<version>.tar.gz.sha256
   ```

   The two values must be equal. If not, stop and report it (SECURITY.md).
3. Extract it into a new empty folder, `<worker-folder>`, and install the
   pinned Wrangler:

   ```
   mkdir <worker-folder>
   tar -xzf kb-server-worker-<version>.tar.gz -C <worker-folder>
   cd <worker-folder>
   npm ci
   ```

   The folder now holds `wrangler.toml`, `package.json`,
   `package-lock.json`, `build/worker/` and, after `npm ci`,
   `node_modules/`. `npm ci` installs exactly the Wrangler version in the
   lock file.

### Path B: from source

You need Rust (step 1, with `cargo` on the PATH). Inside
`<template-folder>`, rustup reads `rust-toolchain.toml` and installs the
pinned toolchain and the `wasm32-unknown-unknown` target on first use.

Linux and macOS. worker-build is pinned to 0.8.7, the release that goes
with workers-rs 0.8.7 in the Worker's `Cargo.lock`; it fetches the
wasm-bindgen 0.2.130 that the lock names (crates.io,
https://crates.io/api/v1/crates/worker-build/versions, read 4 December
2026). Not yet run on Linux or macOS by this project.

```
cargo install worker-build --version 0.8.7 --locked
cd <template-folder>/src/adapters/platform/cloudflare/worker
worker-build --release
npm ci
```

Windows. worker-build does not install on every Windows machine, so the
repository has its own build script. The repository is built on Windows
with the GNU host toolchain (`x86_64-pc-windows-gnu`), which brings its own
linker. Choose it once, before the first build:

```
rustup set default-host x86_64-pc-windows-gnu
```

If you keep the default MSVC host instead, install Visual Studio Build Tools
with the C++ workload first, or the build cannot link. Then, from
`<template-folder>`:

```
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-worker.ps1
cd src\adapters\platform\cloudflare\worker
npm ci
```

The flag lets the script run for this one command when your machine blocks
scripts.

Check: the file `build/worker/shim.mjs` exists in
`<template-folder>/src/adapters/platform/cloudflare/worker`. That folder is
your `<worker-folder>`.

### What `npm ci` says about vulnerabilities

`npm ci` prints "3 high severity vulnerabilities". Checked on 4 December
2026 with `npm audit` in the worker folder: all three are one advisory,
GHSA-37g9-w4hg-h9qr (memory exhaustion in the `ws` package), reached through
`wrangler` and `miniflare`. They are Wrangler's local tools, which run on
your machine for `wrangler dev`. `npm audit --omit=dev` reports 0
vulnerabilities, and nothing from `node_modules` is uploaded: the deployed
Worker is the built Rust code only. Do not run `npm audit fix --force`: it
changes the pinned Wrangler. A newer Wrangler arrives with a new release
(step 17).

### Check the Worker without logging in

This builds the upload and stops before sending it. It needs no account.
PowerShell, in `<worker-folder>`:

```
$out = Join-Path $env:TEMP "kb-dry-run"
npx.cmd wrangler deploy --dry-run --outdir $out
Remove-Item -Recurse -Force $out
```

macOS and Linux:

```
out=$(mktemp -d)
npx wrangler deploy --dry-run --outdir "$out"
rm -rf "$out"
```

Check: the output shows a line `Total Upload:` with a size (about 2.5 MiB,
about 770 KiB gzipped), a list of bindings that includes `env.LOGIN_STORE
(LoginStore) Durable Object`, and ends with `--dry-run: exiting now.` Wrangler
may also say a newer version exists. Ignore that.

### Log in to Cloudflare

PowerShell:

```
npx.cmd wrangler login
```

macOS and Linux:

```
npx wrangler login
```

A browser page asks you to allow Wrangler. Check: `npx.cmd wrangler whoami`
(or `npx wrangler whoami`) shows your account.

### Settings that are not secret

Open `wrangler.toml` in an editor set to LF and no byte order mark, and set,
inside `[vars]`:

```
COMMIT_AUTHOR_NAME = "<your-github-login>"
COMMIT_AUTHOR_EMAIL = "<id>+<your-github-login>@users.noreply.github.com"
NOTES_BRANCH = "main"
```

Leave `DYNAMIC_REGISTRATION` empty. Leave `KB_SEARCH_REBUILD` empty (see
the search index below). Leave `[observability]` as it is
(`enabled = false`, see step 13). Keep this edited `wrangler.toml`: step 17
never overwrites it.

`KB_FIND_PLAN` chooses how the search tool `kb_find` reads an area. Leave
it unset, or set `KB_FIND_PLAN = "free"`, on Cloudflare's free plan: the
server then reads a small area note by note and refuses an area that needs
more than 22 reads, pointing to the router, `kb_outline` and `kb_read` by
section. Set `KB_FIND_PLAN = "paid"` only after you moved the account to
the Workers Paid plan yourself: the server then reads the whole commit as
one archive (two requests to GitHub) and searches areas of any size within
its limits (16 MiB packed, 64 MiB unpacked). On the free plan the archive
would pass the CPU limit, so `paid` there makes searches fail. Any other
value stops the server with an error that names the setting.

### Before the secrets: clipboard history

The secrets below pass through the clipboard. A clipboard history or a
clipboard shared with other devices keeps them.

- Windows: open Settings, System, Clipboard and turn off Clipboard history
  across your devices. After the secret steps, press Windows logo key + V
  and choose Clear all, or choose Clear under Clear clipboard data on the
  same Settings page. Pinned items are not cleared, so never pin a secret
  (https://support.microsoft.com/en-us/windows/clipboard-in-windows-c436501e-985d-1c8d-97ea-fe46ddf338c6,
  read 4 December 2026).
- macOS: Universal Clipboard sends what you copy to your other nearby Apple
  devices. It needs Handoff, which is on by default
  (https://support.apple.com/en-us/102430, read 4 December 2026). Turn
  Handoff off on the Mac for these steps.
- Any clipboard manager keeps a history. Pause it, or clear its history
  after these steps.

PowerShell only: some consoles put a byte order mark in front of text piped
to a program, and the program then takes it as part of the secret. Run this
line once in each PowerShell window you use for secrets or keys:

```
$OutputEncoding = [Console]::InputEncoding = New-Object System.Text.UTF8Encoding $false
```

It was needed on the machine this guide was written on (4 December 2026):
without it, a key piped to `kb-keys digest` was refused.

### The six required secrets

Six settings are required. The deploy fails, naming the missing one, when
any is not set. All six are secrets:

| Name | Value |
| --- | --- |
| `BASE_URL` | `<base-url>` from step 6 |
| `GITHUB_CLIENT_ID` | the OAuth app's client id |
| `GITHUB_CLIENT_SECRET` | the OAuth app's client secret |
| `ALLOWED_ACCOUNTS` | `github:<your-numeric-id>` |
| `NOTES_REPOSITORY` | `<your-github-login>/notes` |
| `NOTES_TOKEN` | the fine grained token from step 5 |

Source for the required list:
https://developers.cloudflare.com/workers/configuration/secrets/ (read 3
December 2026): with `secrets.required` set, a deploy fails with a clear
error if a required secret is missing, and it only checks that they exist.

### The search index

`kb_search` searches the notes by meaning, so a question in Arabic finds an
English note and the reverse. It needs two bindings, both declared in
`wrangler.toml` between the lines `# BEGIN search bindings` and
`# END search bindings`:

| Binding | What it is |
| --- | --- |
| `AI` | Workers AI. It makes the embeddings with the model `@cf/baai/bge-m3`. |
| `VECTORIZE` | A Vectorize index named `kb-search`, 1024 dimensions, cosine. |

Create the index once, after you log in and before the first deploy:

```
npx.cmd wrangler vectorize create kb-search --dimensions=1024 --metric=cosine
```

A deploy fails while that index does not exist. To run without search,
delete the block between the two marker lines before you deploy. Then
`kb_search` answers that search is not configured and points to `kb_find`,
and `kb_related` compares shared words instead and says so.

What leaves the notes repository: the text of each section is sent to
Workers AI to be embedded, inside your Cloudflare account. A note in a
folder marked sensitive (every encrypted folder is one) is never sent and
never indexed. The index stores only the path, the line range, the commit
and the kind of each section, never its text and never its heading.

The index fills itself. The hourly trigger that sweeps the login store also
compares the index with the branch head and embeds what changed, at most 30
storage requests per run on the free plan. A large base takes several runs
the first time (see below). Before the first run has saved its state, `kb_search`
answers that the index is not built yet. While the first pass is running it
answers from what is embedded so far, with `behind_head` true and no
`indexed_commit`, so a result may be missing. Every write through the server re-embeds the
sections it changed right after its commit. Until the next hourly run,
`kb_search` says the index is behind the head.

On the free plan one run is small, so a large base gets its search by
meaning after several hourly runs. The sync lists the notes one folder per
request and reads one note per request. A run lists up to 23 folders or
reads about 22 notes (each note of up to 32 sections), then saves where it
stopped and the next run goes on from there. Folders count without
`archive/` and folders that start with a dot; the root counts. Roughly:

| Base | Runs | Time |
| --- | --- | --- |
| 20 folders, 200 notes | 11 | about 11 hours |
| 40 folders, 400 notes | 21 | about a day |
| 100 folders, 1,000 notes | 51 | about two days |

The runs are the folders divided by 23, rounded up, plus the notes divided
by 22, rounded up, at one run an hour. They are worked out from the request limit,
not measured on a deployed Worker. While the first pass runs, `kb_search`
answers from what is embedded so far and its answer holds a `sync` field
with counts only: `folders_listed` while the tree is listed, then
`files_done` and `files_total`. If the branch head moves meanwhile, the
pass finishes at the commit it began at and the next run starts a new pass
for the new head, so nothing is missed and a deleted note loses its vectors
at the end of that next pass. After the first pass a run only syncs what
changed. The Workers Paid plan with `KB_FIND_PLAN = "paid"` (see above)
allows 2,000 requests a run and finishes a base of this size in one run.
Until the first run has saved its state, `kb_search` refuses and
`kb_related` compares shared words.

To check that it works, connected as in step 10, ask the assistant to call
`kb_search` with a short question. A finished index gives an
`indexed_commit` and a list of sections. It shows `behind_head` as true until the index
catches up with the latest commit. "Search by meaning is not configured"
means the two bindings are missing from the deployed `wrangler.toml`.

To rebuild the index from git, set `KB_SEARCH_REBUILD` to `head` or to a
full commit id with your next deploy. Each new value runs once, on the next
hourly run:

```
npx.cmd wrangler deploy --var KB_SEARCH_REBUILD:head
```

Free allowances, read on 14 December 2026:

- Workers AI: 10,000 Neurons a day on every plan; `bge-m3` costs 1,075
  Neurons per million input tokens. Past the allowance, operations fail
  with an error until 00:00 UTC
  (https://developers.cloudflare.com/workers-ai/platform/pricing/).
- Vectorize on the free plan: 30 million queried and 5 million stored
  vector dimensions a month, so about 4,800 sections at 1024 dimensions
  (https://developers.cloudflare.com/vectorize/platform/pricing/).

When an allowance is used up or rate limited, `kb_search` refuses and points to `kb_find`
and `kb_outline`, and `kb_related` compares shared words instead. Writes
still land; the index catches up later.

### First deploy: the code and the six secrets together

A Worker that was never deployed has no secrets yet, and the required list
stops a deploy without them. Wrangler uploads secrets with the code in one
deploy: `wrangler deploy --secrets-file <path>`, with a JSON or `.env` file
(https://developers.cloudflare.com/workers/configuration/secrets/, section
Upload secrets alongside code, read 4 December 2026). The help of the pinned
Wrangler 4.170.0 lists the same flag, and adds that `.env` values expand
`$VAR`, so this guide uses JSON (`npx.cmd wrangler deploy --help`, run 4
December 2026).

The file is made in a new temporary folder outside every repository, one
value at a time from the clipboard, and deleted right after the deploy.
Copy each value from your password manager just before its line.

PowerShell, in `<worker-folder>`:

```
$dir = Join-Path $env:TEMP ("kb-secrets-" + [guid]::NewGuid())
New-Item -ItemType Directory $dir | Out-Null
$file = Join-Path $dir 'secrets.json'
$s = [ordered]@{}
```

Then, for each of the six names, copy the value and run its line:

```
$s.BASE_URL = (Get-Clipboard -Raw).Trim()
$s.GITHUB_CLIENT_ID = (Get-Clipboard -Raw).Trim()
$s.GITHUB_CLIENT_SECRET = (Get-Clipboard -Raw).Trim()
$s.ALLOWED_ACCOUNTS = (Get-Clipboard -Raw).Trim()
$s.NOTES_REPOSITORY = (Get-Clipboard -Raw).Trim()
$s.NOTES_TOKEN = (Get-Clipboard -Raw).Trim()
```

Check the names and lengths, never the values, then deploy and delete:

```
$s.Keys | ForEach-Object { "$_ $($s[$_].Length)" }
Set-Clipboard -Value ' '
[IO.File]::WriteAllText($file, ($s | ConvertTo-Json))
try { npx.cmd wrangler deploy --secrets-file $file } finally { Remove-Item -Recurse -Force $dir }
Remove-Variable s
```

macOS and Linux, in `<worker-folder>`. First say how to read the clipboard.
macOS:

```
clip() { pbpaste; }
```

Linux with xclip (on Wayland use `clip() { wl-paste; }`):

```
clip() { xclip -selection clipboard -o; }
```

Then make the folder and the helper that adds one value:

```
dir=$(mktemp -d); file="$dir/secrets.json"; printf '{}' > "$file"; chmod 600 "$file"
add() { clip | node -e 'const fs=require("fs");const [f,n]=process.argv.slice(1);const o=JSON.parse(fs.readFileSync(f,"utf8"));o[n]=fs.readFileSync(0,"utf8").trim();fs.writeFileSync(f,JSON.stringify(o))' "$file" "$1"; }
```

For each of the six names, copy the value and run its line:

```
add BASE_URL
add GITHUB_CLIENT_ID
add GITHUB_CLIENT_SECRET
add ALLOWED_ACCOUNTS
add NOTES_REPOSITORY
add NOTES_TOKEN
```

Check the names and lengths, then clear the clipboard, deploy and delete:

```
node -e 'const o=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8"));for(const k in o)console.log(k,o[k].length)' "$file"
printf '' | pbcopy
npx wrangler deploy --secrets-file "$file"; rm -rf "$dir"
```

On Linux clear with `printf '' | xclip -selection clipboard` (or
`wl-copy --clear`) instead of `pbcopy`.

Check: the output ends with the Worker's address and says the cron trigger
`17 * * * *` is set, and the temporary folder is gone. If it complains about
the cron trigger, see step 13. Not verified on a real first deploy: that the
required list counts secrets sent in the same deploy. If the deploy names a
missing secret that is in the file, see Troubleshooting.

### Change one secret later

After the first deploy, change one secret from the clipboard. Wrangler
accepts a piped value: "The put command can also receive piped input"
(https://developers.cloudflare.com/workers/wrangler/commands/workers/, read
3 December 2026). Each `secret put` makes a new version of the Worker and
deploys it at once (https://developers.cloudflare.com/workers/configuration/secrets/,
read 4 December 2026).

PowerShell, in `<worker-folder>` (copy the value first):

```
(Get-Clipboard -Raw).Trim() | npx.cmd wrangler secret put NOTES_TOKEN
Set-Clipboard -Value ' '
```

macOS:

```
pbpaste | npx wrangler secret put NOTES_TOKEN
printf '' | pbcopy
```

Linux with xclip (use `wl-paste` and `wl-copy --clear` on Wayland):

```
xclip -selection clipboard -o | npx wrangler secret put NOTES_TOKEN
printf '' | xclip -selection clipboard
```

## 9. Check the server

Open `<base-url>/.well-known/oauth-protected-resource` in a browser. It
shows a small JSON text naming `<base-url>/mcp`. Any path the server does not
know answers 404.

If instead you see "The server is not configured" and a setting name, that
setting is missing or malformed. Set it again (step 8, Change one secret
later).

Do the full check, `kb_status`, in step 10, after you connect.

## 10. Connect your assistant

For Claude's custom connectors (page read 3 December 2026,
https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp):

1. Open Customize, Connectors, then Add, then Add custom connector.
2. Name: anything. Server URL: `<base-url>/mcp`, exactly. Continue.
3. Leave the authentication on sign in, and the OAuth client on Claude's
   published identity. Add.
4. On a Team or Enterprise plan an owner adds it under Organization
   settings, Connectors, and members then connect on their own.

The sign in then runs in your browser:

1. A consent page of the server opens. It names the app asking, where it
   will return to, and a choice: Read or Write. Read is chosen by default.
   Choose Write only if you want the assistant to change notes. A read grant
   is never shown the write tools.
2. Allow. GitHub asks you to sign in and to authorize the OAuth app.
3. You return to the assistant, which says the connector is connected.

Check, in a new chat with the connector switched on: ask "Call kb_status".
It answers with a build marker, whether the repository credential is set and
its length (never its value), the head commit, and the state of encryption.
Then ask a question about your notes, for example "What is in my
preferences?". The assistant should call `kb_router` first, and answer from
the notes. If it does not call `kb_router` first, tell it to start with
`kb_router`.

The server has fourteen tools. A read grant sees eight: `kb_status`,
`kb_router`, `kb_read`, `kb_outline`, `kb_find`, `kb_search`, `kb_related`
and `kb_history`. A write grant sees those and six more: `kb_append`,
`kb_edit`, `kb_replace_section`, `kb_write`, `kb_move` and `kb_propose`.
Only `kb_router` returns your rules whole. Every other tool returns the
short block of absolute rules: the section `## Absolute rules` of your
`preferences.md`, up to 1000 bytes. Put the rule that is broken most often
on the last line of that section. If you have no such section, the first 300
bytes of the first section stand in, so add the section.

So the server reads the section `## Absolute rules` in your `preferences.md`
and sends those lines with every answer, except the answers of `kb_router`
(which sends the whole rules) and `kb_status` (which sends none). Without
that section it sends only the first lines of the first level 2 section, up
to 300 bytes. Keep the rules you must have followed in that section.

`kb_propose` saves a fact for you to accept. It writes to
`users/<your-folder>/proposals/YYYY-MM.md` and never to a note. It is not a
read of your notes: the file is made by the first proposal. You accept or
reject proposals at the monthly tidy (docs/TIDYING.md).

The folder `<template-folder>/skill/kb-notes` holds a skill for the
assistant. It teaches the order that keeps answers small: the root router,
then one area, then the outline of a file and one section of it; exact text
with `kb_find`; meaning with `kb_search`; the section Now replaced and not
appended to; history added to the month log; `kb_propose` for what you did
not ask to record; a closing step before the assistant says that work is
done; a refusal for size answered by splitting the note. It also carries the
monthly tidy (docs/TIDYING.md). The example `preferences.md` in
`example-notes` repeats the closing step in plain words, for you to keep or
change. A skill is a folder with a
`SKILL.md` file. How to add one depends on your assistant, and this guide has
not checked the steps for any of them. Read your assistant's own page.

### Connect ChatGPT

Steps as read on 19 December 2026. ChatGPT may move them.

1. In ChatGPT open Plugins, then Add, then Add custom MCP server.
2. Give it a name and the server address, ending in `/mcp`:

   ```
   https://<your-worker>.workers.dev/mcp
   ```

3. ChatGPT finds the OAuth settings by itself. It signs in with its Client
   ID Metadata Document, so there is no client id to paste.
4. The consent page of the server opens. Choose Read or Write, as above.
5. GitHub may not ask you to sign in again if you are already signed in.

The plugin belongs to your ChatGPT account. It works on every device signed
in to that account.

Codex keeps its list of servers on each machine. Add the server on each
machine, then sign in there:

```
codex mcp login <name>
```

### Set up Codex on another machine

Do this on each machine where you use Codex, after your server runs. You need
a copy of this template folder on that machine. You do not need a Rust
toolchain.

PowerShell:

```
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\setup-codex.ps1 -Name <name> -Url https://<your-worker>.workers.dev/mcp
```

macOS and Linux:

```
bash scripts/setup-codex.sh --name <name> --url https://<your-worker>.workers.dev/mcp
```

In order, the command:

1. Adds a `[mcp_servers.<name>]` table with the address to the Codex config
   (`.codex/config.toml` in your home folder). Other tables stay as they are.
   If an entry with that name exists and differs, it shows it and stops. Add
   `-Replace` (PowerShell) or `--replace` (bash) to replace it.
2. Copies `skill/kb-notes` to `.codex/skills/kb-notes`. To copy a second skill
   folder of your own, for example a local copy of `skills/<name>/` from your
   notes, add `-ExtraSkill <folder>` or `--extra-skill <folder>`. The folder
   needs a `SKILL.md`.
3. Writes a few lines in `.codex/AGENTS.md` between a begin and an end marker.
   A rerun replaces them and does not add them twice.
4. Runs `codex mcp login <name>`, or prints it when `codex` is not on the path.
   Add `-NoLogin` or `--no-login` to print it and not run it.

Add `-DryRun` or `--dry-run` to see what would change without changing
anything. Before it changes `config.toml` or `AGENTS.md` it copies the file
to the same name with `.bak-` and the date, and says where. The command asks
for no token and writes none.

The command edits a file only when it understands its shape. If an entry for
the name exists in a form it does not edit (for example `[mcp_servers]` with
`<name> = { ... }`, dotted keys, a single quoted or spaced header, or a
sub table), or the entry holds a multi line value, it stops with exit code 2
and changes nothing, even with `-Replace`. Edit `config.toml` by hand then. If
`AGENTS.md` holds a begin marker without its end marker, or the markers do not
pair, it stops with exit code 1 and changes nothing. A file that mixes line
endings is refused the same way. The name must start with a letter or a
digit, and `http://` is accepted only for `localhost` and `127.0.0.1`.

## 11. Revoke a grant

The allowed list is checked when a grant is issued, not on every request, so
removing a name does not cut a token already issued. To cut one, delete the
grant. The revoke route is closed (answers 404) until you set its key.

Run the scripts from `<template-folder>` and the `wrangler` commands from
`<worker-folder>`.

1. Make a key. It goes to the clipboard only, and the script prints only its
   SHA-256. The digest is not secret.

   PowerShell:

   ```
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\revoke-grant.ps1 -NewKey
   ```

   macOS and Linux (it needs `pbcopy`, `wl-copy` or `xclip`, and refuses
   without one):

   ```
   bash scripts/revoke-grant.sh new-key
   ```

2. Save the key in your password manager now: paste it from the clipboard
   into a new entry. Do this before you copy anything else, or the key is
   lost.
3. Set the digest. Run the command below and type the printed digest at the
   prompt:

   ```
   npx.cmd wrangler secret put REVOKE_KEY_SHA256
   ```

   On macOS and Linux it is `npx wrangler secret put REVOKE_KEY_SHA256`.
4. List, then revoke.

   PowerShell: copy the key from your password manager, then:

   ```
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\revoke-grant.ps1 -Base <base-url> -Account github:<id> -List
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\revoke-grant.ps1 -Base <base-url> -Account github:<id>
   Set-Clipboard -Value ' '
   ```

   macOS and Linux: read the key into a variable without showing it. Run
   the first line, paste the key from your password manager, press Enter
   (nothing is shown), then run the rest:

   ```
   read -rs KB_REVOKE_KEY; export KB_REVOKE_KEY
   bash scripts/revoke-grant.sh list <base-url> github:<id>
   bash scripts/revoke-grant.sh revoke <base-url> github:<id>
   unset KB_REVOKE_KEY
   ```

   The scripts print DONE or NOT DONE. They refuse a plain http address that
   is not on your own computer, so the key never travels in clear text.
5. Delete the secret again when you are done, so the route is closed:

   ```
   npx.cmd wrangler secret delete REVOKE_KEY_SHA256
   ```

   On macOS and Linux it is `npx wrangler secret delete REVOKE_KEY_SHA256`.
   Then delete the key from your password manager and clear the clipboard
   and its history (step 8).

Also remove the person from `ALLOWED_ACCOUNTS`, or they can sign in again.

## 12. Optional: encrypt a folder

Encrypt little. Encrypted notes cannot be read by local editors, by a direct
repository connector or by the checks, and their history shows no readable
change. If you lose the master key, the encrypted notes are lost for good:
no one can read them again, not the server, not you, and no recovery
exists. Keep two copies of the key in safe places.

### How it works

A folder is encrypted when it, or a folder above it, is listed in the secret
`KB_ENCRYPTED_FOLDERS`. Encryption is off until you list one. Each file
written there is sealed with AES-256-GCM under a data key for that folder.
The data key sits in the folder's marker file, `.sensitive`, wrapped by a
master key that only Cloudflare's secret store holds (`KB_MASTER_KEY`). The
server decrypts when it reads and encrypts before it commits. The master
key is needed only when a folder is listed.

The list is a secret, never a variable in `wrangler.toml` or on the
dashboard. Two reasons. It names your private folders. And a deploy deletes
every variable that is not in `wrangler.toml`: "When not used (or set to
false), Wrangler will delete all vars before setting those found in the
Wrangler configuration" (help of `--keep-vars` in `npx.cmd wrangler deploy
--help`, Wrangler 4.170.0, run 4 December 2026). A list kept as a dashboard
variable would be dropped by your next deploy, and new notes in a folder
without a key yet would then be written in plain text. The server cannot
tell a secret from a variable, so it cannot catch this for you.

The rules for the list: folder paths from the root of the notes, separated
by commas, spaces around each ignored. Lowercase a to z, 0 to 9, hyphen,
underscore and dot only. No segment that starts with a dot, no folder name
that ends in `.md`, no leading, trailing or double slash. The root cannot
be listed, a folder cannot be listed twice, and no listed folder may sit
inside another (list the outer one only). Example:
`users/<your-folder>/personal`.

What the server refuses in a listed folder, so that no note is written in
plain text or under a key that would be lost:

- every write until the backup of the master key is confirmed (point 5);
- every write while the folder's `.sensitive` marker is missing;
- a first key for a folder whose marker is empty while encrypted files
  already sit below it;
- a marker it cannot read, or one the master key does not open;
- a change to a marker through the server, a move out of the folder into
  one that is not encrypted, and content that is already encrypted.

A folder that is not listed but whose marker holds a key refuses writes
until you list it again. Reads still work there.

### Turn it on

Run `cargo` from `<template-folder>`, `git` in `<notes-folder>`, and
`wrangler` in `<worker-folder>`. Do the clipboard steps of step 8 first,
including, in PowerShell, the line that removes the byte order mark.

1. List a folder before private notes go into it. Listing does not
   encrypt the past: notes committed before stay readable in older commits,
   and a plain note already in the folder is encrypted only at its next
   write.
2. Commit an empty `.sensitive` file in each folder you will list. The
   example's `users/<your-folder>/personal/.sensitive` is already there.
   For another folder, PowerShell:

   ```
   New-Item -ItemType File <folder>\.sensitive
   ```

   macOS and Linux: `touch <folder>/.sensitive`. Then commit and push.
   Never edit a marker by hand once the server has written a key into it.
3. Make a master key, straight into the clipboard.

   PowerShell:

   ```
   cargo run -q -p kb-keys -- new | Set-Clipboard
   ```

   macOS: `cargo run -q -p kb-keys -- new | pbcopy`. Linux:
   `cargo run -q -p kb-keys -- new | xclip -selection clipboard`.
4. Save the key in your password manager now, from the clipboard, before
   you copy anything else. It starts with `kbmk1_`.
5. Confirm the backup. Copy the key from the password manager (not from the
   step before), then compute its digest:

   PowerShell:

   ```
   Get-Clipboard -Raw | cargo run -q -p kb-keys -- digest
   ```

   macOS: `pbpaste | cargo run -q -p kb-keys -- digest`. Linux:
   `xclip -selection clipboard -o | cargo run -q -p kb-keys -- digest`.

   It prints 64 hex digits. If you run `digest` without a pipe instead, it
   waits for the key: paste it, then end the input with Ctrl+Z and Enter on
   Windows, or Ctrl+D on macOS and Linux. The pasted key stays on screen, so
   clear the screen after (`Clear-Host`, or `clear`).
6. Set three secrets, in this order, each with Change one secret later of
   step 8: `KB_MASTER_KEY_BACKUP_SHA256` (the digest),
   `KB_MASTER_KEY` (the key, copied from the password manager), and last
   `KB_ENCRYPTED_FOLDERS` (the list). A list without the master key stops
   the server, so the list comes last.
7. Make the first encrypted write soon, while the folder holds few files.
   Before a folder's first key the server looks below it at most 12 times
   for encrypted files, and refuses beyond that.
8. Check: `kb_status` shows `"master_key_set": true` and
   `"backup": "confirmed"`. Write a note into the folder and read it back.
   On GitHub the file now starts with `kb-sealed 1`, and the marker holds
   `version`, `key`, `master` and `wrapped`. Pull before you edit locally.
   Clear the clipboard and its history.

Commit messages: for any commit that touches an encrypted folder, the reason
the assistant gave is replaced by `withheld (encrypted folder)`. The paths,
the client and the session stay, because paths are not secret by design.

If a marker was emptied or deleted in git, the server refuses writes there.
Restore it from history: find the last commit that held its key with
`git log -p -- <folder>/.sensitive`, then
`git checkout <commit> -- <folder>/.sensitive`, commit and push.

### Rotate the master key

Rotation makes a new master key and rewraps each folder's data key. Files
are not re-encrypted. `kb-keys rotate` takes the path to `<notes-folder>`,
works on a clean clone that is not behind its upstream branch, and commits
every changed marker in one commit. It never pushes.

1. In `<notes-folder>`: `git pull`. Commit or remove any change first.
2. Make the new key into the clipboard (point 3 above) and save it in your
   password manager as the new key. Keep the old one.
3. Put both keys into the shell, one at a time from the password manager.

   PowerShell. Copy the old key, run the first line; copy the new key, run
   the second; then clear the clipboard:

   ```
   $env:KB_OLD_MASTER_KEY = (Get-Clipboard -Raw).Trim()
   $env:KB_NEW_MASTER_KEY = (Get-Clipboard -Raw).Trim()
   Set-Clipboard -Value ' '
   ```

   macOS and Linux. Run each line, paste the key it asks for, press Enter
   (nothing is shown):

   ```
   read -rs KB_OLD_MASTER_KEY; export KB_OLD_MASTER_KEY
   read -rs KB_NEW_MASTER_KEY; export KB_NEW_MASTER_KEY
   ```

4. Rotate, from `<template-folder>`, with the full path to the notes:

   ```
   cargo run -q -p kb-keys -- rotate <notes-folder>
   ```

   It prints `rewrapped <marker>` for each marker it changed.
5. Remove the key variables at once. PowerShell:

   ```
   Remove-Item Env:KB_OLD_MASTER_KEY, Env:KB_NEW_MASTER_KEY
   ```

   macOS and Linux: `unset KB_OLD_MASTER_KEY KB_NEW_MASTER_KEY`.
6. Compute the digest of the new key (point 5 above, with the new key).
7. Push the commit, then at once set `KB_MASTER_KEY` to the new key and
   `KB_MASTER_KEY_BACKUP_SHA256` to its digest. Between the push and the
   new key on the server, encrypted reads fail with "the master key does not
   open this folder's key", and while the two secrets disagree, encrypted
   writes are refused. Keep that window short.
8. Keep the old key until a later run rewraps nothing: pull, set both
   variables again (point 3), run `rotate`, and read `already on the new
   key` for every marker and no `rewrapped` line. Remove the variables.
   Only then delete the old key.

Rotation does not protect against a leaked old key: git history keeps the
old wrapped keys, so the old key and a copy of the repository still open
every note.

### What encryption does not protect

File names, note lengths and the time of each change stay visible. Anyone
who holds your GitHub account or your Cloudflare account can still read the
notes through the server, or get the key. Text written before a folder was
listed stays readable in history.

## 13. Logs, the cron sweep and limits

### Logs

The Worker writes one line per request: method, path, status, time and the
number of outbound requests. It never writes a query string, a note, a token
or a secret.

Cloudflare's own Workers Logs would keep every request's URL. Its page says
the invocation log shows "the request method and the request URL" and that
new Workers have observability on by default, but does not say whether the
query string is part of the URL
(https://developers.cloudflare.com/workers/observability/logs/workers-logs/,
read 3 December 2026). Authorization codes and states travel in the query
string, so `wrangler.toml` sets `[observability] enabled = false`. Do not turn
it on.

`wrangler tail` prints one JSON object per request, with the request under
`event.request` and a `url` field
(https://developers.cloudflare.com/workers/observability/logs/real-time-logs/,
read 3 December 2026). That page does not say whether the URL carries the
query string. Treat it as if it does. Do not run `wrangler tail` while you
connect, and do not share its output.

### The hourly sweep

Once an hour, at minute 17 UTC, a cron trigger deletes expired sign ins,
codes, tokens and failure records from the login store. The same run then
brings the search index up to date (step 8, The search index), or does
nothing when the search bindings are not set. Nothing else runs on a schedule.

The free plan allows 5 cron triggers per account
(https://developers.cloudflare.com/workers/platform/limits/, read 3 December
2026). If the account has none left, the deploy fails on the trigger. Then
either delete a cron trigger of another Worker, or move to a paid plan. As a
last resort, remove the `[triggers]` block from `wrangler.toml` and deploy:
the server works, but expired records stay in the login store, and the search
index changes only by the writes that go through the server, until you
restore the trigger. Cloudflare's cron page says cron runs on UTC and does
not state what happens at the limit
(https://developers.cloudflare.com/workers/configuration/cron-triggers/, read
3 December 2026), so the failure text above is the expected case, not a
quoted one.

### Size limits of notes and routers

Version 0.2 keeps notes small. The file `.kb/limits.toml` in the notes
repository sets six limits, in bytes of plain text:

| Key | Default | What it does |
| --- | --- | --- |
| `note_warn_bytes` | 16384 | Check 10 warns on a note above this. |
| `note_max_bytes` | 32768 | The write tools refuse a note above this, unless the write makes it smaller. |
| `root_router_max_bytes` | 8192 | The root `README.md`. Above it check 10 fails and the write tools refuse. |
| `area_router_max_bytes` | 16384 | `projects/README.md` and `users/<login>/README.md`. The same. |
| `log_warn_bytes` | 65536 | Check 9 warns on a log (a file under `logs/`) above this. |
| `log_max_bytes` | 131072 | `kb_append` refuses a log above this. Logs are not held to the note limits. |

The file starts with `version = 1`. Each of the first five keys appears
once, in digits only, each value from 1 to 16777216, and each warn limit is
not above its max. The two log keys may be left out; then they take their
defaults, so a file written by version 0.2 before them still works. When the file is missing, the defaults hold. When it is there and
wrong, the server refuses every write that changes a size, and check 10
fails: it never falls back to the defaults. Edit it in git, with an editor set
to LF, then run the checks (step 14). The server reads it at every write, so
a change needs no deploy.

When a write is refused for size, the message says to split the note.
docs/TIDYING.md says how, and the monthly pass that stops it from happening.

### Request budget

The free plan allows 50 outbound requests per invocation (limits page above).
The server keeps each tool call under two thirds of that, 33. Measured cold,
with GitHub simulated: `kb_status` 2, `kb_router` 13, `kb_read` 12,
`kb_outline` 12, `kb_append` 23, `kb_edit` 23, `kb_replace_section` 23,
`kb_write` 22, `kb_move` 23, `kb_propose` 23, `kb_history` 10, `kb_find` 13 on a
small area (22 on an own area of a few folders; on the paid plan 11 to 12,
the archive being 2 of them). With the search bindings two tools may pass
33 but not 50. Measured on the simulated GitHub with the dearest bases their
limits allow, with 3 index calls (the state, the embedding, the query) and 2
login reads counted in: `kb_search` at most 42, because it reads at most 30
folders and notes; `kb_related` 34 by meaning, 32 by shared words, and 46
when the words are refused because the notes are too many.
Each write adds about 9 for its re-embed, and `kb_move` about 16 for its two
paths, so a move may reach about 39, inside 50 but above 33. The sign in
callback adds 2 requests to GitHub and 5 for the identity map. A deep folder
tree costs more reads. A Worker size limit of 64 MiB applies to the free
plan, and the built Worker is well inside it.

## 14. The checks on the notes repository

Eleven checks look after the notes. They run in CI on every push, and you can
run them by hand.

| Check | Fails the push? | What it looks for |
| --- | --- | --- |
| 1 | Yes for a missing path, warns for archive/ and for a missing path in plain text | Every path in a router exists, and none points into archive/ |
| 2 | Warns | Every note under projects/ and users/ is named in a router |
| 3 | Warns | The `updated` date is not older than the file's last commit |
| 4 | Warns | Frontmatter holds only `title` and `updated` |
| 5 | Warns | No shared note links into someone's `personal/` folder |
| 6 | Yes | No secrets (tokens, keys, passwords) in notes |
| 7 | Warns | No phone, identity or bank numbers outside folders marked sensitive |
| 8 | Warns | No text aimed at instructing the assistant inside notes |
| 9 | Warns | Log files follow the layout under `logs/`, and names follow the conventions |
| 10 | Yes for a router or `.kb/limits.toml`, warns for a note | Sizes of notes and routers, with the limits in `.kb/limits.toml` |
| 11 | Warns | Two files under `people/` or `orgs/` share an alias, or a router names one that has no file |

Details are in `checks/README.md`.

A proposals file (`users/<your-folder>/proposals/YYYY-MM.md`) is not a note.
Check 2 does not ask a router to name it, and check 9 warns when its name
is wrong or when it grows above the log warn limit.

Notes in `people/` and `orgs/` may hold phone numbers. Check 7 warns on them unless a `.sensitive` marker covers the folder. It does not look for email addresses.

Turn them on in the notes repository: copy `checks/notes-ci.yml` from the
template into the notes repository as
`.github/workflows/notes-checks.yml`. In its install step set
`TEMPLATE_REPOSITORY` to the template repository address, which is the
address you cloned from in step 1, and `TEMPLATE_REVISION` to the full commit
sha of the release you use. Get the sha from your template clone:

```
git -C <template-folder> rev-parse HEAD
```

It prints 40 characters. Commit and push. Check: the Actions tab of the notes repository shows a green run.

By hand, from `<template-folder>`, with Rust installed:

```
cargo run -p kb-checks -- <notes-folder> --report report.txt
```

Exit code 0 means no check that fails the push has a finding.

## 15. Move an existing flat base in

If you already have notes in one flat folder (a base in the old shape, with
`profile.md`, `preferences.md`, `about-me.md`, `stack.md` and `personal/` at
the root), `kb-migrate` moves them into `users/<your-folder>/` and writes the
identity map and the schema file.

Work on a clean git clone, with nothing uncommitted. First a dry run, from
`<template-folder>`:

```
cargo run -p kb-migrate -- <notes-folder> --login <your-folder> --provider github --id <your-numeric-id> --dry-run
```

A flat base needs two runs, with a commit between them. The first run moves
the files and takes the base from schema version 0 to 1. The second adds
`.kb/limits.toml` and takes it from version 1 to 2. The second run refuses a
folder with uncommitted changes, so the commit cannot wait.

1. Run the command above without `--dry-run`. It never commits. It prints
   what it moved, then the lines it found in your notes that still name an
   old path, with file and line number, then that a second run is needed. It
   does not find a path with a space in its name in plain text or backticks:
   search for those by hand.
2. Fix the lines it listed. It does not change them for you. For example,
   `stack.md` becomes `users/<your-folder>/stack.md`. Keep the list: the
   second run does not print it again.
3. Review with `git status`, then commit.
4. Run it again. It needs no login options now:

   ```
   cargo run -p kb-migrate -- <notes-folder>
   ```

5. Review with `git status`, run the checks (step 14), then commit and push.

It refuses, and says why, when the folder is not clean, the
target already exists, or a file to move is a link. It does not lowercase
names: a note or person folder with capital letters must be renamed by hand.
Notes you bring in by hand must follow the conventions: lowercase ASCII path
names, two frontmatter fields (`title`, `updated`), three files per project,
and a section `## Now` at the top of each note, with history in the month
log of the project (`projects/<slug>/log/YYYY-MM.md`).

Two more things to look at in notes from an old base:

- Your rules. In `users/<your-folder>/preferences.md` the section with the
  rules that must never be broken has to be headed `## Absolute rules`. Every
  tool but `kb_router` and `kb_status` sends that section, up to 1000 bytes.
  Without the heading the server sends the first section of level 2 in its
  place, whatever it holds, and only up to 300 bytes. With no section of level
  2 it sends the text after the title, up to the same 300 bytes. A section
  with the heading and no text sends nothing.
- Large notes. A note above `note_max_bytes` refuses every `kb_append`, and
  every other write that does not make it smaller. The limit is set in
  `.kb/limits.toml`, which the second run creates, and is 32768 bytes by
  default. Check 10 warns above `note_warn_bytes`, 16384 bytes by default.
  Split a large note, or raise the limit in that file.

## 16. Troubleshooting

The server's answers are fixed texts. They never echo what you sent.

| You see | It means | What to do |
| --- | --- | --- |
| The server is not configured: the setting X is missing | A required setting is missing or empty | Set X (step 8) |
| The server is not configured: the setting ALLOWED_ACCOUNTS names no account | You removed the only account from the list, so the server serves no one | Put an account back (step 8, Change one secret later) |
| The setting X must be https (or "must hold permanent account ids") | A value has the wrong shape | Fix X. `ALLOWED_ACCOUNTS` takes `github:<number>`, never a login |
| The setting X is a local only switch | A test switch was set on a real deploy | Remove it |
| The deploy names a missing secret that is in the secrets file | The first deploy did not count secrets sent with it (not verified either way) | Delete nothing. Open an ordinary issue on the template repository with the exact message, never with a secret |
| This account is not on the allowed list of this server | The GitHub id is not in `ALLOWED_ACCOUNTS` | Check the number from step 3 |
| The identity map gives this account no folder | `.kb/identities.toml` has no entry for the id | Add it and push, then connect again |
| Sign in stopped: the notes repository has no identity map | The file is missing at the head | Create `.kb/identities.toml` |
| Sign in stopped: the identity map is not usable | The file has a wrong shape, a duplicate or a wrong version | Compare with step 3 |
| Sign in stopped: the notes repository settings are not usable (or 503 "The notes repository settings are not usable" from /mcp) | `COMMIT_AUTHOR_NAME` or `COMMIT_AUTHOR_EMAIL` is malformed, or `NOTES_TOKEN` holds spaces or other invisible characters | The name is 1 to 100 characters with no `<` or `>`. The email is one address with one `@`, no spaces. Copy the token again |
| This sign in did not start in this browser | The sign in cookie is missing | Start again from the assistant, in the same browser |
| This sign in is unknown or has expired | It took over ten minutes, or it was used already | Start again from the assistant |
| The form was sent from another site | The consent form came from a different origin | Start again from the assistant |
| Cannot connect: GitHub sign in failed | GitHub refused or did not answer | Try again. Check the client id and secret |
| 401 from /mcp | No token, or the grant was revoked | Connect again |
| 503 from /mcp | The store or the notes repository could not be reached | Try again. Check `kb_status` |
| GitHub refused the repository credential | The token expired or was deleted | Make a new one (step 5) |
| GitHub refused access to the repository | The token lacks Contents access, or the repository name is wrong | Check step 5 and `NOTES_REPOSITORY` |
| The repository or branch was not found, or the credential cannot see it | Wrong name or branch, or the token is not on that repository | Check `NOTES_REPOSITORY` and `NOTES_BRANCH` |
| The GitHub rate limit was reached | Too many requests | Wait and try again |
| the branch moved since it was read | Someone committed at the same moment | Read the file again, then write again |
| path refused: ... | A write path breaks the rules (lowercase ASCII, ends in .md, no dot folder) | Use a plain path. Only `README.md` and `skills/<name>/SKILL.md` may have capitals |
| this path cannot be changed through the server: rules/ and other people's folders under users/ are changed in git | Writes refuse `rules/` and other people's folders | Edit those in git |
| the organization rules cannot be read, so writes are refused | `rules/org.md` is a link or could not be read | Fix the file. Reads still work |
| the passage was found 0 times (or more than once) | `kb_edit` needs exactly one match | Use a longer passage |
| search by meaning is not configured on this server; ... | The deployed `wrangler.toml` has no `AI` and `VECTORIZE` bindings | Step 8, The search index. Or use `kb_find`, which needs nothing |
| the search index is not built yet; the scheduled sync builds it; ... | The first hourly run has not saved its state | Wait for the next run at minute 17. A large base fills over several runs (step 8, The search index) |
| search by meaning is unavailable: the free allowance of the embedding service or the vector index is used up or rate limited for now; ... | A free allowance of Workers AI or Vectorize ran out, or a rate limit was hit | Wait (Workers AI renews at 00:00 UTC), or use `kb_find` and `kb_outline`. Writes still land |
| the target must be a note path you may write, outside archive/, logs/ and proposals folders | `kb_propose` was given a target that a write tool would refuse | Name a note in your own folder, `projects/` or the root |
| stated must be a day as YYYY-MM-DD, not after today, and the server must know today | `kb_propose` got a bad or future day | Give the day the person said it, in the form YYYY-MM-DD |
| files under users/<login>/proposals/ are written only by kb_propose; kb_edit may change one status line | A write tool other than `kb_propose` touched a proposals file | Use `kb_propose` to add one. To mark one, `kb_edit` changes only its status line |
| the range holds 200 commits or more, more than one answer can read; ... | The path and dates cover too many commits | Use a later `since`, an earlier `until`, or a deeper path |
| the destination exists / is a folder | `kb_move` or `kb_write` onto something that exists | Choose another path |
| The server is not configured: the setting KB_MASTER_KEY is missing while KB_ENCRYPTED_FOLDERS lists folders | A folder is listed but the master key is not set | Set `KB_MASTER_KEY` (step 12) |
| The server is not configured: the setting KB_MASTER_KEY is not a master key: kbmk1_ followed by 43 base64url characters | The key was cut or has extra text | Set it again from the password manager |
| The server is not configured: the setting KB_ENCRYPTED_FOLDERS ... | The list breaks a rule of step 12 (the text names which) | Fix the list |
| The server is not configured: the setting KB_MASTER_KEY_BACKUP_SHA256 must be 64 lowercase hex digits | The digest was cut or changed | Set it again from the `digest` output |
| Encryption is not available on this server (503) | The platform's cipher failed while the server set up the master key | Try again. If it stays, open an ordinary issue with the exact message, never with a secret |
| writes into an encrypted folder are refused until the owner confirms a backup of the master key: ... | `KB_MASTER_KEY_BACKUP_SHA256` is not set | Step 12, point 5 and 6 |
| writes into an encrypted folder are refused: KB_MASTER_KEY_BACKUP_SHA256 is not the SHA-256 of the master key in use; ... | The digest is of another key, for example after a rotation | Compute the digest of the key in use from your password manager and set it |
| the master key does not open this folder's key: it was wrapped by another master key | The server holds another master key than the markers, for example between a rotation push and the secret change | Set the key the markers were wrapped with (step 12, rotation) |
| the file is encrypted with a key that no folder on its path holds; ... | The file was moved or its marker changed outside the server | Move it back, or restore the marker from history |
| the file cannot be decrypted at this path; ... | The file was moved or changed outside the server | Restore it from history at its old path |
| a .sensitive marker on this path holds text this server does not read; ... | A marker was edited by hand | Restore the marker from history (step 12) |
| a .sensitive marker is changed in git, not through the server | A tool call tried to write a marker | Change markers in git only |
| a file in an encrypted folder cannot be moved to a folder that is not encrypted | `kb_move` out of an encrypted folder | Keep it inside, or move it in git knowing it stays encrypted |
| this folder is listed in KB_ENCRYPTED_FOLDERS but its .sensitive marker is missing; ... | The marker was never committed, or was deleted | Commit the empty marker, or restore it from history (step 12) |
| this folder's .sensitive marker holds an encryption key but the folder is not listed in KB_ENCRYPTED_FOLDERS; ... | The list lost the folder, for example a variable dropped by a deploy | Set `KB_ENCRYPTED_FOLDERS` again as a secret |
| this encrypted folder's .sensitive marker is empty but encrypted files already sit below it, ... | The marker was emptied in git | Restore the marker's key from history (step 12) |
| this encrypted folder's .sensitive marker is empty and the folder holds more files than the server checks ... | The folder already holds many files before its first key | Make the first encrypted write in a folder with few files, or move files out in git first |
| kb-keys: the notes folder has changes that are not committed ... / ... behind its upstream branch ... / ... has no upstream branch ... | `rotate` checks the clone first. Nothing was changed | Commit or remove the changes, or `git pull`, then run again |

If a tool call is refused with only a short list of rules and an error, the
error is the answer. Fix the cause and try again.

## 17. Update the server

### From version 0.1 to 0.2

Nothing new has to be set up: no new secret, no new required setting. The
optional `KB_FIND_PLAN` is in step 8. What changed:

- The notes base gets schema version 2 and a file `.kb/limits.toml` (step
  13). The migration below adds both.
- New tools: `kb_outline`, `kb_replace_section`, `kb_find`. `kb_read` takes
  a `section`, and `kb_router` takes an `area`. Without an area it answers as
  before.
- `kb_append` refuses the section `## Now` and points to
  `kb_replace_section`.
- The write tools refuse a result above the size limit.
- Run logs live under `logs/<name>/YYYY-MM.md`.
- Checks 9 and 10 are new, and check 2 also warns on a dated or long router
  line.

A server at 0.2 works on a base at schema version 1, because a missing
`.kb/limits.toml` means the defaults. Migrate when you want the file and the
checks to match. On a clean clone of the notes, from `<template-folder>`:

```
cargo run -p kb-migrate -- <notes-folder> --dry-run
```

It prints what it would do: `would create .kb/limits.toml` with the defaults
and an update of `.kb/schema.toml`. The tool words the schema line as
"create", but the file already exists: the run updates it to `version = 2`.
Nothing else changes. Then run it again without `--dry-run`. It never commits. Review with `git status`, run
the checks (step 14), then commit and push. It refuses, and says why, when
the folder is not clean, when `.kb/limits.toml` already exists, when the
schema is not version 1, or when `.kb` is a link. A base at version 0 (flat)
needs step 15 first: that run takes it to version 1, and then this one to
version 2.

Optional: to try the migration first, copy the notes folder to a throwaway
place, set `.kb/schema.toml` there to `version = 1` and remove
`.kb/limits.toml`, then run the commands above on that copy.

Existing notes need no change. Notes written before 0.2 may have no section
`## Now`. Add one to each large note at the first monthly tidy
(docs/TIDYING.md).

### From version 0.2 to 0.3

No new secret and no new required setting. A server at 0.3 works on a notes
base at schema version 2, so there is no migration. What changed:

- New tools: `kb_search`, `kb_related`, `kb_history` and `kb_propose`.
- Only `kb_router` returns your rules whole. Every other tool returns the
  short block of absolute rules, from the section `## Absolute rules` of
  `users/<your-folder>/preferences.md`, up to 1000 bytes. The success key
  `rules` is gone from those tools. Check that your `preferences.md` has
  that section, and put the rule broken most often on its last line.
- Search by meaning needs two bindings, which your edited `wrangler.toml`
  does not have. Without them the server works as 0.2 and `kb_search` says
  that search is not configured. To turn search on: copy the block between
  `# BEGIN search bindings` and `# END search bindings` from the new
  `wrangler.toml` into yours, and `KB_SEARCH_REBUILD = ""` into `[vars]`.
  Log in, create the index once, then deploy:

  ```
  npx.cmd wrangler vectorize create kb-search --dimensions=1024 --metric=cosine
  ```

  The deploy fails while the index does not exist. The index then fills
  itself within a few hourly runs (step 8, The search index).
- Proposals live in `users/<your-folder>/proposals/`. People and
  organisations are optional folders, `people/` and `orgs/`.
- Check 11 is new, and check 2 and check 9 treat proposals files in a new way.
  In your notes repository, set `TEMPLATE_REVISION` in
  `.github/workflows/notes-checks.yml` to the full commit sha of the new
  release (step 14). With the old checks, a proposals file warns in check 2.
- The skill in `skill/kb-notes` changed, and so did the example
  `preferences.md`, which now has a section `## Closing a piece of work`.
  Copy that section into your own `preferences.md` if you want it, and load
  the new skill.

Update the Worker as in the next part, and copy the search block by hand as
step 4 there says.

### The Worker

Never extract a release over `<worker-folder>`: that would overwrite your
edited `wrangler.toml`.

1. Download the newer release and check its checksum (step 8, path A).
2. Read its CHANGELOG entry. A release that changes the structure of the
   notes ships a migration: run it with `kb-migrate` on a clean clone
   (step 15) before you deploy.
3. Extract it into a new empty folder, `<new-release>`, not into
   `<worker-folder>`.
4. Compare `<new-release>/wrangler.toml` with your edited one. Copy any new
   setting into yours by hand. Keep your own values.
5. Replace only the built Worker and the Wrangler pin. PowerShell:

   ```
   Remove-Item -Recurse -Force <worker-folder>\build
   Copy-Item -Recurse <new-release>\build <worker-folder>\build
   Copy-Item <new-release>\package.json, <new-release>\package-lock.json <worker-folder>\
   ```

   macOS and Linux:

   ```
   rm -rf <worker-folder>/build
   cp -R <new-release>/build <worker-folder>/build
   cp <new-release>/package.json <new-release>/package-lock.json <worker-folder>/
   ```

6. In `<worker-folder>`: `npm ci`, then `npx.cmd wrangler deploy` (or
   `npx wrangler deploy`). Secrets stay.

From source (path B), pull the template, build again in the same way, and
run `npm ci` and the deploy. Your edited `wrangler.toml` is a change in your
clone: `git pull` keeps it, or asks you to resolve it by hand.
