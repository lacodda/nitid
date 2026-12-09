# 52. The theme comes as dowel's own Rust

Date: 2026-12-09

## Status

Accepted. Supersedes the part of ADR 0030 that turned two JSON files into
constants in `build.rs`.

## Context

ADR 0030 brought the line's colours into the chrome by copying two files from
a `dowel-ui` release, a palette and a set of scales in JSON, and having
`build.rs` write them out as Rust. That was a second generator: about 150
lines that parsed colours, guessed nothing and stopped the build on anything
it did not know, kept in step with dowel's own generator by hand. When dowel
added a token, nitid's script had to learn it before nitid could use it.

From 1.0 dowel publishes the theme as Rust itself, one file per product
(`dist/rust/nitid.rs`). Its own generator writes it from `theme.css`, the same
source as the CSS the web products take, and dowel's tests compile it with
rustc. The file carries the palette in both themes, the same pair resolved for
a reader who asked for more contrast, and the scales: radius, type, weight,
motion, easing, stacking.

## Decision

- `assets/dowel/nitid.rs` is that file, copied from a release byte for byte.
  It names the release in `VERSION`, and the CI job that used to compare the
  JSON files now fetches that release and compares this one.
- `src/theme.rs` includes it inside `mod dowel`, defining the two things the
  file asks for: what a colour is (`egui::Color32`) and how one is made from
  four straight sRGB bytes. `build.rs` no longer touches the tokens, and
  `serde_json` is gone from the build dependencies.
- dowel gives a radius in fractional points and egui keeps whole ones, so a
  corner is made by `theme::corner`, which takes the nearest point. Nothing in
  the interface converts a radius by itself.
- The contrast palettes are used, not only carried. When a contrast theme is
  on in Windows (`SPI_GETHIGHCONTRAST`, the flag browsers answer
  `prefers-contrast: more` from), both themes are drawn in
  `DARK_CONTRAST_MORE` and `LIGHT_CONTRAST_MORE`. The contrast is asked when
  the interface is made and again whenever the window comes back to the
  front, which is how nitid already notices a display setting changed. It is
  kept in egui's memory beside the visuals, so the palette a widget asks for
  and the visuals egui draws it with cannot disagree.

## Consequences

- A dowel release reaches nitid as one file copied and a rebuild. What moved
  shows up as a diff of Rust constants. Going from 0.31 to 1.4 moved the
  secondary text greys and the status colours for contrast, lifted the dark
  accent for legibility, and added `edge`.
- A token dowel adds is usable the moment the file is copied: there is no
  generator here to teach.
- The tests that held the palette to nitid's accent read `PRODUCT` and
  `ACCENT` from the file and the brand colour from the soft accent, because
  dowel now lifts the solid accent on dark rather than drawing the brand
  colour as it is.
