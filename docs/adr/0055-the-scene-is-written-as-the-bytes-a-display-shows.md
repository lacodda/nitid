# 55. The scene is written as the bytes a display shows

Date: 2026-12-29

## Status

Accepted.

## Context

The colour behind the photograph was a number in the renderer, `0.09`, meant as
nine per cent grey. The window's surface is an `*Srgb` format, which encodes
light on write, so the number was taken as light and the screen showed
`#555557`: a mid grey, where the reference layout has a near-black `#0B0E11`.
The clear colour and the shader's backdrop agreed with each other, so the tests
that compared them passed, and none asked what the display was sent.

The chrome had the same mistake in it from the other side. dowel's surfaces are
laid over the photograph at 94%, a figure read off a layout in a browser, and a
browser blends the encoded numbers. The surface blends light, where six parts in
a hundred of a white sky are brighter than the whole of a dark panel.

## Decision

- A colour the layout names is written down as its sRGB bytes. What turns it
  into light, or leaves it alone, is one function that is told the surface it
  is for: light for an `*Srgb` format and for the extended-range one, the
  encoded value for any other.
- The test reads the pixels back from a surface of each kind and compares them
  with those bytes, for the cleared window and for a transparent picture.
- The opacity of a dark panel is worked out from the layout's: the one that
  leaves of a white picture, blended in light, what the browser's blend would.
  The dimming behind a dialog is written the same way.
- `NITID_FRAME_RECORD=<file>` writes every frame out, read back from the texture
  that is about to be presented. It is the only way to see the window where a
  session has no screen, and it is what a colour is checked against.

## Consequences

- The scene is darker than in any release before v0.50.0, by a lot. That is the
  approved layout, reached for the first time.
- A panel reads as a panel over a bright picture. The Info panel no longer shows
  the sky through its rows.
- A colour written as a bare float in the renderer is a defect waiting for a
  surface of another kind; there are none left.
