//! Writing a turn back to the file.
//!
//! Only the orientation tag is rewritten, never the pixels. A JPEG rotated
//! this way is byte-identical from its start-of-scan marker onward — "without
//! loss" here is not a promise about a good encoder, it is the absence of an
//! encoder altogether. The same tag serves every format that carries EXIF, so
//! this is not a JPEG feature that happens to work elsewhere.
//!
//! The price, and it is a real one: a program that ignores EXIF shows the
//! picture the way it was. Every viewer, browser and phone gallery worth the
//! name honours the tag, and the alternative — permuting a JPEG's compressed
//! blocks — is JPEG-only, needs a C library this project deliberately refuses
//! (ADR 0002, ADR 0007), and trims edges that are not a multiple of the block
//! size. ADR 0024 records the choice.

use std::path::Path;

use anyhow::{Context, Result, anyhow, ensure};

use crate::image_source::Orientation;

/// EXIF `Orientation`, IFD0.
const ORIENTATION: u16 = 0x0112;

/// Write `orientation` into the file's EXIF, leaving its pixels alone.
///
/// Formats that cannot carry the turn fail rather than silently doing nothing:
/// a viewer that says it saved a turn and did not is worse than one that
/// admits the format has nowhere to put it.
pub fn save_orientation(path: &Path, orientation: Orientation) -> Result<()> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", name_of(path)))?;
    let turned = turned(&bytes, orientation).map_err(|why| anyhow!("{} cannot carry the turn: {why:#}", name_of(path)))?;
    crate::whole::replace(path, &turned).map_err(|why| anyhow!("{} could not be written: {why:#}", name_of(path)))
}

/// The same file saying `orientation`.
///
/// Read back the way the viewer reads a file it opens, before anything is made
/// of it: a tag can be written where it is not looked for. HEIC, AVIF and JPEG
/// XL state the turn in the container, and go by that whatever their EXIF says.
pub fn turned(bytes: &[u8], orientation: Orientation) -> Result<Vec<u8>> {
    let turned = crate::embedded::with_numbers(bytes, &[(ORIENTATION, u16::from(orientation.to_exif()))])?;
    ensure!(
        crate::image_source::orientation_by_tag(&turned) == Some(orientation),
        "it is kept elsewhere in this format, where nitid does not write"
    );
    Ok(turned)
}

/// What to call a path in a message: its last component.
fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Somewhere to write files that is not the owner's disk proper.
    fn sandbox(name: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join("nitid-rotate-tests").join(name);
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a sandbox to write into");
        directory
    }

    /// A JPEG built here rather than committed: a fixture from the owner's
    /// archive would put a real photograph in a public repository.
    ///
    /// Encoded by `image`, which is a different encoder from the one under
    /// test — nothing here decodes it, so the file is only ever a carrier for
    /// the tag.
    fn a_jpeg(path: &Path) {
        // Noise, and encoded at a quality the default encoder does not use.
        //
        // Both details are load-bearing, and the first version of this test
        // had neither: a small smooth gradient at the default quality
        // re-encodes to the *same bytes*, so the check below could not tell a
        // re-encoding implementation from this one. Mutation testing caught
        // that — the mutation survived — and this is the fixture that kills it.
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
    ///
    /// This is what "without loss" means, and the only way to check it is to
    /// look at the bytes. A test that decoded both files and compared pixels
    /// would pass just as happily on a re-encoded image, which is the very
    /// thing this feature exists not to do.
    fn scan_data(path: &Path) -> Vec<u8> {
        let bytes = std::fs::read(path).expect("the file back");
        bytes
            .windows(2)
            .position(|pair| pair == [0xFF, 0xDA])
            .map(|start| bytes[start..].to_vec())
            .expect("a jpeg has a start-of-scan marker")
    }

    fn orientation_of(path: &Path) -> Option<u16> {
        let file = std::fs::File::open(path).ok()?;
        let mut reader = std::io::BufReader::new(file);
        let exif = exif::Reader::new().read_from_container(&mut reader).ok()?;
        exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?
            .value
            .get_uint(0)
            .map(|value| value as u16)
    }

    /// The promise of the whole stage: the turn is saved and the pixels are
    /// not touched.
    ///
    /// Mutating `save_orientation` to decode and re-encode would keep the
    /// orientation assertion green and fail here, which is the point of
    /// comparing the compressed bytes rather than the picture.
    #[test]
    fn saving_a_turn_leaves_the_pixels_exactly_as_they_were() {
        let path = sandbox("untouched").join("picture.jpg");
        a_jpeg(&path);

        let before = scan_data(&path);
        save_orientation(&path, Orientation::Rotate90).expect("the turn to be saved");

        assert_eq!(orientation_of(&path), Some(6), "the turn was not written where every viewer looks for it");
        assert_eq!(
            scan_data(&path),
            before,
            "the compressed image data changed, so the picture was re-encoded rather than re-labelled",
        );
    }

    /// A file with no EXIF at all is the ordinary case, not an edge one.
    ///
    /// The crate's own `new_from_path` fails on such a file, so a version of
    /// this that trusted it would work only on photographs a phone had taken —
    /// which is exactly the kind of gap that reaches the owner rather than a
    /// test.
    #[test]
    fn a_file_that_carries_no_exif_can_still_be_turned() {
        let path = sandbox("bare").join("picture.jpg");
        a_jpeg(&path);
        assert_eq!(orientation_of(&path), None, "this fixture was supposed to start without any exif");

        save_orientation(&path, Orientation::Rotate270).expect("a file without exif to take a turn");

        assert_eq!(orientation_of(&path), Some(8), "a file that began without exif did not keep the turn");
    }

    /// Every one of the eight orientations survives the round trip.
    ///
    /// Written as a sweep rather than one example because the interesting
    /// values are the mirrored ones, which no ordinary photograph produces and
    /// a single case would never reach.
    #[test]
    fn every_orientation_survives_being_written_and_read_back() {
        let directory = sandbox("every");
        for orientation in [
            Orientation::Normal,
            Orientation::FlipHorizontal,
            Orientation::Rotate180,
            Orientation::FlipVertical,
            Orientation::Transpose,
            Orientation::Rotate90,
            Orientation::Transverse,
            Orientation::Rotate270,
        ] {
            let path = directory.join(format!("{}.jpg", orientation.to_exif()));
            a_jpeg(&path);
            save_orientation(&path, orientation).expect("the turn to be saved");

            assert_eq!(
                orientation_of(&path).map(Orientation::from_exif),
                Some(orientation),
                "{orientation:?} did not come back as itself",
            );
        }
    }

    /// A turn saved over a turn replaces it rather than composing with it.
    ///
    /// The file holds what the picture *is*, not a history of what was done to
    /// it, and a viewer that added each turn to the last would send a
    /// photograph somewhere unexpected on the second press.
    #[test]
    fn saving_twice_leaves_the_second_turn_not_both() {
        let path = sandbox("twice").join("picture.jpg");
        a_jpeg(&path);

        save_orientation(&path, Orientation::Rotate90).expect("the first turn");
        save_orientation(&path, Orientation::Rotate180).expect("the second turn");

        assert_eq!(orientation_of(&path), Some(3), "the second turn did not replace the first");
    }

    /// The other formats that go by the tag, and the ones that do not. The
    /// second kind used to take the tag, be called turned, and open as they
    /// were.
    #[test]
    fn a_turn_is_saved_where_it_will_be_read_or_not_at_all() {
        let encoded = |format: image::ImageFormat| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(24, 16, image::Rgb([9, 90, 160]))
                .write_to(&mut out, format)
                .expect("a picture");
            out.into_inner()
        };
        let folder = sandbox("formats");
        let mut webp = Vec::new();
        image_webp::WebPEncoder::new(&mut webp)
            .encode(&[9u8, 90, 160].repeat(24 * 16), 24, 16, image_webp::ColorType::Rgb8)
            .expect("a WebP");
        for (name, bytes) in [("a.png", encoded(image::ImageFormat::Png)), ("a.webp", webp)] {
            let path = folder.join(name);
            std::fs::write(&path, &bytes).unwrap();
            save_orientation(&path, Orientation::Rotate90).unwrap_or_else(|error| panic!("{name}: {error:#}"));
            let opened = crate::image_source::decode_here(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(opened.orientation, Orientation::Rotate90, "{name} opens as it was");
        }

        let jxl = jxl_encoder::LosslessConfig::new().encode(&[9u8, 90, 160].repeat(24 * 16), 24, 16, jxl_encoder::PixelLayout::Rgb8);
        for (name, bytes) in [
            ("a.jxl", jxl.expect("a JPEG XL")),
            ("a.heic", crate::image_source::tests::a_heic()),
            ("a.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="16"/>"#.to_vec()),
        ] {
            let path = folder.join(name);
            std::fs::write(&path, &bytes).unwrap();
            let refusal = save_orientation(&path, Orientation::Rotate90).expect_err(name);
            let said = refusal.to_string();
            assert!(said.starts_with(&format!("{name} cannot carry the turn: ")), "{said}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name} was changed all the same");
        }
    }
}
