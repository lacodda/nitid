# 66. Each format is a file type of its own

Date: 2027-01-01

## Status

Accepted.

## Context

Every picture nitid opened by default had nitid's own icon in Explorer, on the
desktop and in the *Open* box of every program: a PNG, a JPEG and an SVG side by
side were three of the same, and the *Type* column called all of them "Image".
The line has an icon for each format now, and this is about Windows drawing it.

Where Windows takes a file's icon from was asked of Windows, on 2027-01-01, on
Windows 11 build 26300, with extensions made up for it:

| Where the icon is written | What is drawn |
| --- | --- |
| `DefaultIcon` of the type (the ProgID) that opens the file | that icon |
| `SystemFileAssociations\.ext`, the type having one too | the type's |
| `SystemFileAssociations\.ext`, the type having none | the program's |
| the extension's own key, the type having none | the program's |

So the icon is the type's and nothing else's. nitid registered one type,
`lacodda.nitid.image`, for everything.

The other thing that was asked is what a person's choice of default program
hangs on. Windows signs it against the type's name:

- a type taken off the extension's `OpenWithProgids` and still registered stays
  in force - thirty types of other programs on the same machine are like that;
- a type that is not registered any more is passed over, and the file opens in
  whatever comes next.

## Decision

**A type for each format**: `lacodda.nitid.jpg`, `lacodda.nitid.png` and so on,
each with its name ("PNG image"), its icon and the same command. The names and
the numbers never change.

**The icons are inside the programs**, as resources 101 to 110. A copy out there
takes two files out of the release that replaces it (ADR 0043), so a folder of
`.ico` beside them would reach nobody who already has nitid. It costs each
program 370 KB out of 27 MB.

**The type's icon is also its overlay** (`TypeOverlay`), the small one in the
corner of a thumbnail. Unsaid, Windows puts the program's there.

**The old type stays where it is found, and only there.** Whoever chose nitid
before chose `lacodda.nitid.image`, and it goes on opening their pictures with
the one icon it had. It is off every "Open with" list, and two things let nitid
be chosen again: Windows lists one entry for each path to a program, so the old
command spells the path as `...\nitid\.\nitidw.exe`, and the old entry has a
name of its own, "nitid (one icon for every format)". `nitid install` says
which extensions that is about.

Considered and refused:

- **An icon handler.** A DLL that Windows asks for the icon of each file would
  have given the new icons to the old type at once, with nobody choosing
  anything. Windows loads one into Explorer and into every program with an
  *Open* box - unlike the thumbnails' (ADR 0049), which runs in a host of its
  own - and asks it about every file of a folder. In a program run as
  administrator, which does not read one person's registration of a DLL, there
  would be no icon at all. ADR 0042 and ADR 0049 kept nitid out of Explorer for
  less.
- **Taking the old type away.** Windows would open the pictures of everybody who
  chose nitid in something else, after an update nobody asked for.
- **Choosing nitid again by ourselves.** Windows signs the choice so that no
  program can.

## Consequences

An icon follows the program a person chose: for a format another program opens,
it is that program's.

A new format takes a line in `src/install/file_icons.rs`, a picture beside the
others and a place in the test that lists the names.

An older release installed over this one leaves the new types registered and has
no icons under those numbers: pictures open, with a blank page for an icon,
until this version or a later one is back.

`tests/live_install.rs` holds what is written and that the program has every
picture under its number; `tests/live_update.rs` holds an earlier choice across
an update; and `tools/check-file-icons.ps1` asks Windows, on every push and on
the clean machine a release is rehearsed on, what it draws for each and that
both entries can be chosen.
