//! The release gate for what the viewer says in passing: **does it go away by
//! itself?**
//!
//! Up to v0.52 the loop woke when a message had been up long enough and asked
//! for no frame, so the message stayed over the picture until something else
//! had the window drawn. The units count the time a message has; only the real
//! window shows whether the last frame has it.

#![cfg(windows)]

mod common;

use common::window::{Key, Viewer};

const L: Key = (b'L', 0x26);

const GREEN: [u8; 3] = [30, 160, 60];

#[test]
fn a_message_goes_without_being_helped() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("green.png");
    image::RgbImage::from_pixel(1400, 1000, image::Rgb(GREEN))
        .save(&picture)
        .expect("writing a picture");

    let viewer = Viewer::open_with(&picture, "toolbar = never\nstatus_line = never\n");
    viewer.resize((700, 500));
    // How much of the middle column is not the picture, in points: a message
    // is all there is to cover it.
    let scale = viewer.scale_factor();
    let covered = |frame: &image::RgbImage| {
        ((frame.height() as f32 / scale - 500.0).abs() < 2.0).then_some(())?;
        let is_covered = |y: &u32| {
            let pixel = frame.get_pixel(frame.width() / 2, *y);
            pixel.0.iter().zip(GREEN).any(|(channel, wanted)| channel.abs_diff(wanted) > 6)
        };
        Some((0..frame.height()).filter(is_covered).count() as f32 / scale)
    };
    viewer.until(|_, frame| covered(frame), |covered| *covered == 0.0);
    viewer.press(L);
    viewer.until(|_, frame| covered(frame), |covered| *covered > 20.0);
    viewer.until(|_, frame| covered(frame), |covered| *covered == 0.0);
}
