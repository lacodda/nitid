# 60. An SVG's fonts are found by Windows' own list

Date: 2026-12-31

## Status

Accepted. Shortens the slowest case [ADR 0049](0049-explorers-thumbnails-come-from-a-thin-dll.md)
measured.

## Context

Text in an SVG is drawn with the fonts of the machine. `usvg` finds them through
`fontdb`, which knows one way: open every file in the font folder and read what
it calls itself. nitid did that once a process, when a document first had text
in it. A process that shows one picture pays for five hundred files to use one,
and a thumbnail is always such a process, since the decoder in its container
starts from nothing (ADR 0002). On the machine this is developed on a thumbnail
of an SVG with a line of text took 1.0 s against 0.3 s for one without, and more
after a restart, when none of the files is in memory yet.

An index of the fonts kept on the disk was the plan. It would have to be made by
somebody, checked against a folder that changes, and handed to a decoder that
may write nothing.

## Decision

**Windows already keeps the index.** The registry lists every installed font by
name with its file: the machine's under `HKLM`, a person's own under `HKCU`.
Both can be read inside the container, as the files can. So a family is looked
for in the list, and only the files the list names are opened.

**The list says which files to open and nothing else.** Weight, slant and the
family's true name are read from the file, and chosen between by `fontdb`, as
before. That is what lets the list be loose, and it is: a name on it is the
face's full one, in one language, and a face may be missing from it. A family
is looked for by the beginning of the name, then by its first word; a name that
is not in Latin letters sends for the whole folder. On this machine that finds
all 505 faces, each the same one reading everything finds, and the test that
compares the two runs on whatever machine the tests do.

**A character the font has not got is asked of Windows' own fallbacks first**,
one or two families a script, before the rest of the folder. `usvg` asks every
font in alphabetical order.

**Symbols are asked of a font without emoji.** `usvg` draws a whole run in the
first font that has all its missing characters. Segoe UI Symbol has the emoji
in black and white, so a star would have taken the colours from the emoji beside
it.

**The files are mapped rather than read**, which is a feature of `fontdb` that
was off. It alone took the whole scan from 0.7 s to 0.1 s and remains for the
cases that still need it.

## Consequences

- A thumbnail of an SVG with a line of text: 1002 ms before, 340 ms after, where
  one without text is 295. With seven scripts and an emoji: 2417 ms and 408.
- A font copied into the font folder and never installed is not found by its
  name. It could be found before.
- Text in characters its font lacks may be drawn in another font than it was.
