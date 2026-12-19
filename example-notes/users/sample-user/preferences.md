---
title: Sample User preferences
updated: 2026-12-15
---
# Sample User preferences

The person's own rules. kb_router returns this whole file. Every other
answer, and every error, carries only the Absolute rules section below. Only
kb_status carries no rules. A rule from an organization, if there is one,
comes before these.

Keep the section under 1000 bytes. Lines past the limit are left out, from
the end, and `left_out_lines` in the answer counts them. Above 0 means: call
kb_router for the whole rules. Without the section, only the first 300 bytes
of the first section are sent. An empty section sends nothing.

The section keeps your order. Put the rule broken most often on its last
line: it is the last thing read before a reply.

## Absolute rules

- Write dates as YYYY-MM-DD.
- Never state a fact from a note without naming the note it came from.
- Ask before any step that deletes or overwrites a file.
- Answer in short points. No long paragraphs.
- Reply in the language of the question.

## Where a fact goes

- Save a fact in the note of its subject, never in a note only because
  that note holds similar words.
- If no note fits, create one and add its router line in the same session.
- Keep one place for a fact. Other notes point to it.
- A fact in the wrong note is moved, not copied. Example: a team's meeting day
  in a project's open-threads.md moves to its overview.md.

## Writing style

- Plain words and short sentences.
- No emojis.
- Put each command on its own line.

## Language

- Reply in the language of the question.
- Keep names of files, folders and commands in English.

## Answer shape

- Give the answer first, then the reason in one or two points.
- When two readings are possible, take the safer one and say so.

## Closing a piece of work

Before you say that a piece of work is done (a task finished, a decision
made, a session about to stop), do three things in this order.

1. Record what was decided and what was done, in the file each belongs to,
   with the reason and the date I said it.
2. Update open-threads.md of every project you touched: what finished, what
   is still open, what waits for me.
3. Write these now, with the write tools. If you can only read, list them
   for me instead.

If nothing belongs in any note, say so plainly.
