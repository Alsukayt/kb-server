# Setup

This guide takes you from nothing to a working connector: a private notes
repository on GitHub, a server on Cloudflare Workers that sits in front of
it, and an assistant that reads and writes your notes through that server.

Every step says how to check that it worked. Do the steps in order. A short
Arabic guide is in SETUP.ar.md.

Words in angle brackets, such as `<your-github-login>`, are values you fill
in. Never paste a secret into a file or into a command line. Where a secret
is needed, this guide puts it in the clipboard first and sends it from there.

Facts taken from other companies' pages carry the page and the day it was
read (3 December 2026). Pages change. If a step does not match what you see,
trust the page and report it under Troubleshooting.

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
- Git.
- Windows 11, macOS or Linux. Commands are given for PowerShell on Windows
  and for a POSIX shell on macOS and Linux.
- Rust only if you build the server yourself (path B in step 8).

Check: `node --version` and `git --version` print a version.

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

The notes live in their own private repository. It is not this repository.

1. On GitHub choose New repository. Name it for example `notes`. Choose
   Private. Do not add a README.
2. Clone it:

   ```
   git clone https://github.com/<your-github-login>/notes.git
   ```

3. Copy the content of the `example-notes` folder of the template into it.
   Include the hidden `.kb` folder. Do not copy any `.git` folder.

   PowerShell, from the folder that holds both clones:

   ```
   Copy-Item -Recurse -Force template\example-notes\* notes\
   Copy-Item -Recurse -Force template\example-notes\.kb notes\
   ```

   macOS or Linux:

   ```
   cp -R template/example-notes/. notes/
   ```

4. Rename the person folder `users/sample-user` to `users/<your-folder>`.
   The folder name is one lowercase word made of a to z, 0 to 9, hyphen or
   underscore. It can be your login in lowercase. Use the same name below.
   Inside that folder, change the paths in `README.md` to the new name.
5. Open `users/<your-folder>/profile.md` and the other personal files and
   replace the invented text with your own, or empty them. Every example note
   is invented.
6. Delete the invented projects and glossary if you do not want them, and
   remove their lines from the routers (`README.md`, `projects/README.md`).

### Keep private notes in personal/ from the first commit

Put anything private in `users/<your-folder>/personal/` from the first
commit. The server hides another person's `personal/` folder, but git keeps
history. A note you move into `personal/` later stays readable in its older
commits, and the tool that reads a file at an older commit can still reach
it. A note that was private from the start never has that problem.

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

The file `.kb/schema.toml` holds `version = 1`. Leave it as it is.

Check: from a clone of the template, run the checks on the notes folder
(step 14). Or commit and look at step 14 on GitHub.

### Commit and push

```
git add -A
git commit -m "First notes"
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
7. Generate token and copy it. GitHub shows it once.

Source: https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens
(read 3 December 2026).

Keep the token in your clipboard for step 8, or in a password manager.

### Rotate the token

GitHub's page describes no regenerate button. To rotate: make a new token
with the same settings, set it with `npx wrangler secret put NOTES_TOKEN`
(step 8), check `kb_status` (step 10), then delete the old token on the
Fine-grained tokens page.

## 6. Register the GitHub OAuth app

GitHub confirms who signs in. The server is an OAuth client of GitHub, which
you register by hand.

You need the server's address first. It has the form
`https://kb-template.<your-workers-subdomain>.workers.dev`. The subdomain is
shown in the Cloudflare dashboard under Workers and Pages. If your account
has none yet, Cloudflare asks you to choose one. The Worker name is `kb-template`, set
in `wrangler.toml`. Write the full address down as `<base-url>`. It has no
path and no trailing slash.

1. GitHub, Settings, Developer settings, OAuth apps, New OAuth App.
2. Application name: anything, for example `Notes server`.
3. Homepage URL: `<base-url>`.
4. Authorization callback URL: `<base-url>/callback`.
5. Register application. Then choose Generate a new client secret.
6. Copy the Client ID. Copy the client secret into your clipboard when you
   need it in step 8.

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
someone already signed in, revoke the grant (step 11).

## 8. Deploy the server

Two paths. Path A uses a built Worker from a release and needs no Rust. Path
B builds the Worker from source.

### Path A: from a release

1. Open the Releases page of the template repository and download the file
   `kb-template-worker-<version>.tar.gz` and its checksum file.
2. Check the checksum. macOS or Linux:

   ```
   sha256sum -c kb-template-worker-<version>.tar.gz.sha256
   ```

   macOS without `sha256sum`: `shasum -a 256 -c kb-template-worker-<version>.tar.gz.sha256`.
   PowerShell:

   ```
   (Get-FileHash kb-template-worker-<version>.tar.gz -Algorithm SHA256).Hash.ToLower()
   Get-Content kb-template-worker-<version>.tar.gz.sha256
   ```

   The two values must be equal. If not, stop and report it (SECURITY.md).
3. Extract it into an empty folder and open a shell there:

   ```
   mkdir worker-release
   tar -xzf kb-template-worker-<version>.tar.gz -C worker-release
   cd worker-release
   ```

   The folder now holds `wrangler.toml` and `build/worker/`.

### Path B: from source

You need Rust. Install rustup from https://rustup.rs, then, inside a clone of
the template, rustup reads `rust-toolchain.toml` and installs the pinned
toolchain and the `wasm32-unknown-unknown` target on first use.

Linux and macOS:

```
cargo install worker-build
cd src/adapters/platform/cloudflare/worker
worker-build --release
```

Windows (worker-build does not install on every Windows machine, so the
repository has its own script). From the root of the clone:

```
powershell -ExecutionPolicy Bypass -File scripts/build-worker.ps1
cd src\adapters\platform\cloudflare\worker
```

The flag lets the script run for this one command when your machine blocks
scripts.

Check: the file `build/worker/shim.mjs` exists in the worker folder. The rest
of this guide runs in that folder.

### Log in to Cloudflare

```
npx wrangler login
```

A browser page asks you to allow Wrangler. Check: `npx wrangler whoami` shows
your account.

### Settings that are not secret

Open `wrangler.toml` and set, inside `[vars]`:

```
COMMIT_AUTHOR_NAME = "<your-github-login>"
COMMIT_AUTHOR_EMAIL = "<id>+<your-github-login>@users.noreply.github.com"
NOTES_BRANCH = "main"
```

Leave `DYNAMIC_REGISTRATION` empty. Leave `[observability]` as it is
(`enabled = false`, see step 13).

### Set every required secret

Six settings are required. The deploy fails, naming the missing one, when
any is not set. All six are set as secrets:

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

Never type or paste a secret into the command. Copy the value to the
clipboard, run one command, then clear the clipboard.

PowerShell, one secret at a time (copy the value first):

```
(Get-Clipboard).Trim() | npx wrangler secret put NOTES_TOKEN
Set-Clipboard -Value ' '
```

macOS:

```
pbpaste | npx wrangler secret put NOTES_TOKEN
printf '' | pbcopy
```

Linux with xclip (use `wl-paste` and `wl-copy` on Wayland):

```
xclip -selection clipboard -o | npx wrangler secret put NOTES_TOKEN
printf '' | xclip -selection clipboard
```

Repeat for each of the six names. Wrangler accepts a piped value: "The put
command can also receive piped input"
(https://developers.cloudflare.com/workers/wrangler/commands/workers/, read
3 December 2026).

Not verified: whether `wrangler secret put` works for a Worker that has
never been deployed. If it asks whether to create the Worker, answer yes. If
it refuses, see Troubleshooting.

### Deploy

```
npx wrangler deploy
```

Check: the output ends with the Worker's address and says the cron trigger
`17 * * * *` is set. If the deploy names a missing secret, set it and deploy
again. If it complains about the cron trigger, see step 13.

## 9. Check the server

Open `<base-url>/.well-known/oauth-protected-resource` in a browser. It
shows a small JSON text naming `<base-url>/mcp`. Any path the server does not
know answers 404.

If instead you see "The server is not configured" and a setting name, that
setting is missing or malformed. Set it again with the commands above.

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
its length (never its value), and the head commit. Then ask a question about
your notes, for example "What is in my preferences?". The assistant should
call `kb_router` first, and answer from the notes. If it does not call
`kb_router` first, tell it to start with `kb_router`.

## 11. Revoke a grant

The allowed list is checked when a grant is issued, not on every request, so
removing a name does not cut a token already issued. To cut one, delete the
grant. The revoke route is closed (answers 404) until you set its key.

1. Make a key. PowerShell:

   ```
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\revoke-grant.ps1 -NewKey
   ```

   This puts the key in your clipboard and prints only its SHA-256. The
   digest is not secret. Run `npx wrangler secret put REVOKE_KEY_SHA256` and
   type the printed digest at the prompt. Keep the key in the clipboard for
   the next command. macOS and Linux:

   ```
   bash scripts/revoke-grant.sh new-key
   ```

   It prints the key and its SHA-256. Put the key in a password manager, then
   run `npx wrangler secret put REVOKE_KEY_SHA256` and type the digest.2. List, then revoke. PowerShell, with the key in the clipboard:

   ```
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\revoke-grant.ps1 -Base <base-url> -Account github:<id> -List
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\revoke-grant.ps1 -Base <base-url> -Account github:<id>
   ```

   macOS and Linux, with the key in the variable (read it from your
   password manager into the variable, not into the command line):

   ```
   KB_REVOKE_KEY=... bash scripts/revoke-grant.sh list <base-url> github:<id>
   KB_REVOKE_KEY=... bash scripts/revoke-grant.sh revoke <base-url> github:<id>
   ```

   The scripts print DONE or NOT DONE. They refuse a plain http address that
   is not on your own computer, so the key never travels in clear text.
3. Delete the secret again when you are done, so the route is closed:

   ```
   npx wrangler secret delete REVOKE_KEY_SHA256
   ```

   Also remove the revoke key from your clipboard and password manager.

Also remove the person from `ALLOWED_ACCOUNTS`, or they can sign in again.

## 12. Optional: encrypt a folder

This section is marked for review. It follows the design being built and may
change before the first release. Read it, then decide whether you need it.
Encrypt little. Encrypted notes cannot be read by local editors, by a direct
repository connector or by the checks, and their history shows no readable
change.

How it works. A folder you list is stored encrypted: each file is sealed
with AES-256-GCM using a data key for that folder. The data key is wrapped by
a master key that you keep in Cloudflare's secret store. The server decrypts
when it reads and encrypts before it commits.

Encryption is opt in. It is off until you list folders in the platform
setting `KB_ENCRYPTED_FOLDERS`, a setting of the Worker kept outside the
repository. Nothing in the repository can turn it on.

1. Make a master key. From a clone of the template, with Rust installed:

   ```
   cargo run -p kb-keys -- new
   ```

   It prints a key that starts `kbmk1_`. Put it in your password manager now,
   before anything else.
2. Set the key as the secret `KB_MASTER_KEY`, from the clipboard as in step 8.
   The key is needed only when folders are listed.
3. Confirm the backup. Run `cargo run -p kb-keys -- digest`, paste the key
   from your password manager (not from the first output) and press end of
   input. Set the printed value as the secret
   `KB_MASTER_KEY_BACKUP_SHA256`. Until it is set, and matches, every write
   into an encrypted folder is refused. Reads and plain writes are not
   affected.
4. List the folders in `KB_ENCRYPTED_FOLDERS` and deploy.
5. Check: `kb_status` shows the master key set and the backup confirmed. Write
   a note into the folder and read it back.

If you lose the key, the encrypted notes are lost for good. No recovery
exists. Keep two copies of the key.

Rotation makes a new master key and rewraps the data keys. Files are not
re-encrypted. Run `kb-keys rotate <folder>` in a clone, with
`KB_OLD_MASTER_KEY` and `KB_NEW_MASTER_KEY` set from your password manager
into the shell (never typed on the command line), push, then set both
secrets `KB_MASTER_KEY` and `KB_MASTER_KEY_BACKUP_SHA256` for the new key.
Keep the old key until a rotate run after the switch rewraps nothing
("already on the new key" for every folder). Rotation does not protect
against a leaked old key: git history keeps the old wrapped keys, so the old
key and a copy of the repository still open every note.

What encryption does not protect: file names, note lengths and the time of
each change stay visible. Anyone who holds your GitHub account or your
Cloudflare account can still read the notes through the server, or get the
key. Text written before a folder was listed stays readable in history. Clear
the key variables from your shell and clipboard when you are done.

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
codes, tokens and failure records from the login store. Nothing else does.

The free plan allows 5 cron triggers per account
(https://developers.cloudflare.com/workers/platform/limits/, read 3 December
2026). If the account has none left, the deploy fails on the trigger. Then
either delete a cron trigger of another Worker, or move to a paid plan. As a
last resort, remove the `[triggers]` block from `wrangler.toml` and deploy:
the server works, but expired records stay in the login store until you
restore the trigger. Cloudflare's cron page says cron runs on UTC and does
not state what happens at the limit
(https://developers.cloudflare.com/workers/configuration/cron-triggers/, read
3 December 2026), so the failure text above is the expected case, not a
quoted one.

### Request budget

The free plan allows 50 outbound requests per invocation (limits page above).
The server keeps each tool call under two thirds of that, 33. Measured cold,
with GitHub simulated: `kb_status` 2, `kb_router` 13, `kb_read` 12,
`kb_append` 23, `kb_edit` 23, `kb_write` 22, `kb_move` 23. The sign in
callback adds 2 requests to GitHub and 5 for the identity map. A deep folder
tree costs more reads. A Worker size limit of 64 MiB applies to the free
plan, and the built Worker is well inside it.

## 14. The checks on the notes repository

Eight checks look after the notes. They run in CI on every push, and you can
run them by hand.

| Check | Fails the push? | What it looks for |
| --- | --- | --- |
| 1 | Yes for a missing path, warns for archive/ | Every path in a router exists, and none points into archive/ |
| 2 | Warns | Every note under projects/ and users/ is named in a router |
| 3 | Warns | The `updated` date is not older than the file's last commit |
| 4 | Warns | Frontmatter holds only `title` and `updated` |
| 5 | Warns | No shared note links into someone's `personal/` folder |
| 6 | Yes | No secrets (tokens, keys, passwords) in notes |
| 7 | Warns | No phone, identity or bank numbers outside folders marked sensitive |
| 8 | Warns | No text aimed at instructing the assistant inside notes |

Details are in `checks/README.md`.

Turn them on in the notes repository: copy `checks/notes-ci.yml` from the
template into the notes repository as
`.github/workflows/notes-checks.yml`. In its install step set
`TEMPLATE_REPOSITORY` to the template repository address and
`TEMPLATE_REVISION` to the full commit sha of the release you use. Commit
and push. Check: the Actions tab of the notes repository shows a green run.

By hand, from a clone of the template, with Rust installed:

```
cargo run -p kb-checks -- <path to your notes clone> --report report.txt
```

Exit code 0 means no check that fails the push has a finding.

## 15. Move an existing flat base in

If you already have notes in one flat folder (a base in the old shape, with
`profile.md`, `preferences.md`, `about-me.md`, `stack.md` and `personal/` at
the root), `kb-migrate` moves them into `users/<your-folder>/` and writes the
identity map and the schema file.

Work on a clean git clone, with nothing uncommitted. First a dry run:

```
cargo run -p kb-migrate -- <path to your notes clone> --login <your-folder> --provider github --id <your-numeric-id> --dry-run
```

Then without `--dry-run`. It never commits. Review with `git status`, then
commit and push. It refuses, and says why, when the folder is not clean, the
target already exists, or a file to move is a link. It does not lowercase
names: a note or person folder with capital letters must be renamed by hand.
Notes you bring in by hand must follow the conventions: lowercase ASCII path
names, two frontmatter fields (`title`, `updated`), three files per project.

## 16. Troubleshooting

The server's answers are fixed texts. They never echo what you sent.

| You see | It means | What to do |
| --- | --- | --- |
| The server is not configured: the setting X is missing | A required setting is missing or empty | Set X (step 8) and deploy again |
| The setting X must be https (or "must hold permanent account ids") | A value has the wrong shape | Fix X. `ALLOWED_ACCOUNTS` takes `github:<number>`, never a login |
| The setting X is a local only switch | A test switch was set on a real deploy | Remove it |
| This account is not on the allowed list of this server | The GitHub id is not in `ALLOWED_ACCOUNTS` | Check the number from step 3 |
| The identity map gives this account no folder | `.kb/identities.toml` has no entry for the id | Add it and push, then connect again |
| Sign in stopped: the notes repository has no identity map | The file is missing at the head | Create `.kb/identities.toml` |
| Sign in stopped: the identity map is not usable | The file has a wrong shape, a duplicate or a wrong version | Compare with step 3 |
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
| path refused: ... | A write path breaks the rules (lowercase ASCII, ends in .md, no dot folder) | Use a plain path. Only `README.md` may have capitals |
| this path cannot be changed through the server | Writes refuse `rules/` and other people's folders | Edit those in git |
| the organization rules cannot be read, so writes are refused | `rules/org.md` is a link or could not be read | Fix the file. Reads still work |
| the passage was found 0 times (or more than once) | `kb_edit` needs exactly one match | Use a longer passage |
| the destination exists / is a folder | `kb_move` or `kb_write` onto something that exists | Choose another path |
| Write refused until the backup of the master key is confirmed | Step 12, point 3 is not done | Set `KB_MASTER_KEY_BACKUP_SHA256` |
| `wrangler secret put` says the Worker does not exist | The first deploy is not done yet | Not verified for this case. Open an ordinary issue on the template repository with the exact message (never with a secret) |

If a tool call is refused with only a short list of rules and an error, the
error is the answer. Fix the cause and try again.

## 17. Update the server

Download the newer release, check its checksum, read its CHANGELOG entry
(a release that changes the structure ships a migration, run it with
`kb-migrate` on a clean clone), extract it over your worker folder, keep your
edited `wrangler.toml`, and run `npx wrangler deploy`. Secrets stay.
