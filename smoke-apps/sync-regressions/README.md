# Synchronization race regressions

Run it with:

    cargo xtask qemu --crate smoke-apps/sync-regressions

This application is a focused regression suite for synchronization handoff races. It forces the
release-before-registration, unlock-before-registration, multiple-waiter, and stale-timer
interleavings that ordinary examples cannot reliably reach.

The code is organized as regression scenarios rather than an API tutorial. Read the smaller
examples such as task-condvar when learning how to use a synchronization primitive.
