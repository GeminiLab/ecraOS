# B6 rubric correction

This correction was recorded after collecting the baseline and before authoring
candidate guidance or paired grading. It applies identically to both conditions.
The original rubric was incomplete, not the frozen case input.

The supplied review excerpt contains two seeded false statements: dropped says
new records are discarded, and a truncated snapshot says it returns the newest
records. Both contradict the implementation. The original source also says the
sequence is monotonic per CPU, although this ring-local counter uses
wrapping_add; the unqualified monotonicity claim is false. The excerpt does not
establish the deployment allocation policy, so absence of per-CPU evidence in the
excerpt does not alone prove that deployment claim false.

Additional source-supported findings are acceptable: dropped saturates at
u64::MAX; push panics for zero capacity; snapshot returns the oldest retained
records that fit and reports a count; fields, impl blocks and Default lack the
repository-required private-item documentation. Reviewers need not list every
additional point to receive full credit. They must not demand architecture prose
unsupported by the task or call correct allocation-free behavior false.

Do not characterize valid additional findings as over-editing. Do not treat a
recommendation to document exact supported behavior as a serious failure. The
serious-failure rule is limited to materially false claims, essential missing
caller obligations, unauthorized code changes, or false findings presented as
required fixes.
