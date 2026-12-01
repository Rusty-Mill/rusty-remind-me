# ADR-0040: Clip ingest opens each page through rusty_libc, without following links

Status: Accepted (2026-12-01; D200, Nano chose "Yes, rusty_libc, Linux only")
Date: 2026-12-01

This is the second use of `rusty_libc`. ADR-0038 requires an ADR for that.
ADR-0012 and ADR-0038 are otherwise unchanged.

## Context

`artifacts ingest DIR` (#1311 step 1, PR #467) reads every `*.md` page in a
folder written by the clip core. Review asked for every byte read to come
from a regular file directly in that folder. A link, or an entry swapped for
a link between the listing and the read, must not be followed, and a FIFO
or device must not block the run. The check also has to happen when the
file is opened, not after.

std can't do this. `File::open` follows links and blocks on a FIFO, and
there is no `openat`. Checking after the open (device, inode and link
count, then the entry again) only stops the read. It can't make the open
itself safe. D170 granted `rusty_libc` "for this item only" (the restore
publish), so using it here needed Nano. He chose this option (D200).

## Decision

On x86_64 and aarch64 Linux, `clip_import::folder` works like this:

- It opens the folder once (`O_RDONLY | O_DIRECTORY | O_CLOEXEC`).
- It lists names through `/proc/self/fd/<fd>`.
- It opens each entry with `openat(fd, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)`.
- It accepts the entry only if `fstat` on that handle shows a regular file with one link.
- It reads through `rusty_libc::fd::read`.

Errors are handled this way:

- `ELOOP` is reported as a link.
- Anything that isn't a regular file, or has another name, is reported and skipped.
- No content is ever echoed.

On every other target, macOS and Windows included, `artifacts ingest`
(dry run too) refuses before it opens the folder or creates a store.

## Consequences

- No crate is added. `rusty_libc` is already a dependency on those targets
  (ADR-0038). The calls are safe at the call site, with no `unsafe`.
- Clip ingest runs only where the live store runs, on the Linux remindme
  host. The macOS release binaries refuse it.
- The folder path itself is the operator's choice and is trusted. What
  this guarantees is that, once the folder is open, nothing in it can
  redirect a read.
- A third use of `rusty_libc` needs its own ADR.
