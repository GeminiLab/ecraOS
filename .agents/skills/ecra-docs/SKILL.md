---
name: ecra-docs
description: Use when adding, changing, or reviewing ecraOS doc comments, standalone documentation, instructions, or examples, and when code changes affect documented behavior.
---

# ecraOS documentation

Read [the writing guide](references/writing.md) before writing or reviewing
documentation. Read it once per session and return to the relevant section when
the task changes. It contains the writing method, examples and project conventions.
Evaluation files under evals/ are only for maintaining this skill.

## Work from the reader

1. Read the affected implementation, relevant callers and existing documentation.
   Identify what the reader needs to use or maintain this item. Treat the user’s
   outline and hand edits as the starting point.
2. Decide whether an update is needed. Keep correct, useful text. For each proposed
   change, identify the missing fact, misleading statement or reading difficulty
   it resolves. A review can conclude that no update is needed.
3. Write the item’s purpose first, then the facts the reader needs in order to act.
   Place shared explanations at the appropriate module or type level and keep
   individual contracts beside the item. Apply the guide’s examples as reasoning
   patterns, adapting the structure to this code.
4. Read the result as a reader, then check its claims against the source. Review
   the diff for changes to meaning, unnecessary rewrites and repeated explanations.
   Use ecra-verify for the applicable links, examples and factual checks.

Do this reasoning as part of ordinary work. It does not require a separate design
document, a form for every item, or another approval of an already authorized edit.
