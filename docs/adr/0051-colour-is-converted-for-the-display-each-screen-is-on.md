# 51. Colour is converted for the display each screen is on

Date: 2026-12-04

## Status

Accepted. Amends [0032](0032-a-second-display-is-a-second-swapchain-on-one-device.md),
whose consequence "the profile is read once, from the primary" this replaces.

## Context

The display profile was read once, at startup, by asking the `DISPLAY` driver:
the primary display's. Every screen was converted for it — the main window on
whichever monitor it had been dragged to, and the second screen `D` opens on a
television. A laptop with a wide-gamut panel beside a television is two
displays with two answers, and nitid gave both the laptop's.

A picture's conversion is two halves that were held as one:

- **The picture's.** The tone curves that turn stored numbers into light, and
  so the texture the picture is uploaded into: eight bits on the sRGB curve go
  into an `*Srgb` texture the hardware decodes for nothing; anything else keeps
  its raw values for the shader's curves.
- **The pair's.** The matrix that moves that light into the display's
  primaries.

`Resident` kept one `ColorTransform` — both halves, for one display — and the
texture format was chosen from whether the whole transform was the identity,
so a picture's texture depended on the display it was first shown on.

Building the test that draws one picture for two displays found a second fault
under the first. WGSL stores a `mat3x3` by columns, and the uniform wrote the
matrix's rows into them, so the shader multiplied by the transpose. The
identity is its own transpose, and an untagged picture, or a picture in the
display's own space, is the identity — which is most of what most screens
show, and why it went unseen since the first colour-managed version. Every
real conversion was wrong: white in Display P3 came out pink on an sRGB
display. The CPU side — the minimap, the eyedropper, the export — multiplied
the right way and disagreed with the picture next to it.

## Decision

**A picture holds its own half; each screen supplies the other.** `Source`
carries the picture's profile, its sampled curves and whether they are the sRGB
curve. The texture format is decided from the depth and the curve alone, so no
screen can disagree with the texture. The matrix is `Source::matrix_into(the
screen's primaries)`, worked out when the uniform is written.

**The uniform is rewritten for the screen about to be drawn**, as ADR 0032
already does for the encoding: `Pictures` remembers the output *and* the
primaries its uniforms are written for, and rewrites them — eighty bytes each,
a matrix of microseconds — when the next frame is for a screen that differs in
either. Primaries are compared by which `Arc` they are, which is why
`color::Displays` hands out one `Arc` per profile file and reads a file again
only when it has been written again.

**A screen's primaries are its display's profile, or scRGB in HDR.** On a
standard-range surface the pixels go to the panel as written, so they must be
in the panel's primaries. On an HDR surface they are scRGB — BT.709 primaries
by definition — and the compositor carries them onto the panel; converting into
the panel's profile there too would convert twice. One function,
`color::primaries_for`, says which, and both the frame and what the
application works out in display colours — minimap, eyedropper, passport, the
start screen's tiles — ask it.

**The profile is asked of the display the window is on**, by the device name
winit reports for the window's monitor (`MonitorFromWindow` underneath), with
a device context made for that display rather than for the driver. The main
window asks again when it crosses to another display, and when it comes back
to the front — a profile changed in Settings is noticed there, the same way a
change to HDR is. The second screen asks for its own when it opens, moves or
comes to the front.

**The matrix goes into the uniform by columns.** The shader keeps
`colour.matrix * rgb` and is always applied — the identity changes nothing,
exactly, so there is no flag to skip it. A matrix within the tolerance of the
identity is written as the identity.

## Consequences

- A picture on the sRGB curve in another space — every Display P3 photograph —
  now uses the `*Srgb` texture: the hardware decodes it, before filtering, and
  the shader does only the matrix.
- Pictures converted on the GPU change colour in this version: they are now
  what the conversion says, and match the minimap, the eyedropper and the
  export. On a display whose profile is sRGB, or with an untagged picture,
  nothing changes.
- The test that draws one picture for two displays, and the test that white
  stays white through a conversion, read back what reached the target; a layout
  test holds the Rust `ColourUniform` to the shader's `Colour` field by field.
- `NITID_SECOND_SCREEN_PROFILE=<file>` gives the stand-in second screen of
  `NITID_SECOND_SCREEN_HERE` a profile of its own, so a machine with one
  display can see the two screens converted differently; `tests/live_displays`
  runs it.
- Windows' automatic colour management for standard-range displays (ACM) is not
  detected: where it is on, the compositor may convert again after nitid.
  Whether `GetICMProfile` answers sRGB there, as it does for programs that do
  not manage colour, has not been measured.
