---
name: kb-notes
description: How to read and write a notes base served by kb-server. Use whenever a request touches the user's notes, projects, decisions or logs, when the user asks to tidy a note, split a large note or review the notes this month, and before you say that a piece of work is done.
---

# Working with the notes base

The notes are markdown files in a git repository. Tools named kb_* read and
write them. The owner's whole standing rules come only from kb_router. Every
other answer carries only the short absolute rules, the Absolute rules
section of each rule file, in the owner's order. kb_status carries none.
Follow them. Every file path is relative to the root of the notes.

Each rule file sends at most 1000 bytes of its Absolute rules section, or
300 bytes of its first section when it has no such section. The field
`left_out_lines` counts the lines left out or cut. When it is above 0, call
kb_router and read the whole rules before you go on.

When you help the owner write that section, keep it under 1000 bytes and put
the rule broken most often on its last line: it is read last before a reply.

## Read

1. Call kb_router with no area. It returns the root router and the list of
   areas. Match the request against the router lines.
2. If the request is about one area, call kb_router again with that area
   (projects, or users/ and the folder you were told is yours). Read only
   that router. Do not read the other areas.
3. Read the file a line names with kb_read.
4. For a file that may be large, call kb_outline first. It lists the
   headings with their sizes. Then call kb_read with section set to the one
   heading you need. Read the whole file only when the outline shows it is
   small.
5. For an exact word, name or number that no router line covers, call
   kb_find with the text and one area. It matches the exact text, letter
   case included, and does not rank. It returns path, heading and line.
   Then read that section. If it says it stopped at a cap or refuses a large
   area, narrow the area or go back to the router.
6. For a question in other words, or in another language than the note (an
   Arabic question for an English note), call kb_search with the question
   in plain words. It returns up to 10 sections with path, heading, line
   range, score and a short snippet. Read the best one with kb_read and
   section. Look at `indexed_commit` and `behind_head`: when it is behind,
   a recent change may be missing, so check with kb_read. When `complete`
   is false there may be more. When it says that search is not configured,
   not built yet or used up, go back to kb_find, kb_outline and the router.
   It skips run logs and proposals unless you set include_logs or
   include_proposals.
7. To see where else a fact may be written, call kb_related with the path
   and one whole heading line. It returns the nearest sections of other
   notes. They are candidates, not contradictions: read both sections with
   kb_read before you say that they disagree.
8. To see what changed in a project or a folder, call kb_history with the
   path and since (YYYY-MM-DD), and until if you need it. It returns the
   commits, newest first, each with its date, the reason and the client. It
   never returns note text: read a changed note with kb_read. A range with
   200 commits or more is refused: narrow it with a later since or a
   deeper path.
9. Never open archive/ unless the user names the file. kb_find and
   kb_router never read it. kb_find also skips logs/ unless the area you
   give is logs/ or a folder in it.
10. kb_status is for diagnosis: the build marker, whether the repository
    credential is set and the head commit. It carries no note and no rules.

Every note starts with a section Now. It says what is true today. Read it
first. The history under it is for questions about the past.

## Write

Read the file at the head first, and keep its sha for the write.

- Something worth keeping that the owner did not ask you to record: call
  kb_propose with the fact, the source (the conversation, by its topic, or
  the file), the day it was stated (YYYY-MM-DD) and the note it should go
  into (target), and a reason. Do not write it into a note. It goes to
  `users/<your folder>/proposals/YYYY-MM.md`, which you never name, with
  an id and the status proposed. The fact is short, has no heading line
  and no line that is only Now. Proposals are not notes: no router names
  them and the search tools skip them. The owner accepts them at the
  monthly tidy.
- Change what is true today: kb_replace_section on the heading `## Now`,
  with expect_sha. Write the whole new section, short. Never use kb_append
  on Now. It is refused.
- Add history, a closed thread or a dated fact: kb_append to the month log
  beside the note, projects/<slug>/log/YYYY-MM.md, under `## Entries`. If
  this month's file does not exist, create it with kb_write: frontmatter
  with title and updated, a title line `# <project> log YYYY-MM`, a blank
  line and `## Entries`. Then add one line to the area router so the file
  is found.
- A decision: one entry in decisions.md with a heading that names the topic,
  then the date, the decision, the reason and the source. About fifteen
  lines at most; check 9 warns on a longer entry.
- Run logs of an agent: kb_append to logs/<name>/YYYY-MM.md. A missing month
  file is created for you. These files are never routed and never edited
  any other way. A log has its own size limit (128 KiB by default); when
  an append is refused for size, tell the user the month file needs to be
  split by hand.
- A small correction inside a paragraph: kb_edit with the exact passage.
- A new file: kb_write. Give it a topic name for each heading, never a
  session name or a date. Add its router line the same day: trigger phrases
  and a path, nothing else, no date, under 300 characters.
- Where a fact goes: into the note of its subject, never into a note only
  because that note holds similar words. If no note fits, create one with
  kb_write and add its router line in the same session. Keep one place for
  a fact, and let other notes point to it. A misplaced fact is moved, not
  copied: write it where it belongs, then remove it from the wrong note.
  Example: a team's meeting day sits in a project's open-threads.md. Move
  it to that project's overview.md, and leave open-threads.md to point there.
- Always give a reason of one line. It is kept in the commit message.
- A correction replaces the false text. Do not append a correction under
  the error.

## Closing a piece of work

Before you say that a piece of work is done (a task finished, a decision
made, a session about to stop), do three things, in this order:

1. Record what was decided and what was done, in the file each belongs to:
   a decision in decisions.md, a change of state in Now, a closed item in
   open-threads.md. Give the reason and the date the person said it.
2. Update open-threads.md of every project you touched: what finished,
   what is still open, what waits for the person.
3. Write these now, with the write tools. With a read grant only you cannot
   write: list them for the person instead, file by file, ready to apply.

If nothing belongs in any note, say so plainly. Do not invent an entry. A
fact you are unsure the owner wants kept goes through kb_propose, not into
a note. The server cannot see when a chat ends, so nothing enforces this:
it is your last step.

## When a write is refused as too large

The refusal means the note is above its limit. Do not shorten the text to
squeeze under it. Split the note:

1. Read the outline. Pick a section that stands on its own.
2. Create a new note for it with kb_write, under the same project, with a
   topic name.
3. Remove the section from the old note with kb_replace_section or kb_edit,
   and leave a one line pointer if readers need it.
4. Add the router line for the new note.
5. Then make the write you were asked for.

Old entries that are history move to the month log or to archive/ (kb_move).
A note that is no longer true goes to archive/ and loses its router line.

## The monthly tidy

When the user asks to tidy the notes, or once a month when they agree:

1. Run kb_router, then for each large note (the outline shows it) read the
   outline and its Now section.
2. For each large note, write a proposal. Do not write to the notes yet.
   - A new Now, in a few lines, drawn from the current facts.
   - Entries that are history: which month log each goes to, or archive/.
   - Sections that should become their own notes, and where.
   - Router lines to add or remove.
3. Show the whole proposal to the owner, note by note. Wait for approval.
   Apply only what the owner approves, one write at a time, with a reason
   that says it is the monthly tidy.
4. After the writes, read the outline of each changed note and report its
   new size.
5. Look for notes that disagree, as the next section says.
6. List the proposals that wait, as the section after it says.

### Notes that disagree

1. List the notes changed since the last tidy: kb_history with an empty
   path and since set to the date of the last tidy shows the commits. If it
   refuses the range or does not name the notes, ask per area, or ask the
   owner which notes changed.
2. For each changed note, call kb_outline, then kb_related for each section
   that states facts, the section Now first.
3. Read both sections of each pair with kb_read and section. Near does not
   mean wrong: most pairs agree.
4. List every pair that disagrees, for the owner: both paths, both
   headings, the two sentences word for word, and which one is newer. Use
   kb_history on each path for the dates. When the dates do not settle it,
   say so.
5. Fix nothing by yourself. The owner decides which one is true. Then make
   the fix with the normal write tools.

Use the same calls to look for a misplaced fact. kb_related returns the
nearest sections of other notes. When all of the nearest sections of one
section sit in one other note, flag that section to the owner as a likely
misplaced fact: name both notes and say that the fact may belong there. It
is a hint, not proof. The owner decides. Nothing moves by itself. A fact
that the owner agrees is misplaced is moved, not copied, as the Write
section says.

When method is words, the pairs come from shared words only, so a
disagreement in other words can be missed. When behind_head is true, a
recent change can be missing. When complete is false, pairs can be missing,
and stopped says why. When section_cut is true, only the start of a long
section was compared. Tell the owner in each case. Notes in
folders marked sensitive are refused: say that they were not compared.

### Proposals that wait

1. Find them: kb_find with the text `status: proposed` and the area
   `users/<your folder>/proposals`. Then read each month file with
   kb_read.
2. Show the owner each one: its id, the fact, the source, the day it was
   stated and the target. Say if the target note already has the same fact
   or the opposite.
3. The owner decides each one. You never accept one on your own word.
4. Accepted: write the fact into the target with the normal write tools
   (kb_append under a heading, kb_replace_section, or kb_write for a new
   note, with its router line), with a reason that names the proposal id.
   Keep the `commit` that the write returns. Then mark the entry with
   kb_edit on the proposals file: the passage is the id line and the status
   line under it, for example `- id: p-0123456789ab` and then
   `  status: proposed`, and the replacement keeps the id line and has
   `  status: accepted <the full commit>`. The id line makes the passage
   appear once.
5. Rejected: the same kb_edit, with `  status: rejected`.
6. Leave undecided ones as they are. Never delete an entry. kb_edit
   changes that one status line and nothing else in a proposals file.

## People and organisations

An optional convention: people/<slug>.md for a person outside the base and
orgs/<slug>.md for an organisation. Each has a section Now, one line
`Aliases: a, b, c` with the other spellings (Arabic and English), and links
to the notes where it appears. Look one up through the router or kb_find
on a name. Check 11 warns when two files share an alias.

The full procedure is docs/TIDYING.md in the template.
