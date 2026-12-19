# Tidying the notes

A note base grows. Every write adds text, and few writes remove any. After
some months a note holds its whole history, and one question loads all of
it. The server limits help (see ARCHITECTURE.md, size limits), but they only
stop growth. They do not tidy. Tidying is a monthly pass that a person and
an assistant do together. It is a procedure, not server code. Nothing in the
server writes without being asked.

The skill in `skill/kb-notes/SKILL.md` carries the same steps for the
assistant. The owner approves before anything is written.

## When

Once a month, or when a write is refused as too large, or when
`kb-checks` warns that a note is above the warn limit (check 10).

## Find what needs tidying

From the template folder, on a clone of the notes:

```
cargo run -p kb-checks -- <notes-folder>
```

Look for these lines:

- Check 10 warn: a note above the warn limit (16384 bytes by default).
- Check 10 fail: a router above its limit. Fix this first, because the
  push fails.
- Check 9 warn: a heading that names a session or a date, a log above
  the log warn limit (64 KiB by default), a decision entry over 15 lines, a project folder missing one of its three files.
- Check 2 warn: a note that no router names.
- Check 2 warn: a router line with a date or longer than 300 characters.

In a chat, the assistant does the same with kb_router and kb_outline: the
outline gives the size of every section of a note.

## The pass, for each large note

1. Read the outline, then the section Now and the sections that look like
   history. Do not read the whole note unless it is small.
2. Propose a new Now: what is true today, in a few lines. Take the facts
   from the note itself. If two passages disagree, do not choose: list the
   disagreement for the owner.
3. Sort the rest, entry by entry:
   - Still true and still needed: keep it in the note.
   - History (what happened, when, why it changed): move it to the month
     log beside the note, `projects/<slug>/log/YYYY-MM.md`, in the month it
     happened. Use the date in the entry.
   - No longer true: move the whole note to `archive/` and remove its router
     line. Part of a note: move that part to a note in `archive/`.
   - A decision: one entry in `decisions.md`, with the date, the decision,
     the reason and the source. Shorten it to about fifteen lines.
4. Split what is still too big. A section that stands on its own becomes a
   new note with a topic name, in the same project. Add its router line.
5. Router lines: keep trigger phrases and a path. Move the story of a line
   into its commit message. Remove dates.
6. Write the proposal as one list for the owner, note by note: the new Now,
   what moves where, what splits, what the router gains or loses.

## Approval, then writes

Nothing is written before the owner says yes, note by note. The owner may
approve part of a proposal. After approval:

1. Read each file again at the head, because it may have changed. Keep its
   sha.
2. New Now: kb_replace_section on `## Now` with expect_sha.
3. History: kb_append to the month log. Create a missing month file with
   kb_write first (frontmatter with title and updated, a title line and
   `## Entries`).
4. Remove the moved text from the old note with kb_replace_section or
   kb_edit. A result under half the old length needs allow_shrink. Set it
   only when the owner approved that cut.
5. Retire a note with kb_move into `archive/`.
6. Use a reason such as "monthly tidy: move history to log". It lands in the
   commit message.
7. Read the outline of each changed note. Report the new sizes.
8. Run the checks again. A note that still warns needs another pass.

Each write is one commit, so git keeps every old version. A tidy that went
wrong is undone by reading the old file at its commit and writing it back.

## Notes that disagree

The checks cannot see two notes that say opposite things in different
words. Once a month, after the writes above:

1. List the notes changed since the last tidy (kb_history).
2. For each section that states facts, the assistant calls kb_related. It
   returns the nearest sections of other notes. They are candidates only.
3. The assistant reads both sections of each pair.
4. It lists every pair that disagrees: both paths, both headings, the two
   sentences, and which one is newer.
5. It fixes nothing by itself. The owner decides, then the fix goes through
   the normal write tools.

The same calls can show a misplaced fact. kb_related returns the nearest
sections of other notes, never of the note you asked about. When all the
nearest sections of one section sit in one other note, the assistant flags
the section as a likely misplaced fact and names both notes. It is a hint
only. The owner decides, and nothing moves by itself. A fact that the owner
agrees is misplaced is moved to the note of its subject, not copied.

Without the search index the pairs come from shared words, and the answer
says so. Notes in folders marked sensitive are never compared.

## Proposals that wait

During the month the assistant calls kb_propose for anything worth keeping
that you did not ask it to record. Each proposal sits in
`users/<your-folder>/proposals/YYYY-MM.md` with the status `proposed`. No
router names it and no search reads it unless asked. At the tidy:

1. The assistant finds the open ones: kb_find with the text
   `status: proposed` in the area `users/<your-folder>/proposals`, then
   kb_read of each month file.
2. It shows you each one: id, fact, source, the day it was stated and the
   target note.
3. You decide each one. The assistant never accepts on its own word.
4. Accepted: the assistant writes the fact into the target with the normal
   write tools, with a reason that names the proposal id, and keeps the
   commit that write returns. Then kb_edit on the proposals file marks it:
   the passage is the id line with the line `  status: proposed` under it,
   and the replacement has `  status: accepted <full commit id>`.
5. Rejected: the same kb_edit with `  status: rejected`.
6. Undecided ones stay as they are. An entry is never deleted: kb_edit
   changes that one status line and no other, and only from `proposed`.

## What the pass never does

- It never deletes. Old text goes to a log or to archive/. A proposal that
  is rejected is marked, not removed.
- It never edits `rules/` or another person's folder. The tools refuse
  both.
- It never changes meaning to make a note shorter. When in doubt, keep the
  text and ask.
