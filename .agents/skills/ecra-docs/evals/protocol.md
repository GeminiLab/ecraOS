# Documentation guidance evaluation

This study checks whether ecra-docs changes improve actual documentation work.
Read this file only when maintaining or evaluating the skill. Routine writers
read SKILL.md and references/writing.md, without opening evals/.

## Materials and separation

Cases are frozen excerpts from repository commit
`136ea484f48ee4291ff3884fb0b29cc7872572aa`. Each file states its source and any
omitted context. Code blocks are task inputs, not proposed production changes.
No implementation changes are requested by this study.

Teaching examples use PMM/VMM summaries and linker-symbol range safety. They teach
purpose-first summaries, precise terminology and local safety proofs.

The six basic diagnostic cases use:

- B1: timer-deadline selection, small-module scope and saturation.
- B2: scheduler-queue lifecycle, failure behavior and ownership transfer.
- B3: deferred stack release, atomic publication and unsafe proofs.
- B4: TSC calibration branches, fallback order and returned units.
- B5: Cartesian-product macro usage, expansion order and examples.
- B6: scheduler trace ring review, seeded errors and restraint.

Held-out transfer cases use device-tree property queries (H1) and review of
existing RangeSet lookup/removal documentation (H2).

Shared writing principles are intentional. Instruction examples must not contain
case source, answer prose, case-specific behavioral facts, or renamed versions
of the same decisions. Audit all four before running the candidate. Diagnostic
cases can inform guidance design. Their results are not held-out evidence.
Keep H1/H2 outputs and grading out of guidance design until the candidate is
frozen. If those results inform a revision, retire them as held-out cases.

## Procedure

1. Freeze task inputs, rubric and current guidance. Record the source commit and
   SHA-256 digests. Run all six baseline tasks before authoring candidate guidance.
2. Use one fresh writer context for each output, with no conversation fork. Give
   only the case and that condition’s guidance. Keep model and reasoning settings
   identical. Do not provide rubric, historical transcripts or other outputs.
3. Provision inputs in separate temporary directories. Restrict each writer’s
   authorized reads to its task, SKILL.md, explicitly linked writing references
   and the shared verification instructions. Forbid reading the repository,
   other cases, answer files or other runs. Capture actual reads and report that
   this is a tool-use boundary, not an operating-system access restriction.
4. Save the complete output and run identity. Check compliance with reading and
   editing scope separately from writing quality. A delivery failure is not a
   poor prose score. Disclose missing evidence.
5. Author one candidate from historical lessons and baseline findings. Before
   freezing it, compare every explicit ecraOS/project convention in the baseline
   and applicable repository quality guides with the candidate. Record each rule's
   source and whether it is retained or deliberately changed, with the reason for
   any change. Case results do not establish preservation of rules they do not
   exercise. Freeze the candidate files and digests, then run the same six tasks
   in fresh contexts.
6. Grade paired outputs with condition labels removed and order shuffled. Give
   graders the task and rubric, but neither guidance nor writing history. Cite
   text or a specific omission for each score. Inspect every claimed serious
   failure and disagreement against the source. Report any unblinded adjudication.
7. Check examples and scope mechanically where possible. Compilation is separate
   from whether an example teaches useful behavior. Length is diagnostic only.
8. If basic results justify continuing, run H1 and H2 three times per condition,
   with a new context for every run and the same frozen guidance. Keep all runs,
   including ties and regressions. Otherwise report the result without spending
   the held-out set.

The first phase produces 12 writing outputs. The optional held-out phase produces
12 more, for a total cap of 24. Grading is separate. Do not silently change cases
or guidance between paired runs. Reruns after a revision must identify their
version and remain within the approved budget, or await an expanded budget.

## Records and interpretation

Keep protocol, rubric, cases and a compact results record with this skill. Keep
bulky outputs, frozen snapshots and tool records in ignored `target/` storage or
`/tmp`. A result record must say where raw evidence is available and whether it
will survive cleanup. Use rubric-errata.md only for B6 and read it alongside
rubric.md when grading that case. Record a correction to a frozen rubric before
candidate authoring, apply it to both conditions, and preserve the original rubric.

Report per-case results, concrete before/after excerpts, serious failures,
uncertain judgments, loading evidence and checks actually run. A single basic
sample does not estimate reliability. Three repeats still give limited evidence.
A good baseline is a valid finding. Similar outputs do not prove a useful change,
and a passing study does not guarantee future sessions will follow instructions.
