# 54. A pin starts the windowed viewer

Date: 2026-12-13

## Status

Accepted. Settles what ADR 0045 left open in its second consequence.

## Context

nitid is two executables (ADR 0004): `nitid.exe` for a terminal, `nitidw.exe`
for everything else. Both name their process `lacodda.nitid` (ADR 0045), so
they are one taskbar button. But the taskbar starts a pin with the executable
of the window it was made from: a window opened from a terminal belongs to
`nitid.exe`, and a pin made from it opened a console beside the viewer on every
start.

A window can tell the shell how it is started again, in properties of its own
read through `SHGetPropertyStoreForWindow`:
`System.AppUserModel.RelaunchCommand`, with
`RelaunchDisplayNameResource` and `RelaunchIconResource` beside it. The shell
reads them only from a window that carries `System.AppUserModel.ID` itself, and
asks for all of them to be taken off before the window is destroyed.

## Decision

- **The main window says it is started by `nitidw.exe`**, quoted, with no
  arguments - a pin opens on the start screen, as one made from Explorer does.
  The pin is called "nitid" and shows the first icon in `nitidw.exe`'s
  resources, the mark. The window also carries `lacodda.nitid` as its own id:
  the name its process already goes by, so its button does not move.
- **Said with the Jump List, after the first frame** - never in front of the
  picture - and only when `nitidw.exe` is beside the running binary: a pin
  that starts nothing is worse than one that flashes a console. A failure is
  printed and passed over; the viewer is no worse for it.
- **Taken back as the loop finishes**, while the window is still there:
  `taskbar::Relaunch` clears the four properties when it is dropped, and the
  viewer drops it in `exiting`, before the window goes.
- The window on another display skips the taskbar and says nothing.

## Consequences

- A pin made from a terminal's window before this version still points at
  `nitid.exe`. The shell copied the command when it was pinned; unpinning and
  pinning again fixes it.
- `tests/live_shell` reads the properties of a window the console binary
  opened from another process, the way the shell does, and a unit test holds
  that dropping `Relaunch` leaves none of them on a window.
