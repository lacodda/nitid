---
title: Working from Explorer
description: Space on a picture in Explorer puts it on screen and Space again puts it away; "Open with nitid" on a folder walks its pictures; each format has an icon of its own; and the formats Windows cannot draw have thumbnails.
---

Most pictures are found in Explorer before they are looked at, so nitid meets
them there: a glance with the space bar, a folder opened from its menu, and
thumbnails for the pictures Windows has none for. All of it comes with
`nitid install`.

## A look with the space bar

Select a picture in Explorer or on the desktop and press **Space**: it is on
screen. Press **Space** again and it is gone, and you are back in Explorer
where you were. In between it is the viewer as ever - the arrow keys walk the
folder, the wheel zooms, `I` says what the file is.

- **Several pictures selected** are walked on their own, the way a
  double-click on them opens them.
- **One folder selected** is walked from its first picture.
- **A viewer that was already open** takes the look: the picture comes up in
  it, and **Space** sends the window back behind Explorer, keeping what it now
  shows, rather than closing it. Opened from Explorer any other way - a
  double-click, *Open with* - it is an ordinary window again, and **Space**
  steps to the next picture.
- **Home and Gallery** in Windows 11 answer like a folder. There **Space** also
  selects or unselects the file, which is Explorer's own doing; the look shows
  the file you are on either way.
- During a slideshow or a comparison **Space** is theirs, as it is anywhere
  else; `Esc` still closes the window.

The space bar stays Explorer's when it is not a look: in a name being typed -
renaming a file, the address bar, the search box - in the tree of folders on
the left, with `Ctrl` or `Shift` held, and while you are typing a file's name
to find it in the list, which Explorer does as you type. A space within a
second of a typed letter is part of the name.

The first look starts the viewer, which takes about a third of a second; with
a window already open, a look is a hand-over and the picture is there in the
time it takes to decode.

## nitid in the background

The space bar is heard by a small part of nitid that keeps running when no
picture is open. Of the keyboard it notes only whether a key was the space
bar or a character, and when - nothing typed is kept, and none of it leaves the
machine. It holds no picture and no graphics device, and it shows
itself as nitid's mark in the notification area, beside the clock - in the
overflow (`^`) unless you drag it out. Its menu has **Open nitid**, which is
the desktop shortcut, **Check for updates**, and **Quit**.

It is also what [keeps nitid up to date](/nitid/guides/staying-up-to-date/), so
after **Quit** that waits until it is running again too.

It starts when you sign in. To stop that, switch nitid off in **Settings →
Apps → Startup**, where Windows lists everything that starts with you. After
**Quit** it is back at the next sign-in, or at once with `nitid install`.
`nitid uninstall` stops it and removes the entry.

If it stops by itself, the next picture you open brings it back. What you chose
stays as you chose it: a **Quit**, or the switch in *Startup*, is not undone.

## When Space shows nothing

`nitid status` in a terminal says whether nitid is in the background, and if it
is not, why. Under that are the last eight presses of **Space** in Explorer and
what became of each:

```
$ nitid status
nitid is in the background, and Space in Explorer shows the picture. It started 3 hours ago.
This is v0.51.0, the latest 2 hours ago.

The last presses of Space in Explorer:
  a moment ago   no file was selected
  4 minutes ago  shown
```

*Settings → Updates* in the viewer says the first part too. The presses are kept
in one small file on this machine, `%LOCALAPPDATA%\lacodda\nitid\resident`,
without the name or the place of any file, and only the presses in Explorer: a
space typed anywhere else is not written down.

Only Explorer and the desktop are heard. Other file managers, and the *Open*
and *Save* dialogs of other programs, are lists of files Explorer does not
answer for.

## Open with nitid on a folder

Right-click a folder and choose **Open with nitid**: the viewer walks its
pictures, starting where its order starts - the first by name, or the newest
or the largest if you sort that way in the settings. Right-clicking the empty
space inside an open folder does the same for that folder. A folder with no
pictures in it says so, and opens the folders you have been to instead.

On Windows 11 the entry is under **Show more options** (or `Shift+F10`): the
top of that menu is kept for programs installed as signed packages.

The same works from a terminal, and handed to a window that is already open,
a folder takes it over:

```
nitid D:\Photos\2026-10-28
```

## Icons

A picture that opens in nitid has the icon of its format - PNG, JPEG, WebP, HEIC,
AVIF, JPEG XL, TIFF, BMP, GIF or SVG - in Explorer, on the desktop and in the
*Open* and *Save* boxes of other programs. From medium icons up the format is
written on it, and the *Type* column says it too, so a folder can be sorted by
it. On a thumbnail the same icon is the small one in the corner.

Windows draws a file with the icon of the program you chose for it. A format
something else opens keeps that program's icon until you
[choose nitid](/nitid/getting-started/) for it.

If you chose nitid for a format in v0.51 or earlier, its files open as before and
keep nitid's own icon, one for every format. To get the new ones, choose it
again: right-click a picture, *Open with* → *Choose another app*, pick the entry
called just **nitid** and press *Always*. The other one, *nitid (one icon for
every format)*, is the choice you already have. Once for each format.

## Thumbnails

Explorer draws a thumbnail only for a format Windows has a codec for, and shows
an icon for the rest. nitid draws what is missing on your machine, among:

- **JPEG XL** - `.jxl`
- **HEIC** - `.heic` `.heif` `.hif`, what a phone photographs in
- **AVIF** - `.avif`
- **SVG** - `.svg`

Which of them that is depends on what you have installed from the Store, so
`nitid install` asks Windows to decode a small picture in each, takes over the
ones it cannot, and says which those were. An update asks again. A type another
program already draws is left to that program, and everything else - JPEG, PNG,
WebP and the rest - stays with Windows, which draws it well.

A thumbnail is the picture the right way up and in sRGB, converted from the
colours the file states: Explorer manages no colour itself. An SVG is drawn at
the size Explorer asks for rather than enlarged from a small one.

A file in a folder is one nobody has chosen to open, so the part Windows loads
reads none of it. It passes the file's bytes to nitid, which hands them to the
same sandbox [the heavy formats decode in](/nitid/reference/formats/) - no
network, no files, a limit on memory and time - and what comes back is the
thumbnail. None of nitid is loaded into Explorer itself; Windows keeps such
handlers in a process of their own. See
[ADR 0049](https://github.com/lacodda/nitid/blob/main/docs/adr/0049-explorers-thumbnails-come-from-a-thin-dll.md).

Explorer remembers the thumbnails it has drawn. If a folder goes on showing
icons it showed before nitid was installed, **Disk Cleanup → Thumbnails** makes
it forget them.
