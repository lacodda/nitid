# 59. A HEIC keeps the colours it was written in

Date: 2026-12-31

## Status

Accepted. Lifts the limitation [ADR 0007](0007-heic-decodes-in-rust.md) records
and [ADR 0044](0044-a-picture-stating-code-points-is-the-srgb-it-decodes-to.md)
lets stand, and supersedes 0044's rule that the pixels of a HEIC stating code
points are always sRGB.

## Context

A HEIC states its colour by an ICC profile or by three CICP code points. With
code points `heif-oxide` converts Display P3 and BT.2020 primaries to sRGB by
itself and clips what sRGB has no numbers for. A photograph in Display P3 lost
exactly the colours a wide-gamut display is there to show, and one in PQ was
worse than narrowed: the decoder takes every curve for sRGB's, so its primaries
were converted through the wrong one.

The plan was to wait for the decoder to hand the primaries over. Version 0.4
does say which they are, and still converts; there is no asking it not to.

But this product already kept the decoder from guessing at a file with an ICC
profile, by writing code points over the profile in a copy (0.14). The decoder
converts only primaries it is told are wide.

## Decision

**A HEIC stating wide code points is given to the decoder with BT.709's
primaries written over its own, in a copy.** The decoder then converts nothing:
the numbers it hands over are the ones the file was coded with. The matrix and
the range are left as stated, because undoing the YCbCr coding is the
decoder's work and it does it right.

**The profile is made from the code points as the file stated them**, by the
same function AVIF's is (`avif::profile_of_codes`). From there a HEIC in Display
P3 is any other tagged picture: converted to the display on the GPU, written
into a file saved from it, and in PQ it is HDR the way an AVIF is (ADR 0014).

**Which code points: those of the picture itself**, asked of the decoder's
reading of the container, not the first `colr` box in the file. A HEIC may hold
others for its depth map or gain map. All of them are rewritten, since only the
one the decoder consults matters and it is not worth finding out which.

**A half that is not stated is taken for sRGB's.** Primaries of Display P3 with
an unspecified curve are Display P3. sRGB's own codes, and the unspecified pair,
go to the decoder untouched.

**Code points that name no colour space** are still shown as sRGB, and the
caveat in the passport, `nitid info` and the save box says that and nothing
else now.

**The thumbnail is asked for its own colour**, and takes the picture's only where
it states none, so the quick frame and the picture replacing it stay the same
colour.

## Consequences

- On a wide-gamut display, a HEIC stating Display P3 is shown across it. On an
  sRGB display the conversion is made on the GPU instead of in the decoder, and
  the picture looks as it did.
- A copy of the file is made for each such decode: some megabytes, for some
  hundreds of milliseconds of decoding.
- A picture saved or converted with its profile kept now carries Display P3 (or
  whatever the file stated) rather than sRGB, and keeps its colours.
- A HEIC that states nothing in its container but does inside its coded picture
  is still converted by the decoder. No such file has been seen; phones write
  one of the two boxes.
