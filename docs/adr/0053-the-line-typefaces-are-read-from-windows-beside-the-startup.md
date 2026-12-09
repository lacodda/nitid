# 53. The line's typefaces are read from Windows, beside the startup

Date: 2026-12-09

## Status

Accepted. Settles what ADR 0030 left open in its last consequence.

## Context

Until now the chrome was set in egui's bundled faces: Ubuntu Light for text,
Hack for anything measurable. The rest of the line is set in dowel's stacks,
Segoe UI Variable Text then Segoe UI, and Cascadia Code then Consolas for
monospace, which is what a browser on Windows resolves them to. nitid looked
like a product of the line in its colours and its bar, and like egui in its
letters.

Two ways in were open. Carrying the faces in the binary is not possible for
Segoe UI, which is Windows' to ship, and would put megabytes into a binary
whose startup is measured. Reading them from the Windows font folder costs a
read of about three megabytes and a parse, and the startup promise allows none
of that before the first picture.

## Decision

- The faces are read from `%WINDIR%\Fonts`, on a thread of their own started
  when the interface is made: before the window, the GPU and the first decode.
  The interface's first layout collects them, and the first layout happens
  only once the picture is on screen (the order the startup gate already
  holds). The read has had the whole startup to finish by then; collecting it
  is a join on a finished thread.
- Every face of each stack that Windows has goes into egui's family, in
  dowel's order, the way a browser falls back through a stack. egui's bundled
  faces stay behind them, so a glyph Segoe UI lacks (the gear, the rotation
  arrows) is drawn as before, and a machine without the files (Linux in CI)
  draws exactly as nitid did.
- The variable faces are asked for at the instance dowel names: weight
  `font_weight::NORMAL`, and Segoe UI Variable at its Text optical size.
- Each face is tried on its own, on that thread, before it is kept. egui
  panics on a face it cannot parse, and a damaged font file must not take the
  viewer down in the middle of its first layout; the panic is caught there,
  as the AVIF parser's is, and the face is passed over.
- The startup report names the faces read (`typefaces read: ...`), so a run
  says which faces it has.

## Consequences

- The chrome is set in the faces the rest of the line uses, on every Windows
  nitid runs on: Segoe UI and Consolas are in all of them, the variable Segoe
  UI and Cascadia Code in Windows 11.
- The faces are held in memory as read, about three megabytes. Mapping the
  files instead would share pages with the system's cache; it was left out
  because the read is already off the path that is measured, and a mapping
  needs unsafe code for a saving nobody can see.
- File names in a script Segoe UI does not cover (Chinese, Japanese, Korean)
  are still boxes, as they were with egui's faces. Windows' faces for them are
  tens of megabytes each and are a separate decision.
