# 62. The window is held to approved pictures

Date: 2026-12-31

## Status

Accepted.

## Context

The interface has some two hundred tests, and each asks a question somebody
thought of: is the cross inside the window, is the sheet opaque on its first
frame, does the arrow have a glyph. Nearly every one was written after an eye
had found the defect. In v0.24 four faults of shape, a cut-off window, a missing
cross, a sheet that faded in and one that would not go away, were found by a
person within a minute and by none of 435 tests.

A picture of the whole window compared with one that was approved asks no
question. It fails on anything that changed, and leaves it to a person to say
whether it was meant. What kept it from being done was the picture itself: it
was a photograph of a real window, on a real graphics card, in the fonts of that
machine, and no two machines agree on such a thing to the pixel.

## Decision

**`cargo test` draws eleven looks of the window and compares them with the
pictures in `tests/looks`.** The start screen, a picture with its bars, the
panels, a menu, the dialogs, the crop, in both themes, at two scales and in a
window too narrow for the toolbar.

The frame is drawn by the code that draws the real one: the renderer's
`compose` takes a texture and knows nothing of windows, and the interface is
laid out until egui has nothing left to finish, as the viewer does it. Three
things are held still so that every machine draws the same:

- **The device is WARP**, the software renderer in every Windows, and not the
  graphics card. A runner without a card has it too.
- **The faces are the ones egui carries.** Which of the line's faces a Windows
  has is another test's business.
- **Nothing on screen is of the machine**: no version, no clock, no path. The
  page of the settings that names the version is not among the looks.

A channel may be four 255ths off, which is the rounding of one Windows'
renderer against another's. A single pixel beyond that fails.

A change that was meant is approved by drawing the pictures again,
`NITID_BLESS=1 cargo test --lib looks`, and looking at them; they are in the
commit beside the code that changed them.

## Consequences

- The first time the pictures were looked at, one was wrong: the crop bar stood
  on the status line and on the histogram. Both are fixed in the commit that
  brings the test.
- Every change to the interface now touches pictures. About half a megabyte is
  kept; the interface's own half-level of dithering is off in tests, since noise
  does not compress and made them six times the size.
- The test runs where Windows is. The Linux job compiles the viewer and draws
  nothing.
- It does not see what is not drawn: a sheet that stays up until the pointer
  moves is a matter of when a frame is asked for, and has tests of its own.
