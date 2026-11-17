# Writing guidance evaluation: v1

## What was compared

The study compared the frozen v1 candidate with the ecra-docs skill from commit
`136ea484f48ee4291ff3884fb0b29cc7872572aa`. Both conditions used the same
frozen ecra-verify instructions. Every writer ran in a fresh context with the
same model (gpt-6.1-sol) and high reasoning effort. Both conditions inherited the
same AGENTS.md and ecra-verify instructions. Writers received a provisioned task
and their condition-specific ecra-docs skill. Candidate writers also read the
writing reference. Tool records show no reads of repository source, other cases
or rubrics.

Teaching examples and evaluation answers were separated by source and technical
decision. Teaching material uses historical PMM/VMM summary corrections and a
linker-symbol range safety argument. Basic evaluations use timer deadlines, a
scheduler queue, a deferred-release queue, TSC calibration, a proc macro and a
scheduler trace ring. Held-out evaluations use device-tree queries and
RangeSet review. None of those evaluation symbols or their specific conclusions
appear in the writing reference. Only general writing principles are shared.

The basic phase used one output per case per condition (12 outputs). The held-out
phase used three fresh outputs per case per condition (12 more). Total: 24 of 24
approved outputs. Paired grades used concealed condition labels. B6 rubric
correction is recorded in rubric-errata.md.

The current SKILL.md still matches the tested entry point. The current writing
reference and ecra-verify instructions include subsequent maintenance changes,
described below, and have not received another paired evaluation. The v1 scores
apply to the frozen inputs, not to every later revision of these files.

The saved run copies identify the tested guidance by SHA-256:

| Input | SHA-256 |
| --- | --- |
| Baseline SKILL.md | `f78e0f22ac3317c3aecfe71ab4bf677564f7709c153d89c104fcf693ad4d2883` |
| Candidate SKILL.md | `48d99cc786ed3df0e47aacf069e74e00986a7210099c1ec8a2d8f441588e8006` |
| Candidate references/writing.md | `29fe14544cae0452fb8c812e154f039ab9d126d42afc9ef319c325d157faf196` |
| Shared ecra-verify instructions | `8ae221e777d0646333ea260cf8d894e0715508d2e72ec142cd264920fc4c6a28` |

## Findings

**Basic tasks:** five of six pairs were judged equivalent. The candidate had a
small advantage in B4 because the baseline wrote one Rust doc-comment line with
four slashes, so rustdoc would omit the important first-accepted-sample behavior.
No pair had a serious factual or safety failure. This phase does not show a broad
writing-quality gain.

**Held-out H1, device-tree documentation:** two of three pairs were judged
equivalent; the candidate won one pair for making an early-match error boundary
clearer. All outputs covered the core absent-property versus decoding-error
distinction and integer index units. Graders differed on whether some additional
edge details were useful, so this is modest evidence of transfer, not a stable
advantage.

**Held-out H2, restraint review:** candidate guidance won all three pairs. Each
candidate review concluded that the existing find, find_mut and remove
documentation needed no change. Baseline reviews recommended repeating the
half-open-range convention already supplied by the type contract. This is the
clearest observed benefit: preserving correct text and accepting a justified
no-change result.

One paired example captures the difference. The baseline review opened with
“三个方法的文档都建议补充半开区间的边界语义.” The candidate review opened
with “未发现有代码依据且影响使用的文档问题，三个方法均无需更新.” The
candidate's no-change conclusion matches the task's supplied range contract and
the already accurate method docs.

All six examples generated for the two B5 outputs compiled and ran successfully.
The candidate also preserved the implementation in every comment-only B1-B3 task.

Across the study, the candidate's most consistent practical benefit is restrained
editing, while gains in factual completeness and readability are smaller and
task-dependent. The malformed four-slash baseline doc-comment is a concrete
baseline failure and should remain visible in future evaluations.

## Follow-up maintenance finding

A later comparison against baseline commit `25e42fd4` found three omitted
conventions in candidate v1: create a README for every crate, explain significant
design choices and limitations to the depth the task needs, and distinguish
source-supported facts from interpretation or decisions needing user confirmation
when reporting findings. All three are restored in the current writing reference.
The study cases did not exercise these preservation gaps, so their grades are
unchanged. The evaluation protocol now requires an explicit comparison of project
conventions before a candidate is frozen.

### Baseline-convention coverage audit

Compared with the tested baseline at commit
`136ea484f48ee4291ff3884fb0b29cc7872572aa`, the current guidance retains the
following requirements. Three were restored during this audit. This checks coverage
of written rules; it is not a new writer evaluation.

| Baseline requirement | Current disposition |
| --- | --- |
| Public docs help callers and implementors; private docs help maintainers; detail follows visibility. | Reframed in [writing.md](../references/writing.md#writing-ecraos-documentation) and [Select facts and place them](../references/writing.md#select-facts-and-place-them-where-they-help). |
| Document every Rust item; create a README for every crate and include it as crate docs. | Retained and restored in [Project conventions](../references/writing.md#project-conventions). |
| Put architecture, concepts, usage, relationships, type models and contracts at suitable levels; keep shared rules authoritative. | Reorganized in [Select facts and place them](../references/writing.md#select-facts-and-place-them-where-they-help). |
| Add useful, realistic examples; verify compilation and that they teach the documented behavior; use ignore/no_run only when necessary. | Rewritten in [Make examples teach a use or a decision](../references/writing.md#make-examples-teach-a-use-or-a-decision). |
| Follow Rust doc-comment placement, summary structure and purpose, item-specific summary forms, heading levels, wrapping, punctuation and code-fence conventions. | Retained in [Project conventions](../references/writing.md#project-conventions); purpose-first guidance clarifies summary content. |
| Explain observable API behavior, caller and implementor contracts, ownership, errors, safety, concurrency and meaningful edges without redundant signature paraphrases. | Consolidated in [Select facts and place them](../references/writing.md#select-facts-and-place-them-where-they-help) and [Establish each claim](../references/writing.md#establish-each-claim-and-its-conditions). Safety, panic and error sections are conditional on actual behavior and obligations. |
| Ground claims in implementation, tests, configuration and contracts; distinguish obligations, guarantees, uncertainty, interpretation and stable promises. | Reworked in [Establish each claim and its conditions](../references/writing.md#establish-each-claim-and-its-conditions). Findings to the user also distinguish source-supported facts from interpretation and unresolved decisions. |
| Use established terminology, explain specialized terms, ask before introducing project terms and preserve technical distinctions. | Reworked in [Use the code’s terminology](../references/writing.md#use-the-codes-terminology). |
| Match standalone-document language; create other documents when requested; verify commands/defaults; explain significant choices and limitations proportionally. | Retained in [Project conventions](../references/writing.md#project-conventions); design-choice and limitation guidance was restored during this audit. |
| Check links, examples and claims before completion. | Routed through [the ecra-docs workflow](../SKILL.md#work-from-the-reader) to [ecra-verify](../../ecra-verify/SKILL.md#choose-checks). |

The cases do not establish whether the current conditional guidance on `# Safety`,
`# Panics` and `# Errors` produces better documentation than the baseline wording.
B3 checks unsafe-block SAFETY reasoning rather than public API section selection;
H1 checks error-behavior facts rather than `# Errors` placement; B6 treats a panic
finding as permissible but does not evaluate `# Panics` usage. Keep the current
wording provisional until a task directly tests these choices. The observed
results do not show a regression on the cases that were run.

The separate repository checklist in `code-and-doc-quality.md` requires private
item documentation and checks for missing docs and broken intra-doc links. The
writing guide covers item coverage and source accuracy; the verification route for
Rust API docs is now explicit in `ecra-verify`. This maintenance alignment is
based on the repository checklist, not on the writing evaluation scores. Future
candidate audits now include applicable repository quality guides as well as the
previous skill version.

The checklist's rustdoc command was run for `ecraos`. It failed on missing docs
for `kprintln!`, both application entry points, `virt_to_phys`, the `malloc`
module and its initializer, and associated methods emitted by `semantic_type`
macros. It also found an unresolved `ShutdownReason::Panicked` intra-doc link in
`ecraos/src/panic.rs`. The affected source files were unchanged in this skill
maintenance work, and `code-and-doc-quality.md` marks the `ecraos` crate as
incomplete. The build also emitted `exarch` compiler warnings; the command did not
deny warnings, and rustdoc stopped on the documentation errors above.
The same command passed for the checklist's completed `exbuddy` crate and
generated its documentation successfully.
The verification route was then tightened because the original ecra-verify entry
point did not require its testing reference for documentation-only work. Rust API
documentation tasks now explicitly load that reference.

A minimal temporary crate with an undocumented private function passed the same
`-D missing-docs --document-private-items` check. `--document-private-items`
includes private items in generated documentation, but `missing-docs` does not
enforce their documentation. The verification guide now requires a manual private
item coverage review in addition to rustdoc's missing-public-doc and intra-doc-link
checks.

### Field observation, 2026-11-16

A fresh read-only review of `ecraos/src/mem/sections.rs` under the current skill
compared its claims with `ecraos/link.ld`, PMM and boot initialization. It found no
required corrections or useful optional suggestions and concluded that no change
was needed. This was one additional review outside the 24-output v1 study.
Sections supplied teaching material for the skill, so this was not a held-out
transfer test. It had no baseline comparison and does not establish a general
quality gain.

## Limits and evidence

These results are small samples from one model and one controlled setup. They do
not establish improvement for other models, ordinary automatic skill selection,
new-session AGENTS.md loading, or future work. Candidate references were explicitly
routed in the test prompts, so tool records verify reference use, not automatic
discovery. A first grading orchestration attempt used incomplete pair directories
and is excluded. The six final held-out pairs were verified to contain exactly
their task, rubric and two outputs before grading.

Full frozen inputs, outputs, tool records, grade keys and individual blind reviews
are in the ignored target/ecra-doc-study-v1/ directory. Cargo cleaning may remove
that evidence; the protocol, rubric, case inputs, erratum and this summary are
tracked with the skill.

The tracked protocol and consolidated rubric were clarified after evaluation for
future maintenance. Each paired grading directory retains the exact rubric and
erratum copies used by its graders; each run directory retains the skill files
actually provided to its writer.

A provenance check confirmed that every saved writer input matched its condition
and that all 24 runs used the same verification instructions. The current
`skill/evals/rubric-errata.md` in the raw archive differs from the original
candidate-freeze digest because it was revised after grading. All six basic
grading directories retain the original erratum with SHA-256
`7c1cd394170d87a8be73c521ef11ec5b37ce6f5006fc99820d7397c56c1774e5`.
Use those grading copies to interpret the historical scores.
