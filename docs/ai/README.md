# AI instruction maintenance

The repository separates always-needed project context from instructions loaded
for the current work. It currently has three general-purpose skills, without
module-specific or technical-topic rule sets.

## Responsibilities

| Location | Contents |
| --- | --- |
| [AGENTS.md](../../AGENTS.md) | Project map, core agreements, and explicit skill triggers |
| [ecra-code](../../.agents/skills/ecra-code/SKILL.md) | Implementation and review workflow, with a Rust style reference |
| [ecra-docs](../../.agents/skills/ecra-docs/SKILL.md) | Documentation workflow, category references, and separate evaluation cases |
| [ecra-verify](../../.agents/skills/ecra-verify/SKILL.md) | Test selection, checks, and evidence, with a build/test reference |

Keep planning lightweight in the root instructions. Add a separate workflow only
when real tasks demonstrate a need for it.

## Loading behavior

Codex discovers repository skills under `.agents/skills/`. A skill's name and
description help it select the skill, while the full instructions are read when
used. Root instructions explicitly require the relevant skills as an additional
routing mechanism. Other tools can follow the same paths manually.

A Markdown link does not include the linked file automatically. Read each skill
before its relevant action, and resolve its reference links relative to that skill.
Multiple skills can apply together:

- A new Rust item needs code and documentation rules, with verification selected
  before implementation when behavior changes.
- A prose-only update needs documentation and verification rules.
- A review needs the code rules and any documentation or verification rules
  relevant to the requested review.

Stage changes can require more instructions. Files already read are not automatically
removed from the conversation when the stage ends. After editing root instructions,
start a new session to check startup loading. Confirm newly added skills appear in
the skill list, restarting if needed.

## Updating and reviewing

- Edit each rule at its authoritative location and update routing when applicability changes.
- Keep skill descriptions specific about when they apply. Keep procedures in the body.
- Add reference files when they keep conditional detail out of routine work.
- Keep command details aligned with the scripts and CI. Do not copy full scripts into rules.
- Check frontmatter, relative links, ignored-file status, and preservation of existing rules.
- Try representative prompts in a fresh session, such as a Rust bug fix, a private
  function's doc comment, and a documentation-only update. Check which skills are
  actually read. Structural validation alone does not prove automatic selection works.

The root map provides the current high-level description of the kernel, architecture
support, loaders, and supporting crates. Extend that description as needed before
introducing separate instructions for individual subsystems.

## Documentation guidance and evaluation

Keep documentation guidance beside the skill that loads it:

- ecra-docs/SKILL.md provides the workflow and directs writers to its references.
- [references/understandability.md](../../.agents/skills/ecra-docs/references/understandability.md),
  [references/correctness.md](../../.agents/skills/ecra-docs/references/correctness.md),
  [references/brevity.md](../../.agents/skills/ecra-docs/references/brevity.md) and
  [references/terminology.md](../../.agents/skills/ecra-docs/references/terminology.md)
  hold the category guidance, examples and project conventions.
- [evals/protocol.md](../../.agents/skills/ecra-docs/evals/protocol.md),
  [rubric.md](../../.agents/skills/ecra-docs/evals/rubric.md), cases and
  [results.md](../../.agents/skills/ecra-docs/evals/results.md) are for skill
  maintenance. Routine documentation work does not load them.

Use observed mistakes to decide whether guidance needs changing. Preserve the
reader's question, useful hand edits and the technical reason behind a correction,
without turning a past wording choice into a universal ban. Add examples when
rules alone leave a recurring decision unclear. Keep each rule authoritative in
one place.

Before revising writing guidance, freeze independent tasks and their factual
rubrics, then collect outputs under the current guidance. Keep teaching examples
separate from evaluation source and answer material. Compare fresh contexts using
the same tasks and settings. Inspect whether instructions were actually read as
well as whether the resulting writing improved. Follow the evaluation protocol
for held-out tasks, repetitions, versioning and limits. Keep negative findings
and regressions in the record.

A routed-reference evaluation does not test automatic skill discovery or a new
session's AGENTS.md loading. Check startup loading separately when changing root
routing. Mechanical checks validate structure and links, not writing quality.
