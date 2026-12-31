//! The settings file, with a viewer open over it.
//!
//! What is written into the file while a viewer runs - by hand, by a second
//! viewer, by another version - is not the viewer's to undo when it closes
//! (ADR 0064). How the lines are put together is held by the unit tests; that
//! a closing viewer goes about it that way is seen only here.

#![cfg(windows)]

mod common;

use common::window::Viewer;

#[test]
fn a_viewer_that_closes_writes_only_what_it_changed() {
    let folder = tempfile::tempdir().expect("a place for the picture");
    let picture = folder.path().join("a.png");
    common::picture(&picture, 90);

    let mut viewer = Viewer::open_unrecorded(&picture, "# mine\nwheel = zoom\nunits = furlongs\n");
    std::fs::write(viewer.settings(), "# mine, and more\nwheel = step\nunits = furlongs\nof_a_later_version = 7\n").expect("writing the settings");
    viewer.close();

    let kept = std::fs::read_to_string(viewer.settings()).expect("reading the settings");
    assert!(
        kept.starts_with("# mine, and more\nwheel = step\nunits = furlongs\nof_a_later_version = 7\n"),
        "{kept}"
    );
    // And its own is there: where the window was, and what the file had no
    // line for.
    assert!(kept.contains("\nwindow_position = "), "{kept}");
    assert!(kept.contains("\norder = name\n"), "{kept}");
}
