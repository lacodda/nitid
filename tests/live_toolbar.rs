//! The release gate for the toolbar under a mouse: **can what does not fit be
//! reached, and does Esc put away only the menu?**
//!
//! The units press the bar's buttons too, on an interface that is laid out in
//! a test. What they cannot ask is the way there: the window's messages, the
//! pointer that Windows says has left, the frames that are asked for and the
//! ones that are not, and the key that closes the viewer when no menu takes it
//! first. The line's laptop is where it matters: 1280 pixels at 150% leave the
//! bar 853 to stand in, which is fewer than it needs.

#![cfg(windows)]

mod common;

use std::path::Path;
use std::time::Duration;

use common::window::{ESCAPE, Viewer};

/// What the button that opens the menu is called.
const MORE: &str = "The rest of the toolbar";

/// A tool of the group that has no room on the bar of that laptop.
const HIDDEN: &str = "Display";

/// A tool of the group that goes next, in a window narrower still. Those of
/// the first take a screen, a printer or the whole of this one.
const CHOSEN: &str = "Info";

/// A line of the panel it opens, and the tool next to it in the menu.
const IN_ITS_PANEL: &str = "Format";
const BESIDE_IT: &str = "Tones";

fn plain(path: &Path, shade: u8) {
    image::RgbImage::from_pixel(320, 240, image::Rgb([shade, 90, 60]))
        .save(path)
        .expect("writing a picture");
}

#[test]
fn the_rest_of_the_bar_is_a_click_away_and_esc_closes_only_the_menu() {
    let folder = tempfile::tempdir().expect("a folder");
    let first = folder.path().join("first.png");
    plain(&first, 200);
    plain(&folder.path().join("second.png"), 40);

    // The bar stays up: the pointer here is only ever a message, and Windows
    // takes it away again at once.
    let mut viewer = Viewer::open_unrecorded(&first, "toolbar = always\n");
    viewer.resize((853, 533));
    let more = viewer.waits_for(MORE, true).expect("the button is there");
    assert!(viewer.control(HIDDEN).is_none(), "{HIDDEN:?} is on the bar, so nothing here is about the menu");

    // More than once, and on the same pixel. The pointer leaves after every
    // press, and winit does not say so when it comes back to where it was: up
    // to v0.50 the second press was no press at all.
    for round in 1..=3 {
        viewer.click(more);
        viewer.waits_for(HIDDEN, true);
        viewer.press(ESCAPE);
        viewer.waits_for(HIDDEN, false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(viewer.is_running(), "Esc closed the viewer along with the menu, round {round}");
        assert!(viewer.title().contains("1 of 2"), "round {round} turned the page: {:?}", viewer.title());
    }

    // And what is chosen there is done, once and by itself: the panel is up,
    // the menu is not.
    viewer.resize((700, 533));
    viewer.waits_for(CHOSEN, false);
    viewer.click(viewer.control(MORE).expect("the button is there"));
    let item = viewer.waits_for(CHOSEN, true).expect("the line is there");
    viewer.click(item);
    viewer.waits_for(IN_ITS_PANEL, true);
    viewer.waits_for(BESIDE_IT, false);
}
