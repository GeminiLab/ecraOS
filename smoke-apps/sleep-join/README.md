# Task sleep example

Run it with:

    cargo xtask qemu --crate smoke-apps/sleep-join

The BSP starts one task. That task calls task::sleep for 100 milliseconds and then exits; the
BSP joins it before returning. This example shows the basic timer-backed sleep API without adding
multiple workers or unrelated synchronization cases.
