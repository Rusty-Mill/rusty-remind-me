# ADR-0038: The dialog restore publishes with rusty_libc's no-replace rename

Status: Accepted (2026-11-29; D170, D171, Nano "Can rusty_libc not be used??")
Date: 2026-11-29

Makes one exception to ADR-0012's no-`libc` position. ADR-0013 and ADR-0014
are unchanged.

## Context

`dialog_backup::restore` stages a store in `<dir>.partial` and renames it to
`dir`. It checks that `dir` is absent first, but `std::fs::rename` replaces
an empty directory on Unix, so a destination created after that check would
be lost (review comment 7251721661 on PR #456). std has no rename that
refuses to replace. ADR-0012 kept the workspace free of `libc` and refused
it for an optional `kill(0)` speed-up; this is a correctness guarantee.

## Decision

`remind_me_core` depends on the monorepo's `rusty_libc` (zero dependencies,
raw syscalls, no FFI), at the `libs-*` tag the workspace already pins, only on
x86_64 and aarch64 Linux. It is used in one place: `restore` publishes with
`renameat2(RENAME_NOREPLACE)`. `EEXIST` refuses and keeps what appeared;
`EINVAL` or `ENOSYS` fails closed. On every other target `restore` refuses
before staging anything (open question Q41). `create` is unchanged.

## Consequences

- No third-party crate is added; `rusty_libc` was already in `Cargo.lock`.
- `dialogs package-restore` works only on x86_64 and aarch64 Linux, which is
  where the live store and the drill run.
- A second use of `rusty_libc` needs its own ADR.
