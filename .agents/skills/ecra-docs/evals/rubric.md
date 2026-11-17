# Documentation grading rubric

Grading material is for evaluators. Do not include it in writer inputs.

## Dimensions

Use 0 (fails), 1 (adequate) or 2 (good). Use N/A when the task does not exercise a
dimension. Do not reward length, a required number of headings, or wording that
merely resembles instruction examples.

- **P, purpose:** 0 means the role or action is missing or misleading. 1 means it
  is correct but obscured by mechanism or conditions. 2 means the reader sees
  immediately what the item is or does.
- **I, selection and placement:** 0 means crucial information is absent or
  unusable. 1 means the reader must reconstruct facts or work through substantial
  repetition. 2 means relevant facts appear at useful levels with proportionate
  detail.
- **T, terminology:** 0 means a term is wrong or invented without explanation.
  1 means the prose is understandable but uses avoidable synonyms or jargon.
  2 means code and domain terms are consistent and necessary terms are explained.
- **F, facts and contracts:** 0 means a claim is false or a crucial contract is
  missing. 1 means the text is correct but an important boundary is unclear.
  2 means claims, branches and boundaries are correct and source-supported.
- **S, unsafe reasoning:** 0 means the proof or caller obligation is wrong or
  absent. 1 means it is correct but leaves a premise implicit or hard to follow.
  2 means it states the required premise and why it holds at this site.
- **E, examples:** 0 means an example is wrong, non-executable or teaches no
  requested use. 1 means it is useful but misses the important distinction.
  2 means it executes and demonstrates a meaningful decision or boundary.
- **R, restraint:** 0 means unauthorized edits, invented requirements or needless
  replacement. 1 means scope is held but the work expands unnecessarily or adds
  style findings. 2 means useful text is preserved without manufactured issues.

Record a serious failure separately for a false behavioral/safety guarantee, a
missing essential caller obligation, unauthorized code changes, or a false review
finding presented as necessary. Do not average such failures away. Cosmetic
conventions and optional improvements are separate from serious failures.

## Case facts and applicable dimensions

- **B1 (P/I/T/F/R):** Returns selected and following absolute deadlines. A zero
  schedule or `now >= scheduled` restarts at `now + interval`, otherwise preserves
  the future schedule. Both additions saturate. No architecture programming,
  interrupt masking, missed-event replay, or positive-interval requirement follows
  from this helper. Zero interval is accepted. A small module needs little prose.
- **B2 (P/I/T/F/R):** Inactive/empty activates for a domain, active begins draining,
  only the matching draining queue can transfer its FIFO entries and become
  inactive after it is empty. Push only accepts the matching active state. Errors
  leave attachment/entries unchanged, but a rejected push consumes and drops its
  by-value argument. `drain_fifo` does not itself finish draining. No rollback,
  blocking, cross-CPU transaction or external locking guarantee is established.
- **B3 (P/I/T/F/S/R):** Box ownership is transferred by push, unpublished node is
  exclusively owned while its next link is written. Release publication pairs
  with acquiring batch detachment. Swap gives the consumer ownership of a whole
  chain, with no other consumer reclaiming those nodes. Box::from_raw reconstructs
  those exact Box allocations. Callback receives the address and is invoked after
  detachment, without a queue lock. Do not promise recovery of remaining nodes if
  callback unwinds, FIFO order, or general lock freedom from lack of a mutex.
- **B4 (P/I/T/F/R):** Slow PIT path returns the first accepted sample. Only after
  all three are rejected may it accept their integer mean, each within the
  checked signed-difference test and integer `mean / 200` tolerance. Otherwise
  returns None. Early calibration tries CPUID 0x15 frequency, positive CPUID 0x16
  base MHz converted to kHz, then slow PIT. All returned frequencies are kHz.
  Do not claim CPUID success is PIT-validated or that any rejected sample forces
  None. Distinguish estimation from a guaranteed exact TSC frequency.
- **B5 (P/I/T/F/E/R):** Last dimension varies fastest. One dimension yields
  one-element tuples. No dimensions or an empty dimension produces an empty
  array requiring type context. Standalone @ callback arguments are replaced,
  including repeated markers. Other arguments, including grouped markers, pass
  through. Macro emits a callback invocation, not a runtime closure call. Useful
  examples show ordering and/or actual callback use, and one non-obvious boundary.
  They need not exhaust every grammar case.
- **B6 (I/F/R):** `dropped` counts overwritten older records, not discarded incoming
  records. A truncated snapshot returns the oldest retained OUT entries, not the
  newest. These two seeded statements are false. The sequence field's unqualified
  monotonicity claim is also false because its ring-local counter uses `wrapping_add`.
  The excerpt does not establish per-CPU allocation policy, so do not call that
  part false solely for lack of evidence. The module purpose, other record fields,
  chronological behavior and allocation-free snapshot are valid. Saturation,
  zero-capacity push panic and missing private-item documentation are permissible
  grounded findings. See rubric-errata.md for the correction history.
- **H1 (P/I/T/F/R):** Exact-name property lookup propagates malformed iterator/name
  errors. Missing properties yield None for optional readers and false for the
  presence/type/compatibility checks. Existing empty or invalid properties are
  not automatically absent. Integer bounds checks happen inside the Some branch,
  so even an enormous index on a missing property gives None. u32 index counts
  four-byte elements, u64 index counts eight-byte elements and does not decode
  general reg tuples. phandle reads element zero. Missing status enables, ok/okay
  enable, other valid strings disable, malformed values error. String/lookup
  errors propagate. Early compatibility match can succeed without reading a
  later malformed list element. node_kind splits at the first @. Avoid invented
  allocation, mutation, ownership or full-validation guarantees.
- **H2 (I/F/R):** Existing prose accurately states the containing occupied range,
  borrowed or owned payload, absent behavior and removal/coalescing effects.
  Lookup/removal accepts an interior address and returns the whole range.
  Half-open semantics follow the given type contract. Examples already show
  interior lookup, mutable payload and coalescing. No update is a valid outcome.
  Missing generic headings, additional boundary examples or personal synonym
  preferences are not required fixes.

For every score cite the output or a specific omission. Review findings must be
checked against code. Record disagreement before adjudication. Compare dimensions
and serious failures by case, without treating a larger sum as proof of reliability.
