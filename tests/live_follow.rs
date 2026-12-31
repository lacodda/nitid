//! The release gate for the folder watch: **does the open window notice?**
//!
//! The unit tests in `src/folder.rs` hold the listing to account when it is
//! read again, and they pass just as well with nothing ever reading it again:
//! the watch is started from the event loop after the first frame, and a
//! deleted line there would leave every unit test green and the feature dead.
//! So this gate runs the real viewer on a real folder and watches its window:
//! a picture written into the folder joins the count in the title, `N` puts
//! the newest up, the next picture written goes up by itself, and the picture
//! on screen deleted from outside gives way to the one before it.
//!
//! The key is posted to the window as a message, the way the viewer is driven
//! where there is no desktop to type at, and the title is read back with the
//! same call Explorer's taskbar uses. Windows-only, because both are.

#![cfg(windows)]

mod common;

use std::process::Command;
use std::time::Duration;

use common::window::{Key, Running, press, title_saying, window_once_up};
use common::{picture, viewer};

const N: Key = (b'N', 0x31);

#[test]
fn the_open_window_follows_the_folder() {
    let folder = tempfile::tempdir().expect("a folder to watch");
    // The viewer writes its settings when it closes; they go here, not into
    // the settings of whoever runs the test.
    let settings = tempfile::tempdir().expect("a place for settings");
    let first = folder.path().join("a.png");
    picture(&first, 10);

    let child = common::keep_data_in(&mut Command::new(viewer()), settings.path())
        .arg(&first)
        .env("NITID_NO_SINGLE_INSTANCE", "1")
        .spawn()
        .expect("starting the viewer");
    let running = Running(child);

    let window = window_once_up(running.0.id());
    title_saying(window, "a.png");

    // A picture written into the folder joins the walk — and, with nothing
    // followed, the window stays on the picture it was showing.
    std::thread::sleep(Duration::from_millis(1100));
    picture(&folder.path().join("b.png"), 90);
    title_saying(window, "a.png — 1 of 2");

    // N: the newest picture, now.
    press(window, N);
    title_saying(window, "b.png — 2 of 2");

    // And the next one written goes up by itself.
    std::thread::sleep(Duration::from_millis(1100));
    picture(&folder.path().join("c.png"), 170);
    title_saying(window, "c.png — 3 of 3");

    // The picture on screen deleted from outside gives way to the one before
    // it — it was the last of the folder, so there is no next one.
    std::fs::remove_file(folder.path().join("c.png")).expect("deleting the picture on screen");
    title_saying(window, "b.png — 2 of 2");

    drop(running);
}
