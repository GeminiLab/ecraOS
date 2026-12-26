#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

crates="${CRATE:-smoke-apps/default,smoke-apps/irq-nesting,smoke-apps/sync-preemption,smoke-apps/sleep-join,smoke-apps/task-scheduler,smoke-apps/task-domain-join,smoke-apps/task-condvar,smoke-apps/task-exclusive,smoke-apps/task-runqueue,smoke-apps/task-priority,smoke-apps/task-wait}"
targets="${TARGETS:-x86_64-unknown-none,riscv64gc-unknown-none-elf,aarch64-unknown-none-softfloat}"
cpus="${CPUS:-1,4}"

cargo xtask qemu --crate "$crates" --target "$targets" --profile debug,release \
    --cpus "$cpus" --timeout "${MATRIX_TIMEOUT_SEC:-20}"
