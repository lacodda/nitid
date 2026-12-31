---
title: Honest color
description: What the file says its numbers mean, what the display can show, and the conversion between them.
---

An image carries a colour profile saying what its numbers mean; a display has
one saying what it can show. Most viewers ignore both and send the numbers
straight to the screen, which is why the same photo looks oversaturated in one
program and right in another.

nitid reads the profile out of the file, asks Windows what the display is, and
converts between them **in the shader** — the decoded pixels stay as the file
stored them, the conversion costs nothing per frame, and changing your display
profile costs a redraw rather than a reload.

The display asked about is the one the window is on. Drag the window to another
monitor and the picture is converted for that monitor's profile; put it on a
second display with `D` and each screen is converted for its own — see
[A slideshow, and another display](/nitid/guides/showing-pictures/). A screen
in HDR is the exception: it is converted into scRGB, and Windows carries that
onto the panel. So is a display whose colour Windows manages itself, the
**Automatically manage color for apps** switch of Windows 11: converting for the
panel there would be converting twice.

- A wide-gamut file (Display P3, Adobe RGB) is brought into what the display
  can actually show, rather than clipped.
- A file with **no** profile is shown exactly as it is, the way Windows, the
  shell preview and every browser show it. It looks the same here as it does
  everywhere else — including in whatever tool made it. Guessing sRGB and
  converting from it would visibly wash the picture out on a wide-gamut
  display; see [ADR 0005](https://github.com/lacodda/nitid/blob/main/docs/adr/0005-untagged-images-pass-through.md).
- Arbitrary tone curves are handled by sampling them, so a scanner or camera
  profile costs the same as a simple gamma.

An eight-bit picture on the sRGB curve — most of them, Display P3 photographs
included — is decoded by the hardware for free, and when the image and the
display already agree, the conversion leaves every value exactly as it was.
