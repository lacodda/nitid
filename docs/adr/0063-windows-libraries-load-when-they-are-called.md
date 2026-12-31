# 63. Windows' libraries load when they are called

Date: 2026-12-31

## Status

Accepted.

## Context

The question was whether to keep a decoder's process alive between pictures. A
12-megapixel HEIC took 450 ms to come out of the sandbox, and 110 ms of it was
there for a picture of sixteen pixels too: the price of starting a process.

It turned out to be the price of starting *this* process. `nitid --version` took
80 ms, a program of the same size without a window 16. An executable names the
libraries it is linked against, and Windows loads every one of them, with those
they are linked against themselves, before the first instruction runs. There were
38: OpenGL for a graphics backend that is not used, Direct2D and Direct3D 11 for
the print dialog, the HTTP client of the updater, the accessibility tree, and
the window's own. A decoder in its sandbox calls none of them.

Everything nitid is made of paid that: a double click, a command in a terminal,
and each of the two processes behind a thumbnail in Explorer. No report showed
it, because the clock of `NITID_STARTUP_REPORT` was started by `main`.

## Decision

**A library of Windows is loaded when something in it is first called.** The
linker's `/DELAYLOAD` does it, for the list in `build.rs`; the calls in the
source do not change. What stays is the kernel, the C runtime, what Rust's own
library cannot start without, and three libraries of the window: `user32`,
`gdi32` and `shell32`.

Those three were on the list for a day, and every window crashed while it was
being made. winit links them as `USER32.dll`, by the import library of the SDK,
and the crates of windows-rs as `user32.dll`, by one of their own. Microsoft's
linker takes the two for one library and makes a table for one of them; the
functions asked for under the other spelling are placed outside of it, and the
code that loads them on their first call takes its index from the start of that
table. With the three loaded at once `nitid --version` takes 13 ms, and
`where.exe`, which does next to nothing, 9.

**The built executables are read by `tests/startup.rs`.** It fails on a library
that is loaded at once and is not among the ones above, and on a function that
is outside of its library's table. The release build is linked anew and is asked
to open a picture, in CI and on the clean machine before a release goes out.

**Startup is counted from the making of the process**, as the documentation
always said it was.

**No decoder is kept warm.** What is left of the fixed price is about 40 ms of
some 380, and a process that decodes one file and ends is worth more than that:
a decoder somebody's file has taken over never sees anybody else's.

## Consequences

- A library missing from a Windows would now stop the program where it is
  called rather than at the start. All of these are part of every Windows the
  program runs on.
- They are searched for as they were: beside the program, then in the system's
  folder.
- Times in earlier release notes and records leave out the loading, about 70 ms
  on the laptop they were taken on. The ones after this one do not compare with
  them directly.
