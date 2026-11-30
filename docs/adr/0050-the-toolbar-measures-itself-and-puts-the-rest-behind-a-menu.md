# 50. The toolbar measures itself and puts the rest behind a menu

Date: 2026-11-30

## Status

Accepted.

## Context

The toolbar carries every action a hand on the mouse reaches for, laid out from
the right so the actions get their room first and the trail of folders on the
left gives way. By v0.36 the actions took about 855 logical points, and a
1280-pixel window at 150% scaling is 853 across: the back button was already
past the left edge, under the mark and the name. Three actions added since -
the slideshow, the other display and printing - got no button at all, because
there was nowhere to put one.

Two ways out were on the table: an overflow menu, or icons instead of words.
Icons shrink the bar once and run out again with the next button, and an icon
for "Marked" or "Clip" is a picture of a word nobody can read.

## Decision

**The groups that do not fit go behind a `…` button, whole and from the end.**
What stays on the bar is a leading run of the groups in their written order, so
the bar still reads left to right as written; a smaller group after one that did
not fit goes too. The last group - full screen, the settings and the key list -
never goes: it is where a person who cannot find a button looks next. The menu
shows the hidden groups in the same order and separation, each item with the
key its hint names and the on/off state of a toggle; a dead action is greyed,
not left out, as it is on the bar.

**The widths are measured with the widgets themselves.** Each group is laid out
once more in a child `Ui` that is a sizing pass, invisible and clipped to
nothing, and its width read back; so are the separator, the `…` button and the
mark and the name, which are the part of the identity that never gives way.
Clipped to nothing because an invisible widget still takes part in egui's hit
test, and a measured copy of a button lying over the real one would take its
pointer. An estimate from the font was the alternative and was refused: it is a
second copy of egui's padding and spacing that drifts the first time either
changes, and the bar would overflow again without anything failing.

**What fits depends on the window and on nothing being shown.** The one button
whose label changes - the backdrop: scene, checker, black, white - keeps the
width of its widest label, measured the same way. Otherwise walking the
backdrops with `B` could push a group into the menu and back at a width near
the edge, and the bar shifted under the pointer with every press as it did
before.

**While the menu is open, the toolbar stays.** The bar appears for a pointer
near the top of the window and goes when it leaves; the menu hangs below it,
so reaching into the menu would take the bar away and the menu with it. A menu
closed below the bar - by a click or by `Esc` - lets the bar go from where the
pointer was last seen, and `Esc` closes the menu before the viewer hears it:
to the viewer a bare `Esc` ends the program.

**The trail gives way entirely when it has to.** With the bar now filled up to
the name, a narrow window leaves the trail no room, and it turned out it had
never been cut short at all: a label in a row extends its text unless told to
truncate, and replaces the wrap a `LayoutJob` carries with that, so the
truncation set on the job was dropped and a long name ran on under the
buttons. The label now truncates itself, and below 80 points the trail is left
out rather than drawn as an ellipsis and two letters.

**The bar's glyphs are held to the fonts carried.** egui 0.37 moved its emoji
faces behind the `monochrome_emoji_fonts` feature; nitid kept only
`default_fonts`, and from v0.40 the full-screen and settings buttons - the two
that never leave the bar - were empty boxes. The feature is on, at about 740
KB of fonts, and a test asks egui's fonts for every label the bar can show.

**A button that stands for a chord says so.** The toolbar presses keys rather
than doing things (the key handler is the one implementation); printing is
`Ctrl+P`, which a bare key cannot say, so a button now names a `Press` - a key,
bare or with Ctrl - and the test that holds hints against keys reads `Ctrl+` as
part of the key.

## Consequences

- At 1280 pixels and 150% the picture panels and the slideshow, display and
  print group are in the menu; at 1600 points nothing is.
- The bar lays out each group twice a frame it is shown. It is a few dozen
  buttons, measured in microseconds, and only while the bar is down.
- `every_toolbar_action_is_reachable` walks every button in the bar's own list
  at 853 points, pressing it on the bar or choosing it from the menu, and fails
  unless both ways were used; `no_button_runs_under_the_name` holds the
  identity clear at widths from 360 to 1600 points.
