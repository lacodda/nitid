# 65. A mark changes one number and nothing else

Date: 2026-12-31

## Status

Accepted. Amends [ADR 0024](0024-a-turn-is-saved-as-a-label-not-as-new-pixels.md)
and [ADR 0029](0029-a-mark-is-written-where-other-programs-read-it.md), which
stand in what is written and where.

## Context

A mark and a saved turn are the two things nitid writes into a photograph that
exists nowhere else. Both promised to leave the picture alone, and a test held
the compressed data to it. Looked at again before 1.0, the rest of the file had
been promised nothing, and paid.

- **The file was written over in place**, by a library that empties it first.
  A disk that filled up, a battery that ran out or a card pulled out at that
  moment left a photograph cut short.
- **A keep threw away the XMP of a JPEG, and a reject replaced it.** ADR 0029
  accepted the second "until a real file ever arrives carrying XMP worth
  keeping". Every file from an editing program does, with its keywords and its
  settings in it, and so does a phone's HDR photograph, whose second picture is
  described there.
- **A WebP of the ordinary kind could not be opened afterwards**, in nitid or
  anywhere else: the library gave it a header with another size. The mark read
  back, so it was called a success.
- **A turn "saved" into a HEIC, a JPEG XL or a PNG was gone at the next look.**
  The first two state it in the container and go by that; into a PNG the
  library wrote it where nothing reads it. Nobody read a turn back.
- A block of EXIF that could not be read was replaced by an empty one.

## Decision

**A number is written where it stands.** JPEG, TIFF, PNG and WebP are edited by
`src/embedded.rs`: a value that is there is written over, one that is not goes
into a longer copy of its directory at the end of the block, and no other byte
of the block changes or moves. A maker's note counts addresses from the start
of the block, and a block taken apart and put together again can lose what they
point at. In a packet of XMP only the value of the rating changes, whoever
wrote the packet; one that nitid wrote itself goes when it has nothing left to
say. `little_exif` stays for HEIC and AVIF, where nothing smaller will do, and
nothing is written into a JPEG XL: no reader here looks there.

**Everything is made in memory and read back there, the way the viewer reads a
file it opens.** What does not come back as it was meant is refused, and what
cannot be read is refused rather than replaced. The file has not been touched
by then.

**The file is replaced by a whole one.** The new contents are written beside
it, brought to the disk, and take its place in one step that keeps the file's
dates, permissions and what Windows stores along with it. Where another program
has the file open and allows only writing, it is written in place with the copy
kept beside it until that is done. Settings are written the same way, and a new
picture - a crop, a copy, a conversion - is either whole or not there.

**Stars in XMP count.** Programs and cameras that keep a rating only there have
it read as a keep, as ADR 0029 has it for the EXIF stars, and a mark taken off
takes it to nought.

## Consequences

- A turn cannot be saved into HEIC, AVIF or JPEG XL, and nitid says so. Writing
  it into the container is work of its own.
- A mark on a PNG is refused as it was, now by rule: Explorer shows no stars for
  one. A turn is kept, in the chunk the standard has for it.
- A block that grows leaves the old copy of its directory behind: a hundred
  bytes or so, once. A mark changed or taken off after that changes no length.
- A JPEG whose EXIF or XMP has no room left in its segment is refused.
- A mark takes as long as bringing the whole file to the disk does: about 45 ms
  for 8 MB on a laptop's own.
