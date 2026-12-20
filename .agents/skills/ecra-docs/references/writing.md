# Writing ecraOS documentation

Documentation should let its reader understand the code with less reconstruction.
Write public documentation for callers and implementors. Write private and
pub(crate) documentation for maintainers. Visibility changes which facts matter,
and complexity determines how much explanation those facts need.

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
why it matters here. Omit details whose relevance depends on the writer's
investigation.

For a small helper, a summary and a short explanation of the result and important
boundary behavior can be enough. For a subsystem, organize around the questions
its readers actually have. A logging module may need Backend, Usage and Output
format. A memory manager may need a table model and initialization sequence. Their
headings do not provide a template for each other. Preserve a useful existing
outline, especially one the user supplied.

## Select facts and place them where they help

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

Keep actions, results and obligations attached to the item that owns them. A
function may perform an allocation and return a record describing it; constructing
the record does not perform the allocation. Distinguish a trait's contract from an
adapter's behavior and private implementation details, and state each requirement
at the layer where it applies.

Choose details by what they let the reader do. Explain a non-obvious return value
or resource effect. A simple item may need only its summary. A private field does
not need a paragraph paraphrasing its type. Documenting every item means giving
each item useful documentation, with detail proportional to its role.

For APIs, cover relevant preconditions, results, invariants, ownership transfer,
borrowing, state changes and resource management. For traits, distinguish caller
and implementor responsibilities. For concurrent code, explain the synchronization,
ordering and concurrency conditions that matter to its users or maintainers.
Include meaningful empty-input, boundary, invalid-state and exhaustion behavior.
The signature already explains routine parameter and return types.

Review existing text by the same standard. Keep a correct sentence even if another
phrasing is possible. Report a required fix with its source evidence and effect on
the reader. Label an optional suggestion as optional. A request to review without
editing requires findings, not a patch.

## Establish each claim and its conditions

Use implementation, callers, tests, configuration and established contracts to
support technical claims. Names and existing comments are leads to investigate,
not proof. Distinguish a caller obligation from a guarantee, and implementation
behavior from a stable interface promise.

For conditional behavior, follow the paths that produce the claimed result. State
which case a restriction or guarantee belongs to. Check qualifications such as
“always”, “only”, “unchanged” and “larger” against the relevant cases. An
exception belongs beside the claim it qualifies.

State missing evidence or unresolved semantics precisely. Ask for clarification
when the uncertainty blocks an accurate contract. Continue independently with
facts already established. Do not silently choose a design intention or invent a
restriction to make the documentation feel complete.
When reporting findings, distinguish source-supported facts from interpretation
and from a design decision that needs the user’s confirmation.

Use a defined term such as “valid” when it covers the established requirements.
State another condition only when it adds an independent obligation, and preserve
an intentional API-wide contract even when an individual implementation could
accept a weaker condition.

Use `# Safety` for unsafe caller obligations and `# Panics` for applicable panic
conditions. Use `# Errors` when the signature and error-type documentation do not
sufficiently explain failure behavior. These sections are conditional on actual
behavior, not mandatory slots in every comment.

## Explain unsafe operations with their actual proof

An unsafe API’s Safety section tells its caller what must hold. A SAFETY comment
at an unsafe block explains why the operation’s requirements hold at that site.
Name the relevant premise and the source of that premise. Keep the argument as
short as the proof allows.

For a section range constructed from linker symbols, the relevant proof is:

```rust
// SAFETY: The linker script guarantees `$end_symbol >= $start_symbol`.
// Relocation does not change their relative order.
```

This proves the ordering required by that range constructor. It does not prove
that bytes in the range can be written. A later memory write needs its own
argument about valid writable memory and permitted access. Check the actual
unsafe operation rather than moving a broad safety explanation between sites.
Internal comments explaining boot steps or maintenance constraints remain useful.
They serve a different purpose from the public API’s documentation.

## Use the code’s terminology

Use standard technical terms and the names used consistently by the code. For
kernel image sections, use section. For a physical memory region table, region
is appropriate. Preserve distinctions between concepts with different technical
meanings; do not vary a concept's name just for wording. Use a synonym only when
it names a distinct concept or makes an established distinction clearer.

Use ordinary, concrete wording for actions and relationships. Prefer the actual
lock, field, mapping or caller to an unexplained abstraction. Explain unfamiliar
specialized terms or abbreviations for the intended audience. If a necessary
project-specific concept has no suitable established term, ask the user before
introducing and defining a new one.

## Make examples teach a use or a decision

Include examples when they help the reader use the API or understand an important
constraint. Choose inputs that reveal the behavior being explained. When two
operations differ, demonstrate an input for which that difference is observable.
Use the project’s actual types and helpers rather than recreating the surrounding
API. Give enough context to execute the example and verify its result.

An example that compiles can still be uninformative. Check what it teaches as
well as whether it runs. Use `ignore` and `no_run` only when necessary.

## Project conventions

- Document every Rust item, including private items, aliases, impl blocks and
  modules. Create a standalone `README.md` for every crate and use it as the
  crate docs with `#![doc = include_str!("../README.md")]`.
- Document a module with inner `//!` comments in its source, rather than outer
  doc comments on its mod declaration.
- Begin a doc comment with a one-line summary. Separate additional detail with a
  blank line. Omit extra detail when the summary is sufficient.
- Use third-person singular present-tense verb phrases for function summaries.
  Use noun phrases for types and constants, and content/role descriptions for
  modules. Enum variants can use noun phrases or sentences. Impl summaries can
  use verb or noun phrases.
- Start doc-comment headings at level 1. Crate READMEs use a level 1 title and
  level 2 sections. Use triple backticks for code blocks.
- Wrap comments at 100 columns and avoid semicolons in doc comments.
- Match a standalone document’s existing language and terminology. Create other
  standalone documents when requested. Verify documented commands and defaults
  against their implementation. Explain significant design choices and limitations
  only to the depth the task needs. A small change does not need a separate design
  document.
