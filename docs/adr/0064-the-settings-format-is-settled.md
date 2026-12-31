# 64. The settings format is settled

Date: 2026-12-31

## Status

Accepted. Amends [ADR 0022](0022-settings-are-plain-lines-that-survive-both-directions.md),
which stands in all it says of the format.

## Context

1.0 promises that a viewer made the default one goes on working the way it was
set up. The file behind that has been read and written since v0.11, and nobody
had said that a line of it would mean the same a year on, nor what the lines
are: the documentation called it "repairable by hand" and listed none.

Looked at for that promise, three ways of losing a setting were left in it.

- ADR 0022 keeps a *key* another version wrote. A *value* it did not: an order
  this version does not know was read as the default and written back as one.
- The viewer wrote the file whole, from what it held since it started. A line
  repaired by hand while it was open, and a setting changed in a second viewer,
  were undone when it closed.
- It wrote over the file in place. A process that ended half way through left a
  piece of one.

## Decision

**What a line means today it means in every 1.x.** Keys are added; none is
renamed, removed, or given another meaning or other words. A text in
`src/config.rs` holds every line as v0.51 writes it, to be read and written
back the same, and is not to be edited. The lines are listed in the
documentation, and a test holds the page to the program.

**A viewer writes the lines it changed.** What it would have written when it
read the file is compared with what it would write now, and only the difference
goes into the file as it stands at that moment. Everything else stays to the
letter: comments, order, keys and values of another version. `wallpaper.conf`
is written the same way.

**The file is replaced in one step**, from a complete one beside it.

## Consequences

- A setting whose meaning has to change gets a new key, and the old one goes on
  being read.
- A value nobody understands stays in the file until the setting is changed.
  It is read as the default, as before.
- A file that is not text is left as it is, and settings are not kept until
  somebody looks at it.
