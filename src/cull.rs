//! Going through a shoot and saying which frames are worth keeping.
//!
//! The mark goes **into the file**, not into a small file beside it. That is
//! the whole point of the feature and it was settled by measurement rather
//! than by preference: a rating written into a photograph shows up as stars in
//! Explorer's own column, and one written to an XMP file next to it shows up
//! as "Unrated". A sidecar is a mark only the program that wrote it can see,
//! which is the opposite of what culling is for — the selection has to survive
//! being handed to something else. ADR 0029 records both measurements.
//!
//! **It takes two fields, because no single one can say all three things.**
//!
//! - *Keep* is the EXIF rating (`0x4746` in IFD0, with `0x4749` beside it),
//!   which is what Windows writes and reads, so a kept frame has a star in
//!   Explorer.
//! - *Reject* is `xmp:Rating="-1"` in an embedded XMP packet, which is
//!   Adobe's convention and what Lightroom and Bridge understand. EXIF has
//!   nowhere to put it: its rating field is `0..=5` and every value in it
//!   means some degree of wanting the picture.
//!
//! The obvious-looking alternative — a reject as a percentage too small for
//! any star — was tried and is wrong, and the way it is wrong is worth keeping
//! in mind: Windows derives the stars it shows *from the percentage* whenever
//! that field is set, so a reject written there appears in Explorer as a
//! one-star favourite. The failure is the inverse of the one the feature
//! exists to avoid, and no test that only read the file back with this
//! module's own reader could have seen it. `tests/live_cull.rs` asks the
//! Windows shell instead, which is the only reader whose answer settles it.
//!
//! Only the metadata is rewritten, never the pixels, so a marked JPEG is
//! identical from its start-of-scan marker onward — the same promise `rotate`
//! makes for a saved turn.
//!
//! Three marks on one scale rather than two independent flags. Keep and reject
//! could each have been a flag of its own, but then a file has two states of
//! judgement and "show me the marked ones" stops having one answer.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use crate::format::Format;

/// EXIF `Rating`, IFD0. What Explorer reads for its star column.
const RATING: u16 = 0x4746;

/// EXIF `RatingPercent`, IFD0. Windows writes both and so does this; a reader
/// that prefers the percentage gets one that agrees with the stars.
const RATING_PERCENT: u16 = 0x4749;

/// The `xmp:Rating` that means "rejected".
///
/// `-1` is Adobe's own convention, which Lightroom and Bridge write and read
/// for the reject flag, and it is outside the `0..=5` a rating can be — so a
/// reader that does not know the convention sees a value it cannot use rather
/// than a rating it will misreport. Explorer shows such a file as "Unrated",
/// measured, which is the honest answer: Windows has no reject to show.
const REJECTED_RATING: i32 = -1;

/// What has been said about a picture while going through a folder.
///
/// The names are the judgement, not the number: a person culling a shoot
/// thinks "keep this one", not "one star". The numbers are how the judgement
/// survives being written down.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mark {
    /// Nothing said about it yet. Not a verdict — the frames nobody has
    /// reached are in this state, and so are the ones deliberately cleared.
    #[default]
    Unmarked,
    /// Worth keeping.
    Keep,
    /// Not worth keeping.
    ///
    /// A mark, emphatically not a delete. `Del` already sends a file to the
    /// recycle bin and always has; the point of a reject mark is to get
    /// through the folder *without* stopping to decide anything irreversible,
    /// and then look at what came out.
    Reject,
}

impl Mark {
    /// The EXIF rating this mark writes: one star for a keep, none otherwise.
    ///
    /// A reject writes no stars because EXIF has nowhere to say "rejected" —
    /// the field is `0..=5`, and every value in it is a degree of *wanting*
    /// the picture. The reject is carried in XMP instead; see
    /// [`REJECTED_RATING`].
    fn stars(self) -> u16 {
        match self {
            Self::Unmarked | Self::Reject => 0,
            Self::Keep => 1,
        }
    }

    /// The percentage written beside the stars, which has to agree with them.
    ///
    /// It is not a second, finer opinion: **Windows derives the stars it shows
    /// from this field whenever it is present and non-zero**, and ignores the
    /// star field when the two disagree. Measured over the pairs, with no
    /// stars set: percent 1, 2, 5 and 12 all show as "1 Star", 24 as "2
    /// Stars", 50 as "3 Stars", and only 0 or absent shows as "Unrated".
    ///
    /// That measurement is why the reject is not stored here. An earlier
    /// version wrote no stars and percent 1 for a reject, reasoning that a
    /// percentage too small for any star would be invisible to Explorer. It
    /// was visible, as one star — so every rejected frame would have appeared
    /// in Explorer as a favourite, which is worse than not marking it at all.
    fn percent(self) -> u16 {
        match self {
            Self::Unmarked | Self::Reject => 0,
            Self::Keep => 1,
        }
    }

    /// What the status line and a toast call it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unmarked => "unmarked",
            Self::Keep => "keep",
            Self::Reject => "reject",
        }
    }

    /// Whether the filter lets this one through.
    ///
    /// Reject is a mark, so a folder filtered to "marked" shows the rejects
    /// too: the point of the filter is to see what the pass produced, and
    /// hiding the rejects would hide half the answer.
    pub fn is_marked(self) -> bool {
        !matches!(self, Self::Unmarked)
    }
}

/// Read the mark a file carries.
///
/// Never an error: a file with no EXIF, a format that cannot carry any, and a
/// file that cannot be opened at all are the ordinary cases of "nothing said
/// about it", not failures to report. A viewer that showed an error banner
/// while stepping through a folder of PNGs would be unusable.
pub fn read(path: &Path) -> Mark {
    let Ok(bytes) = std::fs::read(path) else {
        return Mark::Unmarked;
    };
    from_bytes(&bytes)
}

/// The same, from bytes already in hand.
///
/// The viewer has the file in memory when it shows it, so the panel and the
/// status line read the mark without going back to the disk.
pub fn from_bytes(bytes: &[u8]) -> Mark {
    // XMP first, because it is the only place a reject can be stated and a
    // reject is the answer that has to win: a rejected file also carries no
    // stars, which the EXIF half alone would read as "nothing said". Stars are
    // kept there too, by the programs and the cameras that have no use for
    // the EXIF ones.
    match xmp::rating_of(bytes) {
        Some(REJECTED_RATING) => return Mark::Reject,
        Some(1..) => return Mark::Keep,
        _ => {}
    }

    let mut cursor = std::io::Cursor::new(bytes);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut cursor) else {
        return Mark::Unmarked;
    };

    let field = |tag: u16| {
        exif.get_field(exif::Tag(exif::Context::Tiff, tag), exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0))
    };

    from_exif(field(RATING), field(RATING_PERCENT))
}

/// Work out the mark from the two rating tags, either of which may be missing.
///
/// Split out from the reading so the rule itself can be tested over every
/// combination, including the ones no writer of ours produces: another
/// program's rating has to land somewhere sensible, and "somewhere sensible"
/// is a decision, not an accident.
///
/// Reject is not reachable here — it lives in XMP — so this answers only
/// "wanted" or "nothing said".
fn from_exif(stars: Option<u32>, percent: Option<u32>) -> Mark {
    // Any star at all is a keep. One star is what this viewer writes; two
    // through five come from somewhere else and are still a keep, because a
    // person who rated a photograph in another program has plainly said they
    // want it.
    //
    // The percentage counts for the same reason and on the same terms Windows
    // reads it: it is where Explorer's own stars come from, so a file rated
    // through the Properties dialog is a file someone rated.
    if matches!(stars, Some(1..)) || matches!(percent, Some(1..)) {
        Mark::Keep
    } else {
        Mark::Unmarked
    }
}

/// Write the mark into the file, leaving its pixels alone.
///
/// Fails rather than quietly doing nothing when the format cannot carry the
/// mark: a viewer that says it marked a file and did not is worse than one
/// that says the format has nowhere to put the mark. Same rule as the saved
/// turn. A file that is refused has not been touched.
pub fn write(path: &Path, mark: Mark) -> Result<()> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", name_of(path)))?;
    let marked = marked(&bytes, mark).map_err(|why| anyhow!("{} cannot carry a {} mark: {why:#}", name_of(path), mark.name()))?;
    if marked == bytes {
        return Ok(());
    }
    crate::whole::replace(path, &marked).map_err(|why| anyhow!("{} could not be written: {why:#}", name_of(path)))
}

/// The same file carrying the mark.
///
/// Two halves, because one field cannot hold both answers. The stars go into
/// EXIF, where Windows reads them; the reject goes into XMP, where Lightroom
/// and Bridge read it and where Explorer correctly sees nothing.
///
/// **Read back before it is called a success**, and that is not
/// belt-and-braces: a container can take a tag and keep it where no reader
/// looks. Asking the file is the only answer that cannot drift.
pub fn marked(bytes: &[u8], mark: Mark) -> Result<Vec<u8>> {
    // It would take the tag, and Explorer shows no stars for a PNG: a mark
    // nobody else sees is what this module is there to avoid.
    if Format::detect(bytes) == Some(Format::Png) {
        bail!("no other program would see one in a PNG");
    }
    let bytes = crate::embedded::with_numbers(bytes, &[(RATING, mark.stars()), (RATING_PERCENT, mark.percent())])?;
    let bytes = xmp::with_mark(&bytes, mark)?.unwrap_or(bytes);

    let landed = from_bytes(&bytes);
    if landed != mark {
        bail!("it takes the mark and gives back {}", landed.name());
    }
    Ok(bytes)
}

/// What to call a path in a message: its last component.
fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The one XMP property this viewer writes, and what it takes to put it in a
/// file.
///
/// A whole XMP toolkit is not wanted here. The published ones wrap Adobe's C++
/// library, which this project refuses on principle — every decoder in it is
/// Rust precisely so that a malformed file costs a panic and never code
/// execution (ADR 0002, ADR 0007) — and the need is one value.
///
/// So the packet is edited as text, and **only that value of it**. A packet is
/// where an editing program keeps its keywords and settings, and where a phone
/// says how the second picture behind the first is to be used; whoever wrote
/// it, it is not this viewer's to lose (ADR 0065).
mod xmp {
    use std::ops::Range;

    use anyhow::{Context, Result, bail};

    use super::{Mark, REJECTED_RATING};
    use crate::embedded::{app1, with_app1};

    /// What marks a JPEG segment as XMP rather than EXIF.
    const SIGNATURE: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

    /// The vocabulary the rating belongs to, whatever a packet calls it.
    const VOCABULARY: &str = "http://ns.adobe.com/xap/1.0/";

    /// A packet that says one thing, for a file that has none.
    fn packet(rating: i32) -> String {
        format!(
            concat!(
                r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>"#,
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">"#,
                r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
                r#"<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="{}"/>"#,
                r#"</rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#,
            ),
            rating,
        )
    }

    /// The rating the XMP of a JPEG states, if any.
    pub(super) fn rating_of(bytes: &[u8]) -> Option<i32> {
        let segment = app1(bytes, SIGNATURE)?;
        let packet = std::str::from_utf8(&bytes[segment.start + 4 + SIGNATURE.len()..segment.end]).ok()?;
        packet[value_in(packet)?].trim().parse().ok()
    }

    /// The JPEG with an XMP rating that agrees with `mark`, or `None` when it
    /// does as it is, and in a container this does not know: only a JPEG can
    /// be given a packet, because putting one into another means knowing that
    /// container's rules.
    pub(super) fn with_mark(bytes: &[u8], mark: Mark) -> Result<Option<Vec<u8>>> {
        if !bytes.starts_with(&[0xFF, 0xD8]) {
            if mark == Mark::Reject {
                bail!("only a JPEG has room for one");
            }
            return Ok(None);
        }
        let there = app1(bytes, SIGNATURE);
        let Some(segment) = there.clone() else {
            return match mark {
                Mark::Reject => with_app1(bytes, None, SIGNATURE, packet(REJECTED_RATING).as_bytes()).map(Some),
                Mark::Keep | Mark::Unmarked => Ok(None),
            };
        };

        let stated = rating_of(bytes);
        let wanted = match (mark, stated) {
            (Mark::Reject, Some(REJECTED_RATING)) | (Mark::Keep, None | Some(1..)) | (Mark::Unmarked, None | Some(0)) => return Ok(None),
            (Mark::Reject, _) => REJECTED_RATING,
            (Mark::Keep, _) => i32::from(mark.stars()),
            (Mark::Unmarked, _) => 0,
        };

        let packet_at = segment.start + 4 + SIGNATURE.len()..segment.end;
        let there_now = std::str::from_utf8(&bytes[packet_at]).context("its XMP is not text")?;
        // One this viewer wrote goes, rather than staying to say nothing: a
        // cleared mark leaves the file the way it found it.
        if wanted != REJECTED_RATING && there_now == packet(REJECTED_RATING) {
            return Ok(Some([&bytes[..segment.start], &bytes[segment.end..]].concat()));
        }
        let edited = with_rating(there_now, wanted).context("its XMP is of a kind nitid does not write into")?;
        with_app1(bytes, there, SIGNATURE, edited.as_bytes()).map(Some)
    }

    /// The packet with its rating set, and every other character as it was.
    fn with_rating(packet: &str, rating: i32) -> Option<String> {
        if let Some(value) = value_in(packet) {
            return Some(format!("{}{rating}{}", &packet[..value.start], &packet[value.end..]));
        }
        // None yet: a property more on the first description there is.
        let opens = packet.find("<rdf:Description")?;
        let tag = &packet[opens..opens + packet[opens..].find('>')?];
        let prefix = prefix_in(packet);
        let declared = if tag.contains(&format!("xmlns:{prefix}=")) {
            String::new()
        } else {
            format!(r#" xmlns:{prefix}="{VOCABULARY}""#)
        };
        let at = opens + "<rdf:Description".len();
        Some(format!("{}{declared} {prefix}:Rating=\"{rating}\"{}", &packet[..at], &packet[at..]))
    }

    /// What the packet calls the vocabulary: `xmp` nearly always, `xap` in
    /// files from before it had that name.
    fn prefix_in(packet: &str) -> &str {
        [format!("=\"{VOCABULARY}\""), format!("='{VOCABULARY}'")]
            .iter()
            .find_map(|declared| {
                let before = &packet[..packet.find(declared.as_str())?];
                before.rfind("xmlns:").map(|at| &before[at + "xmlns:".len()..])
            })
            .filter(|prefix| !prefix.is_empty() && prefix.chars().all(char::is_alphanumeric))
            .unwrap_or("xmp")
    }

    /// Where the value of the rating is, in either of the two ways there are
    /// to write one: `xmp:Rating="3"` and `<xmp:Rating>3</xmp:Rating>`.
    ///
    /// Found by a search rather than by a parser: one name, spelled the same
    /// by everything that writes it.
    fn value_in(packet: &str) -> Option<Range<usize>> {
        let name = format!("{}:Rating", prefix_in(packet));
        packet.match_indices(&name).find_map(|(at, _)| {
            let after = at + name.len();
            let rest = &packet[after..];
            let written = rest.trim_start();
            if let Some(value) = written.strip_prefix('=') {
                let value = value.trim_start();
                let quote = value.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
                let start = packet.len() - value.len() + 1;
                return Some(start..start + packet[start..].find(quote)?);
            }
            if packet[..at].ends_with('<') && written.starts_with('>') {
                let start = packet.len() - written.len() + 1;
                return Some(start..start + packet[start..].find('<')?);
            }
            None
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Everything but the value is somebody else's, to the letter.
        #[test]
        fn a_rating_is_all_that_changes_in_a_packet() {
            for (packet, wanted) in [
                (
                    r#"<rdf:Description xmp:Rating="4" dc:format="image/jpeg"/>"#,
                    r#"<rdf:Description xmp:Rating="-1" dc:format="image/jpeg"/>"#,
                ),
                ("<rdf:Description xmp:Rating = '4'/>", "<rdf:Description xmp:Rating = '-1'/>"),
                (
                    "<rdf:Description><xmp:Rating>0</xmp:Rating><dc:subject/></rdf:Description>",
                    "<rdf:Description><xmp:Rating>-1</xmp:Rating><dc:subject/></rdf:Description>",
                ),
                (
                    r#"<rdf:Description xmlns:xap="http://ns.adobe.com/xap/1.0/" xap:Rating="2"/>"#,
                    r#"<rdf:Description xmlns:xap="http://ns.adobe.com/xap/1.0/" xap:Rating="-1"/>"#,
                ),
                // None of its own yet: declared where it is not.
                (
                    r#"<rdf:Description rdf:about="" xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Label="Red"/>"#,
                    r#"<rdf:Description xmp:Rating="-1" rdf:about="" xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Label="Red"/>"#,
                ),
                (
                    r#"<rdf:Description rdf:about="" dc:format="image/jpeg">"#,
                    r#"<rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="-1" rdf:about="" dc:format="image/jpeg">"#,
                ),
                // A name that only starts the same is another property.
                (
                    r#"<rdf:Description xmp:RatingPercent="50"/>"#,
                    r#"<rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="-1" xmp:RatingPercent="50"/>"#,
                ),
            ] {
                assert_eq!(with_rating(packet, -1).as_deref(), Some(wanted));
            }
            assert_eq!(with_rating("<x:xmpmeta/>", -1), None, "there is nowhere to put it");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Somewhere to write files that is not the owner's disk proper.
    fn sandbox(name: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join("nitid-cull-tests").join(name);
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a sandbox to write into");
        directory
    }

    /// A JPEG built here rather than committed: a fixture from the owner's
    /// archive would put a real photograph in a public repository.
    ///
    /// Noise at a quality the default encoder does not use, for the reason
    /// `rotate`'s fixture is: a smooth gradient at the default quality
    /// re-encodes to the same bytes, and a test comparing scan data could
    /// then not tell a re-encoding implementation from this one.
    fn a_jpeg(path: &Path) {
        let mut pixels = image::RgbImage::new(96, 64);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for pixel in pixels.pixels_mut() {
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 24) as u8
            };
            *pixel = image::Rgb([next(), next(), next()]);
        }
        let file = std::fs::File::create(path).expect("a file to write");
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 93);
        encoder.encode_image(&pixels).expect("an encoded jpeg");
    }

    /// The compressed image data: everything from the start-of-scan marker on.
    fn scan_data(path: &Path) -> Vec<u8> {
        let bytes = std::fs::read(path).expect("the file back");
        bytes
            .windows(2)
            .position(|pair| pair == [0xFF, 0xDA])
            .map(|start| bytes[start..].to_vec())
            .expect("a jpeg has a start-of-scan marker")
    }

    #[test]
    fn a_mark_survives_being_written_and_read_back() {
        let directory = sandbox("round-trip");
        for mark in [Mark::Keep, Mark::Reject, Mark::Unmarked] {
            let path = directory.join(format!("{}.jpg", mark.name()));
            a_jpeg(&path);
            assert_eq!(read(&path), Mark::Unmarked, "a fresh file starts unmarked");

            write(&path, mark).expect("the mark goes in");
            assert_eq!(read(&path), mark, "{} did not come back", mark.name());
        }
    }

    /// The promise of the feature: the mark is written and the pixels are not
    /// touched.
    ///
    /// Mutating `write` into something that decodes and re-encodes would keep
    /// the round-trip test green and fail here.
    #[test]
    fn marking_a_file_leaves_its_pixels_exactly_as_they_were() {
        let directory = sandbox("lossless");
        let path = directory.join("photo.jpg");
        a_jpeg(&path);
        let before = scan_data(&path);

        write(&path, Mark::Keep).expect("the mark goes in");

        assert_eq!(scan_data(&path), before, "the compressed image data changed — something re-encoded the picture");
    }

    /// Changing one's mind has to be as cheap as the first press, including
    /// the way back to nothing.
    #[test]
    fn a_mark_can_be_changed_and_cleared() {
        let directory = sandbox("change");
        let path = directory.join("photo.jpg");
        a_jpeg(&path);

        write(&path, Mark::Keep).expect("keep");
        assert_eq!(read(&path), Mark::Keep);

        write(&path, Mark::Reject).expect("reject");
        assert_eq!(read(&path), Mark::Reject, "a reject did not replace the keep");

        write(&path, Mark::Unmarked).expect("clear");
        assert_eq!(read(&path), Mark::Unmarked, "clearing left the file marked");
    }

    /// The rule that reads a rating, over every pair either tag can present —
    /// including the ones this viewer never writes.
    #[test]
    fn the_rating_of_another_program_lands_somewhere_sensible() {
        // What we write for a keep, and for nothing.
        assert_eq!(from_exif(Some(1), Some(1)), Mark::Keep);
        assert_eq!(from_exif(Some(0), Some(0)), Mark::Unmarked);

        // What Windows writes: stars with a matching percentage. Every one of
        // them is a person saying they want the picture.
        for (stars, percent) in [(1, 1), (2, 25), (3, 50), (4, 75), (5, 99)] {
            assert_eq!(from_exif(Some(stars), Some(percent)), Mark::Keep, "{stars} stars should read as a keep");
        }

        // A file with neither tag, or with only one of them.
        assert_eq!(from_exif(None, None), Mark::Unmarked);
        assert_eq!(from_exif(None, Some(0)), Mark::Unmarked);
        assert_eq!(from_exif(Some(0), None), Mark::Unmarked);
        assert_eq!(from_exif(Some(3), None), Mark::Keep, "stars alone are still a rating");
        // A percentage with no stars is a rating too, and this is not a
        // detail: it is where Explorer's own stars come from when a file is
        // rated through the Properties dialog. Reading it as "nothing said"
        // would mean disagreeing with what Windows is visibly showing.
        assert_eq!(from_exif(None, Some(75)), Mark::Keep);
        assert_eq!(from_exif(Some(0), Some(50)), Mark::Keep);
    }

    /// A reject has to win over the stars beside it.
    ///
    /// A rejected file carries no stars, so a reader that consulted EXIF
    /// first would call it unmarked and the reject would vanish — which is
    /// the one mistake that cannot be seen by looking at the file this viewer
    /// wrote, because both fields are its own.
    #[test]
    fn a_reject_is_read_even_though_it_carries_no_stars() {
        let directory = sandbox("reject-wins");
        let path = directory.join("photo.jpg");
        a_jpeg(&path);

        write(&path, Mark::Reject).expect("the mark goes in");

        let bytes = std::fs::read(&path).expect("the file back");
        assert_eq!(xmp::rating_of(&bytes), Some(-1), "the reject was not written as an XMP rating");
        assert_eq!(from_bytes(&bytes), Mark::Reject);

        // And the EXIF half says nothing that Windows would turn into a star.
        let mut cursor = std::io::Cursor::new(&bytes);
        let exif = exif::Reader::new().read_from_container(&mut cursor).ok();
        for tag in [RATING, RATING_PERCENT] {
            let value = exif
                .as_ref()
                .and_then(|exif| exif.get_field(exif::Tag(exif::Context::Tiff, tag), exif::In::PRIMARY))
                .and_then(|field| field.value.get_uint(0));
            assert!(
                matches!(value, None | Some(0)),
                "a rejected frame carries {tag:#x} = {value:?}, which Windows would show as a star",
            );
        }
    }

    /// Taking a mark off takes the XMP packet out again, rather than leaving
    /// one behind that says nothing.
    #[test]
    fn clearing_a_reject_takes_the_packet_out() {
        let directory = sandbox("packet-removed");
        let path = directory.join("photo.jpg");
        a_jpeg(&path);

        write(&path, Mark::Reject).expect("reject");
        assert!(xmp::rating_of(&std::fs::read(&path).unwrap()).is_some());

        write(&path, Mark::Unmarked).expect("clear");
        assert_eq!(xmp::rating_of(&std::fs::read(&path).unwrap()), None, "an empty packet was left in the file");
        assert_eq!(read(&path), Mark::Unmarked);
    }

    /// Marking the same file twice must not stack packets up inside it.
    ///
    /// The segment is replaced where it stands rather than added again; a
    /// writer that appended would grow the file on every press of `X`, which
    /// a person culling a folder would notice only much later.
    #[test]
    fn marking_repeatedly_leaves_one_packet() {
        let directory = sandbox("one-packet");
        let path = directory.join("photo.jpg");
        a_jpeg(&path);

        write(&path, Mark::Reject).expect("first");
        let after_one = std::fs::read(&path).expect("the file back");

        for _ in 0..4 {
            write(&path, Mark::Reject).expect("again");
        }
        let after_five = std::fs::read(&path).expect("the file back");

        assert_eq!(after_five.len(), after_one.len(), "the file grew: a packet was added rather than replaced");
        assert_eq!(from_bytes(&after_five), Mark::Reject);
    }

    /// A rating another program wrote as XMP is read, not just our own.
    #[test]
    fn an_xmp_rating_from_elsewhere_is_understood() {
        // Single quotes and spacing a different writer might use, which the
        // reader has to cope with because it is reading a convention rather
        // than its own output.
        let packet = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmp:Rating='-1'/></rdf:RDF></x:xmpmeta>"#;
        let bytes = jpeg_carrying_xmp(packet);

        assert_eq!(xmp::rating_of(&bytes), Some(-1));
        assert_eq!(from_bytes(&bytes), Mark::Reject);
    }

    /// What somebody else wrote stays when a mark goes in, changes, and comes
    /// off. Up to v0.50 the packet was replaced by a reject and thrown away by
    /// a keep: an editing program's keywords and settings with it, and a
    /// phone's word on how the HDR picture behind the first one is used.
    #[test]
    fn what_another_program_wrote_outlives_the_marks() {
        let theirs = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.35"><dc:subject><rdf:Bag><rdf:li>a keyword</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let mut bytes = jpeg_carrying_xmp(theirs.as_bytes());
        let has = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|window| window == text.as_bytes());

        for mark in [Mark::Keep, Mark::Reject, Mark::Keep, Mark::Reject, Mark::Unmarked] {
            bytes = marked(&bytes, mark).expect("the mark goes in");
            assert_eq!(from_bytes(&bytes), mark);
            for kept in [r#"crs:Exposure2012="+0.35""#, "<rdf:li>a keyword</rdf:li>"] {
                assert!(has(&bytes, kept), "{} lost {kept}", mark.name());
            }
        }

        // A keep has nothing to say there, so nothing is said.
        let kept = marked(&jpeg_carrying_xmp(theirs.as_bytes()), Mark::Keep).expect("the mark goes in");
        assert!(has(&kept, theirs), "a keep changed a packet it had no need to touch");
    }

    /// Stars given in a program or a camera that keeps them in XMP alone, and
    /// what the marks make of them.
    #[test]
    fn stars_kept_only_in_xmp_are_a_keep_and_can_be_taken_off() {
        for packet in [
            r#"<rdf:Description xmp:Rating="4"/>"#,
            "<rdf:Description><xmp:Rating>4</xmp:Rating></rdf:Description>",
        ] {
            let bytes = jpeg_carrying_xmp(packet.as_bytes());
            assert_eq!(from_bytes(&bytes), Mark::Keep, "{packet}");

            // Kept already, it keeps its four stars.
            let kept = marked(&bytes, Mark::Keep).expect("the mark goes in");
            assert_eq!(xmp::rating_of(&kept), Some(4));
            let cleared = marked(&kept, Mark::Unmarked).expect("the mark comes off");
            assert_eq!(xmp::rating_of(&cleared), Some(0));
            assert_eq!(from_bytes(&cleared), Mark::Unmarked);
        }
        // The nought a camera writes for every photograph says nothing.
        assert_eq!(from_bytes(&jpeg_carrying_xmp(br#"<rdf:Description xmp:Rating="0"/>"#)), Mark::Unmarked);
    }

    /// A JPEG with the given XMP payload in an APP1 segment.
    fn jpeg_carrying_xmp(packet: &[u8]) -> Vec<u8> {
        let mut original = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(24, 16, image::Rgb([9, 90, 160]))
            .write_to(&mut original, image::ImageFormat::Jpeg)
            .expect("an encoded jpeg");
        let original = original.into_inner();

        let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        payload.extend_from_slice(packet);
        let length = u16::try_from(payload.len() + 2).expect("a segment that fits");

        let mut out = original[..2].to_vec();
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&original[2..]);
        out
    }

    /// The filter's question, answered for each of the three.
    #[test]
    fn the_filter_lets_through_everything_that_was_judged() {
        assert!(Mark::Keep.is_marked());
        assert!(
            Mark::Reject.is_marked(),
            "a rejected frame was judged — the filter has to show what the pass produced"
        );
        assert!(!Mark::Unmarked.is_marked());
    }

    /// What reading the mark costs on the path to the first pixel.
    ///
    /// Not a threshold, a number: the startup gate measures the whole run and
    /// would not notice a millisecond here, so if this ever stops being
    /// negligible this is where it shows. Printed rather than asserted
    /// because a timing assertion in a unit test is a flake waiting for a
    /// busy machine.
    #[test]
    fn reading_a_mark_costs_next_to_nothing() {
        let directory = sandbox("cost");
        let path = directory.join("photo.jpg");
        a_jpeg(&path);
        write(&path, Mark::Keep).expect("a mark to find");
        let bytes = std::fs::read(&path).expect("the file back");

        let started = std::time::Instant::now();
        let rounds = 200;
        for _ in 0..rounds {
            std::hint::black_box(from_bytes(std::hint::black_box(&bytes)));
        }
        let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(rounds);
        eprintln!("reading a mark: {each:.3} ms per file");
    }

    /// A format that cannot hold the mark says so, instead of reporting a
    /// success the file does not contain.
    ///
    /// A PNG takes the tag and Explorer shows nothing for it, so a person
    /// would be told their shoot was culled and find no star in it.
    #[test]
    fn a_format_that_cannot_hold_a_mark_refuses_it() {
        let directory = sandbox("refuses");
        let path = directory.join("shot.png");
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 3) as u8, (y * 5) as u8, 70]))
            .save(&path)
            .expect("a png");

        let before = std::fs::read(&path).expect("the file as it was");

        for mark in [Mark::Keep, Mark::Reject] {
            let refusal = write(&path, mark).expect_err("a PNG cannot carry a mark, and has to say so");
            let said = format!("{refusal}");
            assert!(
                said.ends_with("no other program would see one in a PNG"),
                "the refusal does not say what is wrong: {said}"
            );
            assert_eq!(read(&path), Mark::Unmarked, "a refused mark was left in the file anyway");
            // And the refusal left the photograph alone: a viewer that
            // declines an operation must decline all of it.
            assert_eq!(std::fs::read(&path).expect("the file back"), before, "a refused mark changed the file anyway");
        }
    }

    /// Reading a file that is not there, and one that carries no EXIF, are
    /// both "nothing said about it" rather than errors.
    #[test]
    fn a_file_with_nothing_to_say_reads_as_unmarked() {
        let directory = sandbox("silent");
        assert_eq!(read(&directory.join("does-not-exist.jpg")), Mark::Unmarked);

        let path = directory.join("plain.png");
        image::RgbImage::new(4, 4).save(&path).expect("a png");
        assert_eq!(read(&path), Mark::Unmarked);
    }
}
