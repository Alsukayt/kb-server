---
title: How this base works
updated: 2026-12-15
---
# How this base works

This is the shape of an example notes base. The folder a note sits in says
what it is, so no tags are needed.

## Layout

- README.md at the root is the root router.
- glossary.md holds shared terms.
- rules/ holds organization rules. It is empty for one person.
- skills/ holds skills for everyone.
- projects/<slug>/ holds overview.md, decisions.md and open-threads.md, and
  a log/ folder with one file for each month, YYYY-MM.md.
- users/<login>/ is one folder per person, with their own router, profile,
  preferences, about me, stack and a private folder.
- users/<login>/proposals/YYYY-MM.md holds facts the assistant proposed with
  kb_propose, each with a status. They are not notes: no router names them.
  The owner accepts or rejects them at the monthly tidy.
- people/<slug>.md and orgs/<slug>.md describe one person or organisation
  each, with a Now section, an Aliases line and links. They are optional.
- archive/ holds raw documents and retired notes. Open it only by name.
- docs/ holds notes about the system itself, like this one.
- logs/<name>/YYYY-MM.md would hold run logs of agents and similar, one file
  for each month. They are not routed. Only kb_append changes them. This
  example has none.
- .kb/ holds the identity map, the schema version and the size limits. The
  tools cannot read or change it.

## Conventions

- Two frontmatter fields only: title and updated.
- Lowercase ASCII path names, with hyphens between words.
- Every note starts with a section Now: what is true today, in a few lines.
  It is replaced with kb_replace_section, never appended to.
- History goes to the month log beside the note, with kb_append. The
  current state does not wait under its own history.
- Decisions keep their reason and the date they were stated: one entry for
  each decision, with the decision, the reason and the source, short.
- A note stays under the size limits in .kb/limits.toml. A note that grows
  past the warn limit is split or tidied. See docs/TIDYING.md in the
  template.
- A router points and never holds facts. Each area has its own router. The
  server puts them together into one answer.
- A note that is no longer true is moved into archive/ and its router line
  is removed.
- Private notes go in the person's private folder from the first commit.
  Older commits stay readable, so a note moved there later is not hidden
  from history.

## Rules

The person's preferences note carries an Absolute rules section. kb_router
returns the whole file. Every other answer, success or error, carries only
that section, in the owner's order, at most 1000 bytes for each rule file.
Only kb_status carries no rules. Put the rule broken most often on its last
line, because it is read last before a reply. A rule file with no such
section sends the first 300 bytes of its first section instead. An empty
section sends nothing.

## Closing a piece of work

Before an assistant says that work is done, it records what was decided and
done, updates open-threads.md of each project it touched, and writes these
now. The preferences note of the person says so in plain words. Nothing in
the server enforces it.

## Checks

kb-checks runs eleven checks on this folder. It reports no failure and no
warning on the example. To run them on every push, copy the file
checks/notes-ci.yml of the template repository into your notes repository as
.github/workflows/notes-checks.yml, and set the two values it names. The
example does not carry its own copy, so the workflow has one source only.
