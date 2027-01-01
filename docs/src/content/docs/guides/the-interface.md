---
title: The interface
description: The status line, the toolbar and the key sheet - none of it in front of the photograph.
---

The chrome is not there while you are looking at a photograph. There is a
status line along the bottom saying what is on screen — the file, where it sits
in the folder, its size, format, bit depth, what the colour transform is doing,
and the zoom, along with any mode that changes what the keys do: a comparison,
a slideshow and its pace, the picture being on another display, the folder
being followed, a name pattern or the marks narrowing the walk — and
everything else appears when you reach for it.

![The toolbar down over a photograph of a white ibis: the mark and the file on the left, the actions as icons across the rest, and the status line along the bottom](/nitid/screens/window.webp)

Move the pointer to the top of the window and a toolbar comes down. It is the
top bar every product of the lacodda line opens with: the mark and the name on
the left — a click on them opens the start screen, as `O` does (see
[Where you left off](/nitid/guides/where-you-left-off/)) — then where the file
lives as a trail of folders — the ones nearest
the file stay when the window is narrow, a narrower one leaves the trail out
for the buttons, and the full path is in its tooltip —
and the actions on the right: step
through the folder, zoom, fit, actual size, turn, the backdrop, the zoom lock,
the marks and the comparison, the Info panel, the histogram, the clipping
zebra, the eyedropper, a slideshow in order or shuffled, the other display,
printing, and full screen, the settings and the keys. The buttons are icons:
rest the pointer on one and it says what it does and which key does the same. It
carries nothing the keyboard does not, except the ways to split the window
while two pictures are compared. Press `?` for the full list.

**A narrow window keeps every button.** When the actions do not fit beside the
mark and the name, the last groups go behind a `…` button at the right, whole
and in their order, and come back as the window widens. The menu shows each button's key beside it,
and the state of the ones that switch something on. Full screen, the settings and the key list never go
into it: they are where you look when a button is not where you expected.
While the menu is open the toolbar stays down, wherever the pointer goes; a
click or `Esc` puts it away, and `Esc` then does nothing else.

**Set to stay, it has room of its own.** With the toolbar on *always* in the
settings the picture is fitted below it, and nothing of the photograph is
hidden; the status line on *always* gets its room at the bottom the same way. A
toolbar that comes and goes is drawn over the picture instead, so that the
picture does not move each time you reach for it.

**The status line gives way too.** In a narrow window the facts leave from its
end, whole, and then the name gives up its beginning. Nothing is drawn over
anything else.

## The picture's menu

A right click on the picture opens what can be done with the file, each line
with the key that does the same:

- **Open with** — the program that edits it, the ones set for `Alt+1`-`9`, or
  *Choose a program…*, which is Windows' own list;
- **Show in Explorer**, with the file selected;
- **Copy image** and **Copy as path**, the path in quotes, ready for a terminal;
- **Sort order**, **Compare with next**, **Set as desktop picture**;
- **Delete**, to the recycle bin.

The arrow keys and `Enter` walk it; `Esc` or a click elsewhere puts it away and
does nothing else.

## The order of the folder

The count in the status line — `17 of 248` — is a button. It opens the order the
arrow keys walk the folder in: by name, date modified, date created or size, and
either way round. `A` takes the next of them without opening anything, and
`Shift+A` turns the direction round; a message says what the order is now.

The picture on screen stays where it is and its neighbours change. The order is
one for all folders and is remembered, so an arrow key means the same thing
wherever you are. See
[ADR 0056](https://github.com/lacodda/nitid/blob/main/docs/adr/0056-the-order-of-a-folder-is-one-choice-for-all-of-them.md).

<!-- historical versions -->
**It is not on the way to the picture.** The first frame is the photograph
alone; the interface is laid out after it and reaches the screen on a later
frame. Measured on the installed v0.48.0 with a 12-megapixel JPEG, the layout
began 7 to 11 milliseconds after the first pixels and the chrome was on screen
104 to 173 milliseconds after them. The order is held by a test rather than by
intent, and the numbers are a measurement of one release on one machine, not a
promise. The startup promise is unchanged: first pixels in 407 to 509
milliseconds on the same file that took 489 to 528 before the interface
existed.
<!-- /historical versions -->

## Light, dark and the line's colours

The chrome follows Windows: a light theme when apps are set to light, a dark
one otherwise, switching the moment the setting changes. Both are the colours
of [dowel](https://github.com/lacodda/dowel), the design system the line's
products share, resolved for nitid's cyan — the same surfaces, lines, text
greys and control radius as the rest of the line. With a contrast theme on in
Windows (Settings → Accessibility → Contrast themes), the chrome takes dowel's
higher-contrast palettes instead: firmer lines and edges, darker or lighter
secondary text. The change shows the next time the viewer comes to the front.

The letters are the line's too: Segoe UI Variable Text, or Segoe UI where
Windows has no variable Segoe UI, and Cascadia Code, or Consolas, for anything
measured. They are Windows' own fonts, read from its font folder on a thread
of their own while the window comes up and handed to the interface when it is
first drawn, so reading them costs the picture nothing. A glyph those fonts do
not have is drawn by the ones nitid carries. See
[ADR 0053](https://github.com/lacodda/nitid/blob/main/docs/adr/0053-the-line-typefaces-are-read-from-windows-beside-the-startup.md).

The buttons, menus and dialogs have dowel's forms as well as its colours, and a
screen reader is told what each one is called and how it stands. See
[ADR 0057](https://github.com/lacodda/nitid/blob/main/docs/adr/0057-the-interface-has-icons-and-dowels-controls.md)
and
[ADR 0058](https://github.com/lacodda/nitid/blob/main/docs/adr/0058-the-window-answers-a-screen-reader.md).

Two things are deliberately not themed. The scene behind the photograph is the
same near-black in both themes, because what is lit should be the picture. And
marks drawn on the photograph — the crop frame, the
eyedropper — stay black and white, the way a camera's focus frame is, so they
read on any picture.

There is still no splash screen: the window stays hidden until the first frame
of the photograph is ready.

Drawing it correctly on an HDR surface took a detour worth knowing about. egui
picks how to encode its output from whether the target is an sRGB format, and
the extended-range surface is not one — drawn straight onto it, a mid grey came
out 2.35 times too bright. So egui draws into an sRGB texture of its own and a
shader of nitid's composites that onto the surface, asking the same question
the image shader asks. The interface also stops at SDR white: a toolbar pushed
into the display's headroom would compete with the photograph. See
[ADR 0017](https://github.com/lacodda/nitid/blob/main/docs/adr/0017-the-interface-is-composited-through-our-own-shader.md).

Nothing here polls. A frame is laid out only when it would look different from
the last one, and the only things that ask the loop to wake are a message while
it is fading and a hint that is about to come up.

## What the file says


Press `I` and a panel comes down the right-hand edge with everything the file
has to say: its size, format, bit depth and colour, its weight on disk and
where it lives, and — for a photograph — what the camera wrote. Make and model,
lens, shutter speed, aperture, ISO, focal length with its 35 mm equivalent, and
when the picture was taken. A photograph carrying GPS gets its coordinates.

It is an overlay, so the picture keeps its framing while the panel is up.

**Every row copies its value when clicked.** A lens name, a shutter speed or a
coordinate is nearly always wanted somewhere else — a caption, a search, a map
— and reading it off the screen to type it back in is the part that wastes the
panel.

Values are shown the way a photographer reads them, not the way the standard
stores them: `1/250 s` rather than 0.004, `f/2.8` rather than 28/10. A maker
that repeats itself in the model is printed once.

The coordinates stay on your machine. nitid does not open a map, or ask any
service where a photograph was taken — a viewer that reached out to place your
pictures would be telling somebody else where you have been.
