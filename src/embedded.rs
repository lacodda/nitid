//! What a file says about its picture, changed where it stands.
//!
//! A mark and a turn are a number each, in the EXIF block a photograph came
//! with. A camera's block holds more than is documented: notes of the maker's
//! own, with addresses inside that count from the start of the block, so a
//! block taken apart and put together again can lose what nobody but the
//! maker reads. Here nothing is put together. A number that is there is
//! written over; one that is not goes into a longer copy of its directory at
//! the end of the block, and everything else keeps its bytes and its place
//! (ADR 0065).
//!
//! JPEG, TIFF, PNG and WebP hold the block in a way that is plain enough to do
//! this in. The container of HEIC and AVIF is left to `little_exif`, which
//! rebuilds the block.

use std::io::Cursor;
use std::ops::Range;

use anyhow::{Context, Result, bail};
use little_exif::exif_tag::ExifTag;
use little_exif::filetype::FileExtension;
use little_exif::ifd::ExifTagGroup;
use little_exif::metadata::Metadata;

use crate::format::Format;

/// What a JPEG segment with an EXIF block starts with.
const EXIF: &[u8] = b"Exif\0\0";

/// A block with an empty directory: what a file without EXIF starts from.
const EMPTY: [u8; 14] = [b'I', b'I', 42, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// The file with these numbers in the first directory of its EXIF, each under
/// its tag. A number the file does not have and that is 0 is left out: it says
/// what its absence says.
///
/// What cannot be done is an error, and so is a block that is there and cannot
/// be read: written anew, it would lose what it holds.
pub fn with_numbers(bytes: &[u8], numbers: &[(u16, u16)]) -> Result<Vec<u8>> {
    match Format::detect(bytes) {
        Some(Format::Jpeg) => in_jpeg(bytes, numbers),
        Some(Format::Tiff) => in_block(bytes, numbers),
        Some(Format::Png) => in_png(bytes, numbers),
        Some(Format::WebP) => in_webp(bytes, numbers),
        Some(Format::Heic | Format::Avif) => by_rebuilding(bytes, numbers, FileExtension::HEIF),
        Some(format @ (Format::JpegXl | Format::Svg | Format::Gif | Format::Bmp)) => bail!("nitid does not write into {}", format.name()),
        None => bail!("this is not a picture nitid knows"),
    }
}

/// Which end of a number comes first in a block.
#[derive(Clone, Copy)]
enum Order {
    Little,
    Big,
}

impl Order {
    fn short(self, bytes: &[u8], at: usize) -> Option<u16> {
        let pair = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(match self {
            Self::Little => u16::from_le_bytes(pair),
            Self::Big => u16::from_be_bytes(pair),
        })
    }

    fn long(self, bytes: &[u8], at: usize) -> Option<u32> {
        let four = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(match self {
            Self::Little => u32::from_le_bytes(four),
            Self::Big => u32::from_be_bytes(four),
        })
    }

    fn of_short(self, value: u16) -> [u8; 2] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }

    fn of_long(self, value: u32) -> [u8; 4] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }

    /// A line of a directory that holds one 16-bit number.
    fn line(self, tag: u16, value: u16) -> [u8; LINE] {
        const SHORT: u16 = 3;
        let mut line = [0; LINE];
        line[..2].copy_from_slice(&self.of_short(tag));
        line[2..4].copy_from_slice(&self.of_short(SHORT));
        line[4..8].copy_from_slice(&self.of_long(1));
        line[8..10].copy_from_slice(&self.of_short(value));
        line
    }
}

/// How long a line of a directory is.
const LINE: usize = 12;

/// The same, in the block itself, which is what a TIFF is from its first byte.
fn in_block(block: &[u8], numbers: &[(u16, u16)]) -> Result<Vec<u8>> {
    const BROKEN: &str = "what it says about itself is not in order, and is left alone";

    let order = match block.get(..4) {
        Some([b'I', b'I', 42, 0]) => Order::Little,
        Some([b'M', b'M', 0, 42]) => Order::Big,
        _ => bail!(BROKEN),
    };
    let directory = order.long(block, 4).context(BROKEN)? as usize;
    let count = usize::from(order.short(block, directory).context(BROKEN)?);
    let lines = directory + 2..directory + 2 + LINE * count;
    let next = order.long(block, lines.end).context(BROKEN)?;

    let mut out = block.to_vec();
    let mut missing = Vec::new();
    for &(tag, value) in numbers {
        match lines.clone().step_by(LINE).find(|at| order.short(block, *at) == Some(tag)) {
            Some(at) => out[at..at + LINE].copy_from_slice(&order.line(tag, value)),
            None if value == 0 => {}
            None => missing.push(order.line(tag, value)),
        }
    }
    if missing.is_empty() {
        return Ok(out);
    }

    // There is no room in the middle of a block. The directory goes to its
    // end, longer; what its lines point at stays where they point.
    let mut directory: Vec<[u8; LINE]> = out[lines].as_chunks::<LINE>().0.to_vec();
    directory.extend(missing);
    directory.sort_by_key(|line| order.short(line, 0));
    out.resize(out.len().next_multiple_of(2), 0);
    let moved_to = u32::try_from(out.len()).context("the file is too large for another line")?;
    out[4..8].copy_from_slice(&order.of_long(moved_to));
    out.extend(order.of_short(u16::try_from(directory.len()).context(BROKEN)?));
    out.extend(directory.as_flattened());
    out.extend(order.of_long(next));
    Ok(out)
}

fn in_jpeg(bytes: &[u8], numbers: &[(u16, u16)]) -> Result<Vec<u8>> {
    let there = app1(bytes, EXIF);
    let block = there.clone().map_or(&EMPTY[..], |segment| &bytes[segment.start + 4 + EXIF.len()..segment.end]);
    let block = in_block(block, numbers)?;
    if there.is_none() && block == EMPTY {
        return Ok(bytes.to_vec());
    }
    with_app1(bytes, there, EXIF, &block)
}

/// Where the segment of a JPEG that starts with `signature` is, marker and
/// length included.
pub fn app1(bytes: &[u8], signature: &[u8]) -> Option<Range<usize>> {
    segments(bytes)
        .find(|(marker, segment)| *marker == 0xE1 && bytes[segment.start + 4..segment.end].starts_with(signature))
        .map(|(_, segment)| segment)
}

/// The JPEG with `payload` in the segment that starts with `signature`: in
/// place of the one that is `there`, or in one of its own.
pub fn with_app1(bytes: &[u8], there: Option<Range<usize>>, signature: &[u8], payload: &[u8]) -> Result<Vec<u8>> {
    let length = u16::try_from(2 + signature.len() + payload.len()).context("there is no room for it in what a JPEG says about itself")?;
    let place = there.unwrap_or_else(|| {
        // After the segments readers expect to come first: JFIF's, which is by
        // its standard next to the start of the file, and EXIF's.
        let at = segments(bytes)
            .take_while(|(marker, segment)| *marker == 0xE0 || bytes[segment.start + 4..segment.end].starts_with(EXIF))
            .last()
            .map_or(2, |(_, segment)| segment.end);
        at..at
    });
    Ok([
        &bytes[..place.start],
        &[0xFF, 0xE1],
        &length.to_be_bytes(),
        signature,
        payload,
        &bytes[place.end..],
    ]
    .concat())
}

/// The segments of a JPEG that come before its picture, each by its marker and
/// the bytes it takes. Ends at the first thing out of order.
fn segments(bytes: &[u8]) -> impl Iterator<Item = (u8, Range<usize>)> {
    let mut at = if bytes.starts_with(&[0xFF, 0xD8]) { 2 } else { bytes.len() };
    std::iter::from_fn(move || {
        loop {
            // A run of 0xFF before a marker is legal padding.
            while bytes.get(at..at + 2) == Some(&[0xFF, 0xFF]) {
                at += 1;
            }
            let marker = match bytes.get(at..at + 2)? {
                [0xFF, marker] => *marker,
                _ => return None,
            };
            match marker {
                // The two that stand alone.
                0x01 | 0xD0..=0xD7 => at += 2,
                // The scan, after which everything is picture, and the end.
                0xDA | 0xD9 => return None,
                _ => {
                    let length = usize::from(u16::from_be_bytes(bytes.get(at + 2..at + 4)?.try_into().ok()?));
                    let segment = at..at + 2 + length;
                    if length < 2 || segment.end > bytes.len() {
                        return None;
                    }
                    at = segment.end;
                    return Some((marker, segment));
                }
            }
        }
    })
}

fn in_png(bytes: &[u8], numbers: &[(u16, u16)]) -> Result<Vec<u8>> {
    const BROKEN: &str = "its chunks are not in order";
    const SIGNATURE: usize = 8;
    /// Around the contents of a chunk: its length and kind, and its checksum.
    const AROUND: usize = 12;

    let mut at = SIGNATURE;
    let (place, block) = loop {
        let length = Order::Big.long(bytes, at).context(BROKEN)? as usize;
        let chunk = at..at.checked_add(AROUND + length).context(BROKEN)?;
        let contents = bytes.get(chunk.start + 8..chunk.end - 4).context(BROKEN)?;
        match &bytes[at + 4..at + 8] {
            b"eXIf" => break (chunk, contents),
            // There is none: it has to come before the picture.
            b"IDAT" => break (at..at, &EMPTY[..]),
            _ => at = chunk.end,
        }
    };
    let block = in_block(block, numbers)?;
    if place.is_empty() && block == EMPTY {
        return Ok(bytes.to_vec());
    }
    let length = u32::try_from(block.len()).context(BROKEN)?.to_be_bytes();
    let contents = [b"eXIf", block.as_slice()].concat();
    let checksum = checksum(&contents).to_be_bytes();
    Ok([&bytes[..place.start], &length, &contents, &checksum, &bytes[place.end..]].concat())
}

/// The CRC-32 that ends a chunk of a PNG.
fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| (sum >> 1) ^ (0xEDB8_8320 & (sum & 1).wrapping_neg()))
    })
}

/// A WebP is a file of chunks. One with nothing to say about itself is a single
/// chunk of picture, and has to be given the one that lists what there is, with
/// the size of the picture in it.
fn in_webp(bytes: &[u8], numbers: &[(u16, u16)]) -> Result<Vec<u8>> {
    const BROKEN: &str = "its chunks are not in order";
    /// The name of the file's kind, before the first chunk.
    const START: usize = 12;
    /// Which bit of the list says there is a block, and that there is
    /// transparency.
    const HAS_EXIF: u8 = 0b0000_1000;
    const HAS_ALPHA: u8 = 0b0001_0000;

    let mut chunks: Vec<(&[u8], &[u8])> = Vec::new();
    let mut at = START;
    while at < bytes.len() {
        let length = Order::Little.long(bytes, at + 4).context(BROKEN)? as usize;
        let contents = bytes.get(at + 8..at + 8 + length).context(BROKEN)?;
        chunks.push((&bytes[at..at + 4], contents));
        // To an even place, though a file may end without the byte that is for.
        at += 8 + length.next_multiple_of(2);
    }

    let there = chunks.iter().position(|(kind, _)| *kind == b"EXIF");
    // By the standard it is the block alone; some writers begin it the way a
    // JPEG does.
    let (signature, block) = match there.map(|index| chunks[index].1) {
        Some(contents) => contents.split_at(if contents.starts_with(EXIF) { EXIF.len() } else { 0 }),
        None => (&[][..], &EMPTY[..]),
    };
    let block = in_block(block, numbers)?;
    if there.is_none() && block == EMPTY {
        return Ok(bytes.to_vec());
    }
    let block = [signature, &block].concat();

    let mut list = match chunks.first() {
        Some((b"VP8X", list)) if list.len() == 10 => list.to_vec(),
        Some((b"VP8 " | b"VP8L", _)) => {
            let picture = image_webp::WebPDecoder::new(Cursor::new(bytes))?;
            let (width, height) = picture.dimensions();
            let mut list = vec![if picture.has_alpha() { HAS_ALPHA } else { 0 }, 0, 0, 0];
            list.extend(&width.saturating_sub(1).to_le_bytes()[..3]);
            list.extend(&height.saturating_sub(1).to_le_bytes()[..3]);
            chunks.insert(0, (b"VP8X", &[]));
            list
        }
        _ => bail!(BROKEN),
    };
    list[0] |= HAS_EXIF;
    chunks[0].1 = &list;
    match chunks.iter().position(|(kind, _)| *kind == b"EXIF") {
        Some(index) => chunks[index].1 = &block,
        // After the picture, and before the XMP.
        None => {
            let place = chunks.iter().position(|(kind, _)| *kind == b"XMP ").unwrap_or(chunks.len());
            chunks.insert(place, (b"EXIF", &block));
        }
    }

    let mut out = bytes[..START].to_vec();
    for (kind, contents) in chunks {
        out.extend(kind);
        out.extend(u32::try_from(contents.len()).context(BROKEN)?.to_le_bytes());
        out.extend(contents);
        out.resize(out.len().next_multiple_of(2), 0);
    }
    let length = u32::try_from(out.len() - 8).context("the file is too large")?;
    out[4..8].copy_from_slice(&length.to_le_bytes());
    Ok(out)
}

fn by_rebuilding(bytes: &[u8], numbers: &[(u16, u16)], kind: FileExtension) -> Result<Vec<u8>> {
    let mut out = bytes.to_vec();
    let mut metadata = match Metadata::new_from_vec(&out, kind) {
        Ok(metadata) => metadata,
        // The ordinary case for anything a phone did not take. The library
        // does not tell it from a block it could not read, so another reader
        // is asked.
        Err(error) => match exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) {
            Err(exif::Error::NotFound(_)) => Metadata::new(),
            _ => return Err(error).context("what it says about itself could not be read, and is left alone"),
        },
    };
    for &(tag, value) in numbers {
        metadata.set_tag(ExifTag::UnknownINT16U(vec![value], tag, ExifTagGroup::GENERIC));
    }
    metadata.write_to_vec(&mut out, kind)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATING: u16 = 0x4746;
    const ORIENTATION: u16 = 0x0112;

    /// A block as a camera writes one, in the shape that is easy to lose: a
    /// line nobody has documented, a maker's note, a second directory with a
    /// thumbnail, and a rating of its own only when asked for.
    fn camera(order: Order) -> Vec<u8> {
        let mut block = match order {
            Order::Little => b"II\x2a\0".to_vec(),
            Order::Big => b"MM\0\x2a".to_vec(),
        };
        let line = |tag: u16, kind: u16, count: u32, value: u32| {
            [
                order.of_short(tag).as_slice(),
                &order.of_short(kind),
                &order.of_long(count),
                &order.of_long(value),
            ]
            .concat()
        };
        let turned = order.line(ORIENTATION, 6).to_vec();
        // The directory, of four lines, is at 8 and ends at 62.
        block.extend(order.of_long(8));
        block.extend(order.of_short(4));
        block.extend(line(0x010F, 2, 8, 62));
        block.extend(turned);
        block.extend(line(0x8769, 4, 1, 70));
        block.extend(line(0xC4A5, 7, 8, 88));
        block.extend(order.of_long(96));
        block.extend(b"Acme Co\0");
        // At 70, the directory of the exposure: one line, the maker's note.
        block.extend(order.of_short(1));
        block.extend(line(0x927C, 7, 20, 114));
        block.extend(order.of_long(0));
        block.extend(b"PrintIM\0");
        // At 96, the thumbnail's.
        block.extend(order.of_short(1));
        block.extend(order.line(0x0103, 6));
        block.extend(order.of_long(0));
        block.resize(114, 0);
        block.extend(b"a note of the maker\0");
        block
    }

    fn jpeg(segments: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        for (marker, payload) in segments {
            out.extend([0xFF, *marker]);
            out.extend(((payload.len() + 2) as u16).to_be_bytes());
            out.extend(*payload);
        }
        out.extend(b"\xFF\xDA\0\x02the picture\xFF\xD9 and what comes after it");
        out
    }

    fn read(bytes: &[u8]) -> exif::Exif {
        exif::Reader::new().read_from_container(&mut Cursor::new(bytes)).expect("EXIF to read")
    }

    fn number(bytes: &[u8], tag: u16) -> Option<u32> {
        read(bytes)
            .get_field(exif::Tag(exif::Context::Tiff, tag), exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0))
    }

    /// One byte is the difference between a photograph turned and not.
    #[test]
    fn a_number_that_is_there_is_all_that_changes() {
        for order in [Order::Little, Order::Big] {
            let block = camera(order);
            let before = jpeg(&[(0xE1, &[EXIF, &block].concat()), (0xED, b"Photoshop 3.0\0")]);
            assert_eq!(number(&before, ORIENTATION), Some(6));

            let after = with_numbers(&before, &[(ORIENTATION, 3)]).expect("the number to go in");
            assert_eq!(number(&after, ORIENTATION), Some(3));
            assert_eq!(after.len(), before.len());
            assert_eq!(after.iter().zip(&before).filter(|(a, b)| a != b).count(), 1);
        }
    }

    /// One that is not there comes in without anything else moving: a maker's
    /// note counts its own addresses from the start of the block.
    #[test]
    fn a_number_that_is_not_there_moves_nothing() {
        for order in [Order::Little, Order::Big] {
            let block = camera(order);
            let before = jpeg(&[(0xE1, &[EXIF, &block].concat()), (0xED, b"Photoshop 3.0\0")]);
            let after = with_numbers(&before, &[(RATING, 1)]).expect("the number to go in");
            assert_eq!(number(&after, RATING), Some(1));

            // All of the block but the address of its directory.
            let start = 2 + 4 + EXIF.len();
            assert_eq!(after[start + 8..start + block.len()], block[8..]);
            assert!(after.ends_with(b"the picture\xFF\xD9 and what comes after it"));

            let says = |bytes: &[u8]| -> Vec<(u16, String)> {
                read(bytes)
                    .fields()
                    .map(|field| (field.tag.number(), field.display_value().to_string()))
                    .filter(|(tag, _)| *tag != RATING)
                    .collect()
            };
            assert_eq!(says(&after), says(&before));
            assert!(says(&after).iter().any(|(tag, _)| *tag == 0x0103), "the thumbnail's directory is lost");

            // In order, as a directory has to be: some readers stop at the
            // first tag past the one they want.
            let block = &after[start..];
            let directory = order.long(block, 4).unwrap() as usize;
            let tags: Vec<_> = (0..5).map(|line| order.short(block, directory + 2 + LINE * line)).collect();
            assert!(tags.is_sorted(), "{tags:x?}");

            // Pressed again, and taken off, it is where it was put.
            let again = with_numbers(&after, &[(RATING, 0)]).expect("the number to change");
            assert_eq!(number(&again, RATING), Some(0));
            assert_eq!(again.len(), after.len());
        }
    }

    /// Nothing to say is nothing to write.
    #[test]
    fn a_zero_is_not_added() {
        let bare = jpeg(&[(0xE0, b"JFIF\0")]);
        assert_eq!(with_numbers(&bare, &[(RATING, 0)]).expect("nothing to do"), bare);
        let camera = jpeg(&[(0xE1, &[EXIF, &camera(Order::Little)].concat())]);
        assert_eq!(with_numbers(&camera, &[(RATING, 0)]).expect("nothing to do"), camera);
    }

    #[test]
    fn a_jpeg_without_a_block_gets_one_after_what_has_to_be_first() {
        let bare = jpeg(&[(0xE0, b"JFIF\0"), (0xDB, b"tables")]);
        let after = with_numbers(&bare, &[(ORIENTATION, 8)]).expect("the number to go in");
        assert_eq!(number(&after, ORIENTATION), Some(8));
        let order: Vec<u8> = segments(&after).map(|(marker, _)| marker).collect();
        assert_eq!(order, [0xE0, 0xE1, 0xDB]);
    }

    /// Damaged, or cut off anywhere, a block is left as it is.
    #[test]
    fn a_block_that_cannot_be_read_is_refused() {
        let block = camera(Order::Little);
        // Up to where the first directory ends: past that it is whole.
        for length in 0..61 {
            let cut = jpeg(&[(0xE1, &[EXIF, &block[..length]].concat())]);
            assert!(with_numbers(&cut, &[(ORIENTATION, 3)]).is_err(), "cut at {length}, it was written into");
        }
        let mut wild = block.clone();
        wild[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(in_block(&wild, &[(ORIENTATION, 3)]).is_err());

        // And one with no room left in its segment says so.
        let full = [EXIF, &block, &vec![0; 65_533 - EXIF.len() - block.len()]].concat();
        let full = jpeg(&[(0xE1, &full)]);
        assert!(with_numbers(&full, &[(RATING, 1)]).is_err());
        assert!(with_numbers(&full, &[(ORIENTATION, 3)]).is_ok(), "a number that is there needs no room");
    }

    #[test]
    fn a_png_keeps_it_in_a_chunk_of_its_own() {
        let mut png = Cursor::new(Vec::new());
        let picture = image::RgbImage::from_fn(24, 16, |x, y| image::Rgb([x as u8, y as u8, 7]));
        picture.write_to(&mut png, image::ImageFormat::Png).expect("a PNG");
        let png = png.into_inner();

        let turned = with_numbers(&png, &[(ORIENTATION, 6)]).expect("the number to go in");
        assert_eq!(number(&turned, ORIENTATION), Some(6));
        let again = with_numbers(&turned, &[(ORIENTATION, 8)]).expect("the number to change");
        assert_eq!(number(&again, ORIENTATION), Some(8));
        assert_eq!(again.len(), turned.len());

        // A decoder that checks what a chunk says about itself still reads it.
        let read_back = image::load_from_memory(&again).expect("a PNG in order").to_rgb8();
        assert_eq!(read_back, picture);
        assert_eq!(checksum(b"123456789"), 0xCBF4_3926);
    }

    /// Up to v0.50 a WebP of one chunk was given a list that said another size,
    /// and no program would open it again.
    #[test]
    fn a_webp_keeps_its_picture_and_opens() {
        let pixels: Vec<u8> = (0..24 * 17)
            .flat_map(|at: u32| [at as u8, 90, 160, if at % 3 == 0 { 0 } else { 255 }])
            .collect();
        let written = |with: fn(&mut image_webp::WebPEncoder<&mut Vec<u8>>)| {
            let mut out = Vec::new();
            let mut encoder = image_webp::WebPEncoder::new(&mut out);
            with(&mut encoder);
            encoder.encode(&pixels, 24, 17, image_webp::ColorType::Rgba8).expect("a WebP");
            out
        };
        let opens = |webp: &[u8]| {
            let mut decoder = image_webp::WebPDecoder::new(Cursor::new(webp)).expect("a WebP in order");
            assert_eq!((decoder.dimensions(), decoder.has_alpha()), ((24, 17), true));
            let mut out = vec![0; decoder.output_buffer_size().expect("a size")];
            decoder.read_image(&mut out).expect("a picture to read");
            assert_eq!(out, pixels);
            (
                decoder.icc_profile().expect("chunks in order"),
                decoder.xmp_metadata().expect("chunks in order"),
            )
        };

        let bare = written(|_| {});
        let full = written(|encoder| {
            encoder.set_icc_profile(b"a profile".to_vec());
            encoder.set_xmp_metadata(b"<x:xmpmeta/>".to_vec());
        });
        for webp in [bare, full] {
            let said = opens(&webp);
            let turned = with_numbers(&webp, &[(ORIENTATION, 6)]).expect("the number to go in");
            assert_eq!(number(&turned, ORIENTATION), Some(6));
            assert_eq!(turned[20] & 0b1000, 0b1000, "nothing in the list says there is a block");
            assert_eq!(opens(&turned), said);
            let again = with_numbers(&turned, &[(ORIENTATION, 8)]).expect("the number to change");
            assert_eq!(number(&again, ORIENTATION), Some(8));
            assert_eq!(again.len(), turned.len());
            assert_eq!(opens(&again), said);
        }
    }

    /// A TIFF is a block from its first byte, and its picture is in it.
    #[test]
    fn a_tiff_keeps_its_picture_where_it_was() {
        let mut tiff = b"II\x2a\0\x1c\0\0\0".to_vec();
        tiff.extend([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]);
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(Order::Little.line(0x0100, 5));
        tiff.extend(0u32.to_le_bytes());

        let after = with_numbers(&tiff, &[(ORIENTATION, 6)]).expect("the number to go in");
        assert_eq!(number(&after, ORIENTATION), Some(6));
        assert_eq!(number(&after, 0x0100), Some(5));
        assert_eq!(after[8..tiff.len()], tiff[8..]);
    }
}
