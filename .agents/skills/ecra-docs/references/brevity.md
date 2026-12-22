# Brevity and placement

Brevity means giving each item the smallest set of facts a reader needs, with
detail proportional to the item’s role and complexity. It does not mean deleting
required contracts. Placement matters because a fact repeated at several levels
hides which explanation is authoritative and makes maintenance harder.

## Begin with the item’s purpose

First say what the module or type represents, or what the operation does. Follow
with the facts needed to use or maintain it: relevant inputs and results, state
changes, relationships and conditions. Put a condition first only when it defines
the operation’s purpose.

These historical summaries show the difference:

| Mechanism presented as purpose | Purpose first |
| --- | --- |
| Physical memory ownership and boot-to-dynamic region table handoff. | Physical memory region management. |
| Captures ready CPUs and waits for exclusive ownership of the formal transition. | Begins a kernel page-table mapping transaction. |

The mechanism can still matter. Explain storage replacement in PMM’s initialization
description, and transaction coordination after the operation is identified. The
reader should understand the operation before working through its implementation.

Give each statement enough context for readers to identify what it describes and
why it matters here. Omit details whose relevance depends on the writer’s
investigation.

## Place facts where they help

Use each level for its own job:

| Level | Information to place here |
| --- | --- |
| Crate or module | Purpose, shared concepts, component relationships and common usage |
| Type or trait | The abstraction, state or ownership model and shared implementor obligations |
| Function or method | Observable action, arguments/results, effects and applicable conditions |
| Private field or helper | Its role and the relationships a maintainer needs to preserve |
| Internal comment | Why this implementation step is needed or valid here |

Keep one authoritative explanation of each shared rule. Refer to it where useful.
At an individual method, still state the local effect or obligation needed to use
that method. A reference should save repetition while keeping that contract clear.

Choose details by what they let the reader do. Explain a non-obvious return value
or resource effect. A simple item may need only its summary. A private field does
not need a paragraph paraphrasing its type. Documenting every item means giving
each item useful documentation, with detail proportional to its role.

For a small helper, a summary and a short explanation of the result and important
boundary behavior can be enough. For a subsystem, organize around the questions
its readers actually have. A logging module may need Backend, Usage and Output
format. A memory manager may need a table model and initialization sequence. Their
headings do not provide a template for each other. Preserve a useful existing
outline, especially one the user supplied.

A small change does not need a separate design document. Explain significant
design choices and limitations only to the depth the task needs, and create other
standalone documents only when requested.

## Review existing wording with restraint

Review existing text by the same standard. Keep a correct, useful sentence even
if another phrasing is possible. Report a required fix with its source evidence
and effect on the reader. Label an optional suggestion as optional. A request to
review without editing requires findings, not a patch.

## Follow documentation formatting conventions

- Begin a doc comment with a one-line summary. Separate additional detail with a
  blank line. Omit extra detail when the summary is sufficient.
- Start doc-comment headings at level 1. Crate READMEs use a level 1 title and
  level 2 sections. Use triple backticks for code blocks.
- Wrap comments at 100 columns and avoid semicolons in doc comments.
- Match a standalone document’s existing language and terminology.
