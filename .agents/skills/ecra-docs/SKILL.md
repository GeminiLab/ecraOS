# ecraOS documentation

When writing, maintaining, or reviewing documentation (especially doc comments),
you **MUST** work through the categories below in order. If you are reviewing
documentation, use these categories to organize the issues you find.

- Understandability
- Correctness and Completeness
- Brevity
- Terminology

## Understandability

In this step, you **MUST** work from the perspective of a reader.

Assume you are an average kernel developer with no experience on the ecraOS
project. For each Rust item (crate, mod, type, field, function, etc.) you work on,
ask yourself one question:

Can you understand the **role, usage, requirement, and guarantee** of this item
clearly **only from its declaration and documentation**, or are you forced to
read its implementation to understand?

If you cannot get the essential information listed above and are forced to read
the implementation, then the documentation is bad, **even if technically it is
correct**:

- if you are writing or maintaining it, you **MUST** update it
- if you are reviewing it, you **MUST** list it as a mistake

See [understandability.md](references/understandability.md) for examples of the
standard and common mistakes.

Rules in this section apply to items of all visibilities. Issues found in this
section have the highest importance and **MUST NOT** be downgraded or silenced by
checks in the later sections.

## Correctness and Completeness

In this step, you **MUST** work as a maintainer. Verify the documentation against
the implementation, callers, tests, configuration, and established contracts. For
each item you work on, ask:

Are all claims true for the cases they describe, and does the documentation
include the contracts a reader needs to use or maintain the item?

A true statement is not enough when it omits an essential path, precondition,
result, side effect, obligation, or invariant. Missing essential information is a
mistake even when no existing sentence is false:

- if you are writing or maintaining it, you **MUST** add or correct the information
- if you are reviewing it, you **MUST** list the false or missing contract as a mistake

See [correctness.md](references/correctness.md) for guidance and examples on
checking claims, conditions, unsafe operations, and documentation completeness.

Rules in this section apply to items of all visibilities.

## Brevity

In this step, you **MUST** work as a maintainer editing the documentation. Ask:

Does the text give the reader the information established in the previous steps
with the smallest reasonable amount of prose, at the level where it belongs?

Prefer the item's purpose before its mechanism. Keep one authoritative explanation
of each shared rule, avoid repeating facts that the reader can get from another
referenced item, and omit details whose relevance depends on the writer's
investigation. A simple item may need only a short summary.

Brevity **MUST NOT** remove a required contract, condition, or guarantee found in
the previous steps. Keep correct, useful existing text even if another phrasing is
possible. When reviewing, label optional wording preferences as optional and
report findings rather than replacing the text when no edit was requested.

See [brevity.md](references/brevity.md) for detailed placement, structure, and
formatting guidance.

## Terminology

In this step, you **MUST** work as a maintainer familiar with the project. Ask:

Will the intended reader understand the terms, and do they match the names and
concepts used by the code?

Use standard technical terms and the names used consistently by the code. Do not
invent synonyms for distinct concepts, and explain unfamiliar or project-specific
terms for the intended audience. If a necessary project-specific concept has no
suitable established term, ask the user before introducing and defining a new one.

See [terminology.md](references/terminology.md) for terminology and wording
conventions.
