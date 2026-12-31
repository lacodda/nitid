---
title: The settings file
description: Every line of settings.conf, what it may say, and what it says until you change it.
---

Everything in the settings dialog is kept in
`%APPDATA%\lacodda\nitid\settings.conf`, one `key = value` to a line. It is
meant to be read, copied to another machine and repaired by hand.

```
# nitid settings
wheel = zoom
order = modified
direction = descending
folder_1 = D:\Photos\Keep
```

nitid reads the file when it starts and writes a line when the setting on it
changes. What it did not change it leaves as it stands: your comments, a line of
a newer version, a value it does not understand, and whatever you wrote while it
was open. A value that makes no sense is read as the default, and a number out
of range as the nearest one in it.

**This format is settled.** What a line means today it means in every 1.x: keys
are added, and none is renamed, taken away or given another meaning.

## The window

Written when the viewer closes. Without the first two Windows chooses.

| Key | Says | At first |
| --- | --- | --- |
| `window_position` | `x, y` of the window on the desktop; negative on a display to the left or above | not there |
| `window_size` | `width, height` inside its frame | not there |
| `window_maximised` | `true` or `false` | `false` |

## Gestures

| Key | Says | At first |
| --- | --- | --- |
| `wheel` | `zoom`, or `step` through the folder; `Ctrl` with the wheel is the other one | `zoom` |
| `invert_wheel` | `true` turns the wheel round | `false` |
| `zoom_step` | how much closer one notch brings the picture, from 1.01 to 2 | `1.1` |
| `middle_toggles` | `false` takes fit and 100% off the middle button | `true` |

## View

| Key | Says | At first |
| --- | --- | --- |
| `toolbar` | `hover`, `always` or `never` | `hover` |
| `status_line` | `hover`, `always` or `never` | `hover` |
| `minimap` | `zoomed`, `always` or `never` | `zoomed` |
| `backdrop` | what shows through transparency: `scene`, `checker`, `black` or `white` | `scene` |

## Opening

| Key | Says | At first |
| --- | --- | --- |
| `opening` | `fit`, or `actual` for 100% | `fit` |
| `hold_zoom` | `true` keeps the framing across a step | `false` |
| `wrap` | `false` stops at the ends of a folder | `true` |
| `order` | what the folder is walked by: `name`, `modified`, `created` or `size` | `name` |
| `direction` | `ascending` or `descending`; without it, names from A and the rest from the newest or the largest | `ascending` |
| `split` | how a comparison divides the window: `auto`, `vertical` or `horizontal` | `auto` |
| `hotkey` | the key for the newest picture from anywhere in Windows, such as `Ctrl+Alt+F13`, or `off` | `Win+Alt+N` |
| `slideshow_interval` | seconds to a picture, from 1 to 600 | `5` |

## Colour

| Key | Says | At first |
| --- | --- | --- |
| `clip_high` | from where light counts as clipped, 0 to 1 | `0.996` |
| `clip_low` | the same for the dark | `0.004` |
| `units` | what the eyedropper reads in: `bytes`, `percent` or `hex` | `bytes` |
| `copies` | what a click with it copies: `hex` or `channels` | `hex` |
| `magnifier` | `false` puts away the pixels around the pointer | `true` |

## Sending, files and programs

| Key | Says | At first |
| --- | --- | --- |
| `send_budget_kb` | the size `Ctrl+Alt+C` keeps a copy under | `500` |
| `send_width` | the widest it makes one, in pixels | `2048` |
| `folder_1` to `folder_9` | where `Ctrl` and the digit move a picture, and `Ctrl+Shift` copies it | not there |
| `editor` | the program `E` starts; without it Windows chooses | not there |
| `program_1` to `program_9` | the program `Alt` and the digit start | not there |

## Updates

| Key | Says | At first |
| --- | --- | --- |
| `updates` | `automatic`; anything else is `off` | `automatic` |

## The desktop's picture

`wallpaper.conf`, beside it, is written by the Desktop section of the settings,
by `Shift+W` and by [`nitid wallpaper`](/nitid/guides/the-desktop-picture/), and
read by the schedule each time it runs.

| Key | Says | At first |
| --- | --- | --- |
| `folder` | where the pictures come from | not there |
| `only` | the names that count, such as `*.png` | not there |
| `every` | how often: `5m`, `90m`, `2h`, `1d` | `30m` |
| `fit` | `fill` the screen, or `fit` to show the whole picture | `fill` |
