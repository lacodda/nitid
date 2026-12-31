//! The release gate for vector pictures: **is an SVG the size it says it is,
//! and sharp at it?**
//!
//! An SVG is drawn again when the zoom changes, into a texture of another size,
//! and the framing must not notice. Up to v0.50 it did: the last raster was
//! taken for the picture, so "100%" was whatever the zoom had been, the
//! eyedropper named pixels of a picture that was not there, and on a display
//! scaled to 150% a small icon grew by half at every key. Nothing in the units
//! could see it - each half was right by itself - so this gate zooms the real
//! viewer and measures what it put on screen.

#![cfg(windows)]

mod common;

use std::path::Path;

use common::window::{Key, Viewer};

const R: Key = (b'R', 0x13);
const V: Key = (b'V', 0x2F);

const RED: [u8; 3] = [200, 30, 30];
const BLUE: [u8; 3] = [30, 30, 200];

/// A document 100 by 50, red on the left and blue on the right. They meet in
/// the middle of one of its pixels, so that a raster of its own size has a
/// mixed column there, and the enlarged raster a wide band.
fn two_halves(path: &Path) {
    let [red, blue] = [RED, BLUE].map(|[r, g, b]| format!("rgb({r},{g},{b})"));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="50.5" height="50" fill="{red}"/><rect x="50.5" width="49.5" height="50" fill="{blue}"/></svg>"##
    );
    std::fs::write(path, svg).expect("writing a picture");
}

fn is(colour: [u8; 3], pixel: &image::Rgb<u8>) -> bool {
    pixel.0.iter().zip(colour).all(|(channel, wanted)| channel.abs_diff(wanted) <= 6)
}

/// The rows of a frame that cross a picture: where its red begins, where the
/// red ends, where the blue begins and where that ends.
fn crossings(frame: &image::RgbImage) -> Vec<[u32; 4]> {
    (0..frame.height())
        .filter_map(|y| {
            let of = |colour| (0..frame.width()).filter(move |x| is(colour, frame.get_pixel(*x, y)));
            Some([of(RED).next()?, of(RED).next_back()?, of(BLUE).next()?, of(BLUE).next_back()?])
        })
        .collect()
}

/// How wide the picture is on screen.
fn width(frame: &image::RgbImage) -> Option<u32> {
    crossings(frame).first().map(|[from, _, _, to]| to - from + 1)
}

/// The zoom the title gives, once a zoom was chosen.
fn percent(title: &str) -> Option<f32> {
    title.split(" — ").find_map(|part| part.strip_suffix('%')?.parse().ok())
}

/// The zoom named in the title is the one on screen, however many times the
/// picture was drawn again on the way.
#[test]
fn the_zoom_is_counted_in_the_documents_own_pixels() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("halves.svg");
    two_halves(&picture);
    let viewer = Viewer::open(&picture);
    let real_size = 100.0 * viewer.scale_factor();
    let near = |width: u32, wanted: f32| (width as f32 - wanted).abs() <= 2.0;

    // Opened at its own size, and a full turn leaves it there: every step of
    // the turn is an occasion to draw it again.
    viewer.until(|_, frame| width(frame), |width| near(*width, real_size));
    for _ in 0..4 {
        viewer.press(R);
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    viewer.until(|_, frame| width(frame), |width| near(*width, real_size));

    viewer.wheel(10);
    let (percent, width) = viewer.until(
        |title, frame| Some((percent(title)?, width(frame)?)),
        |(percent, width)| *percent > 200.0 && near(*width, real_size * percent / 100.0),
    );
    assert!(width as f32 > real_size * 2.0, "the picture was not zoomed: {width} pixels at {percent}%");
}

/// Two compared at a zoom are equally sharp: the one held still is drawn for
/// the size it is seen at, as the one being walked is.
#[test]
fn a_pinned_vector_is_as_sharp_as_the_other() {
    let folder = tempfile::tempdir().expect("a folder");
    for name in ["a.svg", "b.svg"] {
        two_halves(&folder.path().join(name));
    }
    let viewer = Viewer::open(&folder.path().join("a.svg"));
    viewer.until(|title, _| Some(title.to_owned()), |title| title.starts_with("a.svg"));
    viewer.press(V);
    viewer.until(|title, _| Some(title.to_owned()), |title| title.starts_with("b.svg"));
    viewer.wheel(20);

    // Both panes, at a zoom where a pixel of the first raster would be several
    // on screen: nowhere is there more between the red and the blue than the
    // one pixel their border falls into.
    viewer.until(
        |title, frame| {
            let rows = crossings(frame);
            let widest = rows.iter().map(|[_, red, blue, _]| blue.saturating_sub(*red + 1)).max()?;
            Some((percent(title)?, rows.len(), widest))
        },
        |(percent, _, widest)| *percent > 400.0 && *widest <= 2,
    );
}
