---
title: How this base works
updated: 2026-12-03
---
# How this base works

This is the shape of an example notes base. The folder a note sits in says
what it is, so no tags are needed.

## Layout

- README.md at the root is the root router.
- glossary.md holds shared terms.
- rules/ holds organization rules. It is empty for one person.
- skills/ holds skills for everyone.
- projects/<slug>/ holds overview.md, decisions.md and open-threads.md.
- users/<login>/ is one folder per person, with their own router, profile,
  preferences, about me, stack and a private folder.
- archive/ holds raw documents and retired notes. Open it only by name.
- docs/ holds notes about the system itself, like this one.
- .kb/ holds the identity map and the schema version. The tools cannot read
  or change it.

## Conventions

- Two frontmatter fields only: title and updated.
- Lowercase ASCII path names, with hyphens between words.
- Decisions keep their reason and the date they were stated.
- A router points and never holds facts. Each area has its own router. The
  server puts them together into one answer.
- A note that is no longer true is moved into archive/ and its router line
  is removed.
- Private notes go in the person's private folder from the first commit.
  Older commits stay readable, so a note moved there later is not hidden
  from history.

## Rules

The person's preferences note carries an Absolute rules section. The server
repeats those short rules on every error, and the whole file on every
success.

## Checks

kb-checks runs eight checks on this folder. It reports no failure and no
warning on the example. To run them on every push, copy the file
checks/notes-ci.yml of the template repository into your notes repository as
.github/workflows/notes-checks.yml, and set the two values it names. The
example does not carry its own copy, so the workflow has one source only.
