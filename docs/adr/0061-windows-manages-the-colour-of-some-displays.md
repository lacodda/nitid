# 61. Windows manages the colour of some displays itself

Date: 2026-12-31

## Status

Accepted. Closes the open consequence of
[ADR 0051](0051-colour-is-converted-for-the-display-each-screen-is-on.md) about
automatic colour management, and takes back one sentence of
[ADR 0013](0013-hdr-output-goes-through-scrgb.md): the floor at zero.

## Context

Windows 11 can manage the colour of a standard-range display by itself:
"Automatically manage color for apps", or ACM. The desktop is then composed in
scRGB in sixteen-bit floats, as it is on a display in HDR, and the compositor
carries the result onto the panel. An application's eight-bit pixels are taken
as sRGB, whatever they were meant to be.

nitid converted for the profile Windows assigned to the display and wrote eight
bits. On such a display that is a second conversion on top of the compositor's:
a picture already in the panel's primaries is taken as sRGB and moved into the
panel's primaries again. The colours come out wrong on exactly the machines
sold for showing them well.

Microsoft's documentation says a program will not notice: with advanced colour
active, asking for the display's profile answers "no profile", which means
sRGB. That is true of the `Wcs…` functions. `GetICMProfile`, which nitid and
most programs use, is reported to go on naming the panel's own profile (Mozilla
bug 1900509), so the question about the profile cannot tell.

Reading the extended surface for this turned up a second fault. scRGB is stated
in BT.709's primaries, and a colour they cannot make is written with a negative
amount of one of them: Display P3's red is (1.22, −0.04, −0.02). The shader held
the floor at zero "because negative light is not a colour", so on a display in
HDR every wide photograph was cut back to sRGB's colours, in silence, on a panel
that could show them.

## Decision

**nitid asks which mode a display is composed in, and where Windows carries the
picture onto the panel, gives it scRGB.** The question is
`DisplayConfigGetDeviceInfo`: `GET_ADVANCED_COLOR_INFO_2`, whose
`activeColorMode` names the mode, and on a Windows older than 11 24H2, which
does not answer it, the `advancedColorEnabled` bit of the first version. It is
asked with the question about HDR, on the same events, and only of a display
that has said it has no headroom.

There are three answers where there were two:

| Range | The surface | Converted into |
| --- | --- | --- |
| standard | eight bits, sRGB curve | the panel's profile |
| standard, managed by Windows | `Rgba16Float`, scRGB | scRGB |
| high | `Rgba16Float`, scRGB | scRGB |

Eight bits converted into sRGB would have ended the double conversion too, and
would have cut every wide photograph back to sRGB on a wide panel. scRGB is the
one form Microsoft names for every kind of advanced-colour display, and nitid
already spoke it.

**Light below zero reaches the surface.** Nothing is clamped on an extended
surface any more, at either end; the compositor cuts what the panel cannot do.

The colour passport says which it is: `scRGB (managed by Windows)` as the
display, and "standard dynamic range, colour managed by Windows" as the screen.
The word "HDR" is kept for HDR.

## Consequences

- A display in HDR whose brightness leaves no headroom above white is composed
  in scRGB too, and was converted for its panel's profile before. It is a
  managed one now.
- A Display P3 photograph on a display in HDR is shown with colours outside
  sRGB from this version on, so it looks deeper than it did in v0.50. Every
  other picture is the same light it was.
- The question costs about 20 microseconds beside the 140 the one about HDR
  takes, and none at all on a display in HDR.
- A display that can do this has to be provisioned for it by its maker, and the
  machine this is developed on has none. What was checked there is that nitid
  asks correctly, that it draws the right light on such a surface, and — with
  `NITID_MANAGED_DISPLAY=1`, which answers for the display — that the whole
  viewer runs on it. The picture on a managed panel has not been seen.
- While the extended surface is up the display is asked once a second, as in
  HDR, since a mode switched off announces itself to nobody.

## Rejected alternatives

- **`WcsGetDefaultColorProfile` in place of `GetICMProfile`.** It answers "no
  profile" there, which would be read as sRGB and give the right conversion. It
  would also leave the eight-bit surface, and with it the panel's wider colours
  out of reach; and it says nothing about why.
- **`DisplayInformation.GetAdvancedColorInfo` from WinRT**, which Microsoft
  recommends. It wants a dispatcher queue on the thread and an interop call per
  window, for the same answer.
