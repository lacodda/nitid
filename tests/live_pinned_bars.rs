//! The release gate for the bars that are pinned open: **is the whole picture
//! on screen beside them, and is the pointer over what it looks to be over?**
//!
//! Up to v0.52 a toolbar set to stay was laid over the picture, and the top of
//! every photograph was under it. The picture is framed in what the bars leave
//! now, which moves it in the window - and everything that is told where the
//! pointer is has to take that off again: the zoom, the eyedropper, the crop.
//! The units know each half; only the real window has both.

#![cfg(windows)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::window::{ESCAPE, Key, PATIENCE, Viewer};
use windows::Win32::Foundation::POINT;

const X: Key = (b'X', 0x2D);

const RED: [u8; 3] = [200, 30, 30];
const GREEN: [u8; 3] = [30, 160, 60];
const BLUE: [u8; 3] = [30, 30, 200];
const WHITE: [u8; 3] = [255, 255, 255];

/// How tall the bars are, in points.
const TOOLBAR: f32 = 40.0;
const STATUS: f32 = 32.0;

/// The window of these tests, in points.
const WINDOW: (u32, u32) = (700, 500);

/// A picture taller than any window: a tenth of it red at the top, a tenth
/// blue at the bottom, green between.
fn banded(path: &Path) {
    image::RgbImage::from_fn(600, 3000, |_, y| {
        image::Rgb(match y {
            0..300 => RED,
            2700.. => BLUE,
            _ => GREEN,
        })
    })
    .save(path)
    .expect("writing a picture");
}

fn is(colour: [u8; 3], pixel: &image::Rgb<u8>) -> bool {
    pixel.0.iter().zip(colour).all(|(channel, wanted)| channel.abs_diff(wanted) <= 6)
}

/// The rows of one colour down the middle of a frame: the first, and how many.
fn rows(frame: &image::RgbImage, colour: [u8; 3]) -> Option<(u32, u32)> {
    let mut of_it = (0..frame.height()).filter(|y| is(colour, frame.get_pixel(frame.width() / 2, *y)));
    let first = of_it.next()?;
    Some((first, 1 + of_it.count() as u32))
}

/// Where the red begins and the blue ends, in points, and how tall each is.
#[derive(Debug)]
struct Seen {
    top: f32,
    bottom: f32,
    red: f32,
    blue: f32,
}

fn seen(frame: &image::RgbImage, scale: f32) -> Option<Seen> {
    // Not until the window has the size it was asked for.
    ((frame.height() as f32 / scale - WINDOW.1 as f32).abs() < 2.0).then_some(())?;
    let (top, red) = rows(frame, RED)?;
    let (from, blue) = rows(frame, BLUE)?;
    Some(Seen {
        top: top as f32 / scale,
        bottom: (from + blue) as f32 / scale,
        red: red as f32 / scale,
        blue: blue as f32 / scale,
    })
}

/// The picture fills what is between `top` and `bottom`, and both its ends are
/// there whole.
fn fills(seen: &Seen, top: f32, bottom: f32) -> bool {
    let near = |value: f32, wanted: f32| (value - wanted).abs() <= 2.0;
    let tenth = (bottom - top) / 10.0;
    near(seen.top, top) && near(seen.bottom, bottom) && near(seen.red, tenth) && near(seen.blue, tenth)
}

#[test]
fn a_picture_is_whole_between_the_bars_that_stay() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("banded.png");
    banded(&picture);
    let (_, height) = WINDOW;

    for (settings, top, bottom) in [
        ("toolbar = always\nstatus_line = always\n", TOOLBAR, height as f32 - STATUS),
        ("toolbar = always\nstatus_line = never\n", TOOLBAR, height as f32),
        ("toolbar = never\nstatus_line = never\n", 0.0, height as f32),
    ] {
        let viewer = Viewer::open_with(&picture, settings);
        viewer.resize(WINDOW);
        let scale = viewer.scale_factor();
        viewer.until(|_, frame| seen(frame, scale), |seen| fills(seen, top, bottom));
    }
}

/// Taken away in the settings, the bar gives its room back at once.
#[test]
fn a_bar_that_is_turned_off_gives_the_room_back() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("banded.png");
    banded(&picture);

    let viewer = Viewer::open_with(&picture, "toolbar = always\nstatus_line = never\n");
    viewer.resize(WINDOW);
    let scale = viewer.scale_factor();
    let height = WINDOW.1 as f32;
    viewer.until(|_, frame| seen(frame, scale), |seen| fills(seen, TOOLBAR, height));

    viewer.click(viewer.waits_for("Settings (,)", true).expect("the button is there"));
    viewer.click(viewer.waits_for("View", true).expect("the section is there"));
    // Three rows have this choice, and the toolbar's is the highest.
    viewer.click(viewer.waits_for("never", true).expect("the choice is there"));
    // Written down as it takes effect; a key sent before that would close the
    // dialog with the press still waiting to be looked at.
    let deadline = Instant::now() + PATIENCE;
    while !std::fs::read_to_string(viewer.settings()).is_ok_and(|kept| kept.contains("toolbar = never")) {
        assert!(Instant::now() < deadline, "the choice was not taken");
        std::thread::sleep(Duration::from_millis(50));
    }
    viewer.press(ESCAPE);
    viewer.until(|_, frame| seen(frame, scale), |seen| fills(seen, 0.0, height));
}

/// What is under the pointer stays under it while the wheel zooms.
#[test]
fn the_wheel_zooms_at_the_pointer_under_a_pinned_bar() {
    const NOTCHES: u32 = 8;
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("halves.png");
    image::RgbImage::from_fn(1600, 1600, |_, y| image::Rgb(if y < 800 { RED } else { BLUE }))
        .save(&picture)
        .expect("writing a picture");

    let viewer = Viewer::open_with(&picture, "toolbar = always\nstatus_line = never\nzoom_step = 1.1\n");
    viewer.resize(WINDOW);
    let scale = viewer.scale_factor();
    let height = WINDOW.1 as f32;

    // The halves meet in the middle of the room, which is half a bar below the
    // middle of the window, where the wheel turns.
    let below = TOOLBAR / 2.0;
    let seam = |frame: &image::RgbImage| {
        ((frame.height() as f32 / scale - height).abs() < 2.0).then_some(())?;
        rows(frame, BLUE).map(|(from, _)| from as f32 / scale - height / 2.0)
    };
    viewer.until(|_, frame| seam(frame), |seam| (seam - below).abs() <= 1.5);
    viewer.wheel(NOTCHES);
    let wanted = below * 1.1f32.powi(NOTCHES as i32);
    viewer.until(|_, frame| seam(frame), |seam| (seam - wanted).abs() <= 2.0);
}

/// The crop is framed on the picture where it is, and follows the hand that
/// drags its edge.
#[test]
fn a_crop_is_taken_hold_of_where_it_is_drawn() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = folder.path().join("banded.png");
    banded(&picture);

    let viewer = Viewer::open_with(&picture, "toolbar = always\nstatus_line = never\n");
    viewer.resize(WINDOW);
    let scale = viewer.scale_factor();
    viewer.until(|_, frame| seen(frame, scale), |seen| fills(seen, TOOLBAR, WINDOW.1 as f32));

    // The line along the top of the box, off the middle, where the bracket of
    // its handle is thicker, and below the bar, which has white words on it.
    let edge = |frame: &image::RgbImage| {
        let x = frame.width() / 2 + (12.0 * scale) as u32;
        let from = ((TOOLBAR - 1.0) * scale) as u32;
        (from..frame.height()).find(|y| is(WHITE, frame.get_pixel(x, *y))).map(|y| y as f32 / scale)
    };
    viewer.press_with_ctrl(X, || {
        viewer.until(|_, frame| edge(frame), |edge| (edge - TOOLBAR).abs() <= 2.0);
    });

    let at = |y: f32| POINT {
        x: (WINDOW.0 as f32 / 2.0 * scale) as i32,
        y: (y * scale) as i32,
    };
    viewer.drag(at(TOOLBAR + 2.0), at(TOOLBAR + 102.0));
    viewer.until(|_, frame| edge(frame), |edge| (edge - (TOOLBAR + 100.0)).abs() <= 3.0);
}
