# 41. The space bar in Explorer is heard by a resident

Date: 2026-10-29

## Status

Accepted. Builds the resident ADR 0038 put off.

## Context

v0.41 brings the glance macOS calls Quick Look to Explorer: a picture
selected there, the space bar, and it is on screen; the space bar again, and
it is gone. The plan said a resident process already existed to hear the key.
It did not — ADR 0038 says so, and puts the resident off until a second thing
needed one, "with a tray, a way to be told to go and a start at logon".

This is the second thing. A key pressed in Explorer has to be heard while no
viewer is open, and a viewer is a process that ends with its window
(ADR 0016).

## Decision

**A resident: `nitidw.exe --resident`.** Started at sign-in by an entry under
`HKCU\...\CurrentVersion\Run` that `nitid install` writes, and by the install
itself. It holds no visible window, no graphics device and no picture. One per
session, by a `Local\` mutex: a second one started beside it leaves at once.
It is told to go by `WM_CLOSE` to its hidden window — `nitid install` does
that before replacing the executable it runs from, then starts the new one;
`nitid uninstall` does it before taking anything away.

**An icon in the notification area**, with *Open nitid* and *Quit*. It is how
someone who did not ask for anything in the background sees that something
is, and makes it go. Whether it starts at sign-in is not a setting of ours:
Windows lists the entry in *Settings → Apps → Startup*, with a switch, and
that is where a person looks for it.

**The key is read by a low-level keyboard hook on a thread of its own, and
never swallowed.** Explorer keeps its space bar, which on a selected file does
nothing. Swallowing it would mean asking Explorer what is selected inside the
hook, and a hook that waits on another process is one Windows removes without
a word once it has been slow a few times. So the hook decides only what the
keys decide — a bare space, pressed rather than repeated, not within a second
of a typed character (Explorer's list finds a file by its name as it is
typed, and "my photo" has a space in it) — and posts that to the resident's
window. `Ctrl+Space` and `Shift+Space` are Explorer's.

**The selection is asked of Explorer, not read off the screen.** The window in
front must be a folder window (`CabinetWClass`) or the desktop (`Progman`,
`WorkerW`), and the keyboard must be in its list of files — a `DirectUIHWND`
or `SysListView32` inside `SHELLDLL_DefView`, which leaves out a rename, the
address bar, the search box and the tree of folders. (Home and Gallery are
drawn another way: see the amendment below.) Then `ShellWindows` gives
the folder window's browser — the tab on top, in Windows 11, matched by its
`ShellTabWindowClass` — or the desktop's, and its `IFolderView` gives the
selection as shell items with paths. Items with no path on disk are left out.

**What a look shows is what a double-click would.** One folder is walked from
its first picture (ADR 0042); otherwise the pictures selected — one opens its
folder, several walk themselves. A selection with no picture in it is not a
look.

**Explorer starts the viewer for a look, as it does for a double-click.** Only
the window in front may bring a window forward on its own say, and a program
it starts inherits that right; a program the resident starts — never in front
— opens behind Explorer with its taskbar button flashing. On the development
machine `ForegroundLockTimeout` is at its maximum, and measured there neither
`SetForegroundWindow` after winit's press of Alt nor after `AttachThreadInput`
brings a window forward. So the resident asks the window in front to start
`nitidw.exe --peek` with the paths, through the shell object behind its view
(`GetItemObject(SVGIO_BACKGROUND)` as `IDispatch`, then
`IShellFolderViewDual::Application` → `IShellDispatch2::ShellExecute`), and
Explorer starts it as its own. That process is then exactly a double-click's:
with no window open it becomes the window; with one open it hands the paths
over down the instance pipe — whose message now says what is asked, an open or
a look (protocol version 2) — and hands the foreground right on with them
(ADR 0016). A selection too long for a command line, or an Explorer that will
not start it, is handed over by the resident itself, shown if behind.

**The space bar ends a look, and how depends on how it began.** A window the
look started closes. A window that was already open goes back behind the
window that asked, keeping what it now shows. A window handed a file any other
way — a double-click, "Open with" — is the person's from then on, and the
space bar walks it again. A slideshow and a comparison keep the space bar, as
they keep `Esc`: a mode answers its keys first.

**The global key stays with the viewer for now.** Moving `Win+Alt+N` into the
resident would change when it works — with no window open, too — which is the
capture tool's step to take along with its own keys, not a side effect of this
one.

## Consequences

`tests/live_shell.rs` runs the real binaries: a look the space bar started
ends with its window, a look at a window that was open leaves it open and
stepped nowhere, a second resident leaves, and one told to go goes. Each was
broken on purpose and the gate went red. Explorer itself cannot be driven by
the gate — its space bar takes the foreground from whoever is at the machine
— so `resident::explorer` has two live tests, run by hand. One opens a folder
window, selects a file through the automation and reads it back, and has
Explorer start a program whose arguments arrive whole; it needs no foreground.
The other brings the window in front with a click on its title bar and asks it
what the resident asks; it needs an unlocked screen, because nothing short of
input gets past the foreground lock and a locked screen takes none.
`explorer /select` was not usable to set a selection up: on Windows 11 it opens
the folder with the file focused and, measured, nothing selected.

A look from a cold start pays a cold start, about a third of a second; with a
window open it is a hand-over. Only Explorer and the desktop are heard: other
file managers, and the Open and Save dialogs, are lists of files Explorer's
automation does not reach.

## Amended in 0.51: a look that flashed, and the pages XAML draws

**A key still down when a window gets the keyboard was not pressed in it.**
winit makes up a press for every key it finds held as its window takes the
focus, so that a game knows what is down. The space bar that asked for a look
is held for a tenth of a second and the window is up in less when it was
already open, so the look was ended by the press that began it: a window that
came and went. The viewer now counts a press only when it saw the key go down
while it had the keyboard, and hears a held key from before as nothing until it
is let go (`held`).

**A press is asked about in the window it was made in.** The hook hears the
press that ends a look as well. By the time the resident asked who was in
front, the viewer could be gone and Explorer back with its file still selected,
and the look returned. The hook now sends the window in front along with the
press, and the resident answers only for that one.

**Home and Gallery are lists of files too.** Windows 11 draws them in XAML: the
window with the keyboard is an `InputSiteWindowClass` inside the same
`SHELLDLL_DefView`, and `IFolderView` answers for them as for any folder.
Two things are their own. A box for typing in them is not a window, so what has
the keyboard is asked of UI Automation. And their space bar is not idle: it
selects the file under the keyboard or takes it out of the selection, at once,
so whether the file pressed on is among the selected ones is a race. The file
under the keyboard is therefore always part of the answer, and comes first.
Nothing in a row says which file it is but its name, and Home can show two of
one name; Gallery numbers its rows, and on Home the rows of that name are
counted. A page that has drawn only some of the rows of a name does not say,
and what is selected answers alone.

`resident::explorer` has a third live test, run by hand: it opens both pages of
the machine it runs on, gives a dozen rows the keyboard in turn and asks which
file it is, before the page hears a space and after. It prints how many were
right and no names.

**The resident leaves word of itself.** It has no window to say no in, so a
press that showed nothing looked the same whatever the reason: "sometimes it
works" was all anybody could report. It now keeps one small file beside the
updater's: when it started and as which version, how it ended, why it cannot
hear the keyboard if it cannot, and what became of the last eight presses in
Explorer. `nitid status` and *Settings → Updates* read it. No path and no file
name goes in, and a press anywhere but in Explorer is not written down at all:
every space typed on the machine passes the hook, and when somebody types is
nobody's business.

**A resident nobody sent away comes back.** A viewer with its first picture on
screen looks, on a thread of its own, whether the resident is there. Gone
without a word, gone with the last session, or stopped by an install that did
not start it again, it is started. *Quit* on its icon, Windows' switch for
what starts at sign-in and an entry taken out are a person's choices, and
opening a picture does not undo them. Explorer starts it, not the viewer: a
viewer started from an elevated terminal, or from a program whose job object
ends its children with it, would hand both on. In the two minutes after an
install or an update stopped it nothing is started, for the files are being
replaced.

**The hook is put in place anew every minute.** Windows takes a hook out
without a word once it has been late a few times, which on a busy machine is
nobody's fault, and there is no asking whether it has. A new one costs nothing
and takes the old one's place from inside the loop that serves both, so no key
is missed or heard twice.
