# 57. The interface has icons, and dowel's controls

Date: 2026-12-29

## Status

Accepted. Follows ADR 0050 (the toolbar measures itself) and ADR 0052 (the theme
comes as dowel's own Rust).

## Context

The toolbar was words and font glyphs. Words had run out of room: at 1280 points
half of the actions were behind the `…` button. The rest of the interface was
egui's own controls in dowel's colours, so a dialog of nitid's and a dialog of
any other product of the line had the same palette and nothing else in common.

egui can draw an SVG through `egui_extras`, which brings an image loader and a
texture for each picture and size. The icons are about forty line drawings in
one colour.

## Decision

- The icons are outlines in a 24-unit square, one stroke wide, kept in the
  source as the SVG they are drawn in. `resvg`, which already opens SVG files,
  draws them: once for each size in device pixels, when something is about to
  show the icon, as a white mask that takes the colour of the control it is on.
- Tests draw every icon at every size it is used at and insist that it stays
  inside its square and that no two look alike.
- Every button has a name, which is what the hint under the pointer says beside
  its key and what a screen reader is told.
- The controls are drawn by `controls.rs` in dowel's forms: icon buttons,
  segments, checks, menu lines, chips, fields and the dialog. The rest of the
  interface asks for them and never for a colour or a corner. The gate that
  refuses a colour written by hand covers the file.
- What a dialog has in common with every other lives in one function: the title,
  the cross, the edge under them, and whether the picture behind it waits.

## Consequences

- At 1280 points every action is on the bar.
- What does not fit is left out whole. The status line drops facts from its end
  and then the beginning of the name; the comparison's strip drops the sides,
  then the sizes; nothing is drawn over anything else. A test walks the widths.
- A new control is written once, in one file, and has to be drawn there. egui's
  own are used for what has no counterpart in dowel: the slider and the text
  field's editing.
