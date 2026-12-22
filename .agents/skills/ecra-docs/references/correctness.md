# Correctness and completeness

Correctness means that every technical claim is true and supported by the
implementation or an established contract. Completeness means that the
documentation gives a reader the contracts needed to use or maintain the item
without reconstructing essential behavior from the implementation. A sentence can
be true and still be incomplete when it omits a relevant path, precondition,
result, side effect, obligation, or invariant.

These rules apply to items of all visibilities. Visibility changes which
obligations matter, but not whether the documentation must be accurate and
complete for its reader.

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
restriction to make the documentation feel complete. When reporting findings,
distinguish source-supported facts from interpretation and from a design decision
that needs the user’s confirmation.

Use a defined term such as “valid” when it covers the established requirements.
State another condition only when it adds an independent obligation, and preserve
an intentional API-wide contract even when an individual implementation could
accept a weaker condition.

Use `# Safety` for unsafe caller obligations and `# Panics` for applicable panic
conditions. Use `# Errors` when the signature and error-type documentation do not
sufficiently explain failure behavior. These sections are conditional on actual
behavior, not mandatory slots in every comment.

## Cover the contracts readers need

For APIs, cover relevant preconditions, results, invariants, ownership transfer,
borrowing, state changes and resource management. For traits, distinguish caller
and implementor responsibilities. For concurrent code, explain the synchronization,
ordering and concurrency conditions that matter to its users or maintainers.
Include meaningful empty-input, boundary, invalid-state and exhaustion behavior.
The signature already explains routine parameter and return types.

Keep actions, results and obligations attached to the item that owns them. A
function may perform an allocation and return a record describing it; constructing
the record does not perform the allocation. Distinguish a trait’s contract from an
adapter’s behavior and private implementation details, and state each requirement
at the layer where it applies.

Document every Rust item, including private items, aliases, implementation blocks
and modules. Create a standalone `README.md` for every crate and use it as the
crate docs with `#![doc = include_str!("../README.md")]`. Document a module with
inner `//!` comments in its source, rather than outer doc comments on its
declaration.

Verify documented commands and defaults against their implementation. Match a
standalone document’s technical claims and terminology to the code it describes.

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

## Make examples teach a use or a decision

Include examples when they help the reader use the API or understand an important
constraint. Choose inputs that reveal the behavior being explained. When two
operations differ, demonstrate an input for which that difference is observable.
Use the project’s actual types and helpers rather than recreating the surrounding
API. Give enough context to execute the example and verify its result.

An example that compiles can still be uninformative. Check what it teaches as
well as whether it runs. Use `ignore` and `no_run` only when necessary.
