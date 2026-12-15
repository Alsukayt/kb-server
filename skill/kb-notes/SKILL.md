---
name: kb-notes
description: How to read and write a notes base served by kb-server. Use whenever a request touches the user's notes, projects, decisions or logs, or when the user asks to tidy a note, split a large note or review the notes this month.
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
6. To see where else a fact may be written, call kb_related with the path
   and one whole heading line. It returns the nearest sections of other
   notes. They are candidates, not contradictions: read both sections with
   kb_read before you say that they disagree.
7. Never open archive/ unless the user names the file. kb_find and
   kb_router never read it. kb_find also skips logs/ unless the area you
   give is logs/ or a folder in it.

Every note starts with a section Now. It says what is true today. Read it
first. The history under it is for questions about the past.

## Write

Read the file at the head first, and keep its sha for the write.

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
- Always give a reason of one line. It is kept in the commit message.
- A correction replaces the false text. Do not append a correction under
  the error.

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

When method is words, the pairs come from shared words only, so a
disagreement in other words can be missed. When behind_head is true, a
recent change can be missing. When complete is false, pairs can be missing,
and stopped says why. When section_cut is true, only the start of a long
section was compared. Tell the owner in each case. Notes in
folders marked sensitive are refused: say that they were not compared.

The full procedure is docs/TIDYING.md in the template.
