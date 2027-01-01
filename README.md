<p align="center"><img src="https://github.com/lacodda/nitid/raw/main/assets/banner.svg" alt="nitid - a fast image viewer with honest color" width="720"></p>

> Double-click a file and the picture is already there - in the colours the photographer chose, with the headroom the display was bought for.

<p align="center">
  <a href="https://github.com/lacodda/nitid/releases/latest"><img src="https://img.shields.io/github/v/release/lacodda/nitid?style=flat-square" alt="Release"></a>
  <a href="https://github.com/lacodda/nitid/actions"><img src="https://img.shields.io/github/actions/workflow/status/lacodda/nitid/ci.yml?style=flat-square" alt="CI"></a>
  <a href="https://github.com/lacodda/nitid/blob/main/LICENSE"><img src="https://img.shields.io/github/license/lacodda/nitid?style=flat-square" alt="License"></a>
</p>

<p align="center"><img src="https://raw.githubusercontent.com/lacodda/nitid/main/docs/public/screens/window.webp" alt="nitid with a photograph of a white ibis on a branch against a blue sky: the toolbar along the top - the mark, the folders and the file on the left, then icons for stepping, zoom, turning, the marks, comparison, the reading tools, the slideshow and the other display - and the status line along the bottom saying the file, its place in the folder, its size, format, depth, that its colour is converted, and the zoom" width="880"></p>

## Why

Opening an image should not be an event. Most viewers make it one: a white
flash, a spinner, a second of nothing while a 24-megapixel JPEG decodes. And
when the picture finally lands, the colours are often not the ones in the
file - the profile it carries was ignored, so the same photograph looks
oversaturated here and correct in the editor it came from.

nitid closes both. The embedded thumbnail is on screen in single-digit
milliseconds while the full image decodes behind it, and the file's colour
profile is converted against the display's own profile in the shader, every
frame, for free. On an HDR display the output is extended-range linear light,
so highlights drive the headroom instead of clipping at white.

`nitid` is Latin for *clear, bright, sharp* - the name describes the
difference, not the function.

## What you get

- **The picture before the decode finishes.** Thumbnail first, full image
  behind it, neighbours prefetched - arrow keys never wait.
- **Colours that mean something.** ICC on the GPU; a file with no profile is
  passed through untouched, exactly as every browser shows it.
- **HDR that follows the display.** Turn it on or off in Windows and the
  surface is reconfigured without a restart.
- **Every modern still format**, decoded in pure Rust - JPEG, PNG, WebP, JPEG
  XL, HEIC, AVIF, SVG, GIF, BMP, TIFF - and the animated ones play.
- **Tools for reading a picture**, not just looking at it: histogram, loupe,
  clipping warning, an eyedropper that reads in the file's terms and the
  display's.
- **Two frames at once.** `V` pins one and walks the rest of a burst beside it
  with the zoom in step, `Shift+V` blinks the two in one place, and a strip
  under them says what the camera did differently - in stops and in fractions of
  a second.
- **Everything under the hand.** A toolbar of icons that names each key, a right
  click for what can be done with the file - open with, show in Explorer, copy as
  path - and `A` to walk the folder by name, date or size, either way round.
- **A show for the room.** `S` runs the folder as a slideshow, `Shift+S`
  shuffled like a deck, and `D` puts the picture on a television or a
  projector while the laptop keeps its window - in HDR there if the television
  has it.
- **A folder that keeps up.** Pictures written into the open folder join the
  walk as they land, and `N` puts each new render, generation or tethered shot
  on screen the moment it arrives - narrowed to `*.png` by `Ctrl+F` if you
  like. `Shift+W` feeds the desktop's picture from the folder on a schedule,
  newcomers first.
- **A print in the colour you see.** `Ctrl+P` opens the Windows print dialog,
  preview and all; the page gets the picture as it is on screen - turned,
  converted, whole on the sheet or filling it.
- **A copy without the camera, the date and the place.** `Ctrl+M` strips EXIF,
  XMP and IPTC by not copying them - no encoder runs, so the photograph you send
  is the photograph you took.
- **A console for scripts.** `nitid info` says what a picture is (below), and
  `nitid convert *.heic --to jpeg` writes a phone's pictures again with their
  colour profile, their date and the right way up, replacing nothing.
- **Where you left off.** Started from its icon, nitid opens on the folders
  it has been to, each tile the picture you stopped at; a right click on its
  taskbar button lists the same folders, and `O` brings them up over a
  picture. `Win+Alt+N`, pressed in any program, puts the newest picture from
  them on screen - the screenshot you just took.
- **A glance from Explorer.** `Space` on a picture selected in Explorer puts
  it on screen and `Space` again puts it away; *Open with nitid* on a folder
  walks it from the first picture; each format nitid opens has an icon of its
  own; and JPEG XL, HEIC, AVIF and SVG get thumbnails on a machine without their
  codecs, read in the sandbox. A second picture opened goes to the window already
  open.
- **Nothing about you leaves the machine.** Once a day nitid asks GitHub whether
  there is a newer release and installs it in the background - switch that off
  in Settings and it asks nobody anything. The process that decodes the heavy
  formats has no network in either direction.

## A day in the life

```console
$ nitid white-ibis.jpg
```

<!-- historical versions -->
A 30-megapixel photograph is on screen in about a quarter of a second, counted
from the moment Windows makes the process. Run with `NITID_STARTUP_REPORT=1` and
it says so for your own machine - here v0.51.0 on a laptop's integrated
graphics:
<!-- /historical versions -->

```
nitid: window created at 70.7 ms
nitid: gpu ready at 210.6 ms
nitid: thumbnail up at 222.3 ms
nitid: first pixels in 247.0 ms
```

That order is held by `tests/startup.rs`, so a change that puts a full decode
back on the startup path fails the build rather than quietly costing a tenth of
a second.

From there, arrow keys walk the folder, `?` shows every key, `I` says what the
file says about itself, `H` draws a histogram of its own values, and `C` reads
the pixel under the pointer in both the file's terms and the display's.

`P` and `X` mark a picture as kept or rejected while you go through a shoot,
and `M` then walks only the ones you marked. When two frames of a burst are
too close to call, `V` puts them side by side and `Enter` keeps the better one
pinned while you walk the rest:

<p align="center"><img src="https://raw.githubusercontent.com/lacodda/nitid/main/docs/public/screens/compare.webp" alt="Two frames of a burst side by side, a snowy egret catching a fish: the pinned frame on the left, the next one on the right, and under them a strip that names the two and says what differs - the shutter a third of a stop faster, the aperture a third of a stop smaller, 31 seconds later - and what they share" width="880"></p>

The same reading is there for a script, without a window:

```console
$ nitid info snowy-egret-3.jpg
snowy-egret-3.jpg
  Size         6720 x 4480
  Format       JPEG
  Depth        8-bit
  File         5.3 MB

  Colour
  Profile      sRGB IEC61966-2.1
  Primaries    sRGB
  Transfer     sRGB curve
  ICC          version 2.1, display profile for RGB, perceptual intent

  Camera
  Camera       Canon EOS 5D Mark IV
  Lens         EF500mm f/4L IS II USM +2x III
  Exposure     1/1600 s
  Aperture     f/20
  ISO          2500
  Compensation −0.3 EV
  Focal length 1000 mm
  Taken        2019-09-25 11:31:00.32
```

## Install

In PowerShell:

```
irm https://raw.githubusercontent.com/lacodda/nitid/main/tools/install.ps1 | iex
```

This installs nitid to `%LOCALAPPDATA%\Programs\nitid` from the latest
release, registers the file types it opens, *Open with nitid* on folders and
thumbnails for what Windows cannot draw, puts it on your `PATH` and starts it in
the background for Explorer's space bar - no administrator, nothing outside your own user account. From then on it
keeps itself up to date; `nitid uninstall` removes all of it.

Windows keeps the choice of default application to itself, so after installing,
pick nitid under **Open with -> Choose another app** and tick *Always use this
app*. Full instructions: [Getting Started](https://lacodda.github.io/nitid/getting-started/).

## Status

v0.51.0, in daily use on Windows. Startup, colour and HDR hold end to end, and
every modern still format opens. It is before 1.0: keys and settings can still
move between versions, and it keeps itself up to date as they do. What landed
in each version: [CHANGELOG](https://github.com/lacodda/nitid/blob/main/CHANGELOG.md).

## Documentation

**[lacodda.github.io/nitid](https://lacodda.github.io/nitid/)** - keys, formats,
colour and the decisions behind them. Architecture decision records are in
[`docs/adr/`](https://github.com/lacodda/nitid/tree/main/docs/adr).

Building it yourself: [CONTRIBUTING.md](https://github.com/lacodda/nitid/blob/main/CONTRIBUTING.md).

## License

MIT (c) [Kirill Lakhtachev](https://lacodda.com). The photographs in the
screenshots are NASA's (Glenn Benson, Ben Smegelsky, Bill Ingalls), in the
public domain.
