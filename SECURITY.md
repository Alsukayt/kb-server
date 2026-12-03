# Security policy

## Report a flaw privately

Use GitHub's private vulnerability reporting. On the repository page open the
Security tab, choose Report a vulnerability, and fill in the form. Only the
maintainers see it. Do not open a public issue for a flaw, and never put a
secret, a token or real note content in a report. Show the steps with
invented data.

This works only when the maintainers have turned private reporting on for the
repository (GitHub documents it at
https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability,
read 3 December 2026). If the Report a vulnerability button is missing,
open an ordinary issue that says only that you need a private channel, with
no details.

## Supported versions

Only the newest release is supported. Before 1.0.0, a fix may require a new
minor version.

## What the template protects

The template is a server in front of a private notes repository. It tries to
make sure that only people on the allowed list, signed in through GitHub, can
read or change notes, and that a change cannot land in the wrong place.

- No mode without login. The server refuses to serve without its login
  settings.
- Login follows the MCP specification of 28 July 2026. PKCE advertises S256
  only. A consent page names the app and its return address and asks for read
  or write. The state is bound to the browser by a cookie. Dynamic client
  registration is off by default.
- The allowed list holds permanent account ids, never login names, and is
  checked when a grant is issued. A revoke command deletes a grant.
- A grant has one scope. A read grant is never shown the write tools.
- The repository credential is a fine grained token for the notes repository
  only, with an expiry date.
- The write tools refuse `rules/`, other people's folders under `users/`,
  `archive/` (except renames), a stale `expect_sha`, an ambiguous edit, a
  shrinking rewrite and a path outside the path rules. Reads refuse another
  person's `personal/` folder.
- Logs hold no note content, token or query string.
- Unknown paths answer 404.

The threats it does not stop: someone who holds your GitHub account or your
Cloudflare account, a leaked repository token (it can reach the notes
repository), and a model that follows a planted instruction in a note. In a
version 1 base, "keep personal notes out of work answers" is a request to the
model, not a permission.

## Known limits

- A metadata document host name that resolves to a private address is not
  caught. The server refuses IP literals, `localhost` and names under
  private suffixes, but a Worker cannot resolve a name before fetching it.
- `POST /authorize` answers 400 "expired" when the login store fails, while
  `GET /callback` answers 503. Nothing leaks either way. The person starts
  again from the app.
- Anyone can create pending sign in entries (a request to `/authorize`) and
  failure records (a metadata document fetch that fails). They are bounded by
  the account's request quota and removed by the hourly sweep.
- A nameless cookie (a `Set-Cookie` of `=__Host-...` with a Domain) can still
  plant a `__Host-` named cookie on browsers that lack the RFC 6265bis fix for
  nameless cookies. The consent step and the one time use of a sign in limit
  what that can do.
- The client name in a commit message is the client's own claim.
- `kb_read` with `at` reads any commit GitHub serves. See CHANGELOG.md.
- Encryption: file names, note lengths and the time of each change stay
  visible for encrypted notes. Someone who can write to the repository can
  delete a marker file, and the server then writes new notes of that folder in
  plain text unless the platform setting that lists encrypted folders names it
  (see docs/SETUP.md). Rotation does not protect against a leaked old master
  key, because history keeps the old wrapped data keys. Text written before a
  folder was encrypted stays in history. Key bytes are not wiped from memory
  after use.
- The narrow branch reset race in the GitHub adapter (CHANGELOG.md).
- The `wrangler tail` output may carry full request URLs with query strings.
  Do not share it.
