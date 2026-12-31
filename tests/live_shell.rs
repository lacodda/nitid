//! The release gate for what Explorer starts: **a folder, and a look.**
//!
//! "Open with nitid" on a folder runs the viewer with the folder, and the
//! unit tests in `src/folder.rs` hold the listing it reads; they would pass
//! just as well with the window still opening the folder's parent, which is
//! what it did before. The space bar in Explorer reaches the viewer as a look,
//! and what a look is — a window the space bar sends away again — lives in
//! the event loop, where no unit test reaches. So this gate runs the real
//! viewer and reads its window's title, the way `live_follow` does, and
//! starts the real resident.
//!
//! Explorer itself is not driven here: pressing its space bar takes the
//! foreground from whoever is at the machine. What it is asked — what is
//! selected — is held by `resident::explorer`'s live test and by the release's
//! live run.

#![cfg(windows)]

mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_KEYUP};

use common::window::{PATIENCE, Running, ends_within, title, title_saying, window_once_up};
use common::{binary, picture};

/// An instance of this test's own, so nothing here talks to the viewer — or
/// the resident — of whoever runs it.
fn instance_id(tag: &str) -> String {
    format!("shell{}{tag}", std::process::id())
}

/// What Windows sends of the space bar, with its scan code: it went down, it
/// is down still, it was let go.
const SPACE: usize = 0x20;
const DOWN: isize = 1 | (0x39 << 16);
const DOWN_STILL: isize = DOWN | (1 << 30);
const UP: isize = DOWN_STILL | (1 << 31);

/// Press the space bar on the window: down and up.
fn press_space(window: HWND) {
    // SAFETY: posting to a window of a process this test started.
    unsafe {
        PostMessageW(Some(window), WM_KEYDOWN, WPARAM(SPACE), LPARAM(DOWN)).expect("posting the key");
        PostMessageW(Some(window), WM_KEYUP, WPARAM(SPACE), LPARAM(UP)).expect("posting the key");
    }
}

/// The space bar still down from before the window was there, repeating, and
/// then let go.
fn let_go_of_space(window: HWND) {
    // SAFETY: as above.
    unsafe {
        for _ in 0..5 {
            PostMessageW(Some(window), WM_KEYDOWN, WPARAM(SPACE), LPARAM(DOWN_STILL)).expect("posting the key");
        }
        PostMessageW(Some(window), WM_KEYUP, WPARAM(SPACE), LPARAM(UP)).expect("posting the key");
    }
}

/// A viewer started the way Explorer starts one, with its own instance and
/// its settings kept in `data`.
fn viewer(data: &Path, id: &str, arguments: &[&std::ffi::OsStr]) -> Command {
    let mut command = Command::new(binary("nitid.exe"));
    common::keep_data_in(&mut command, data).env("NITID_INSTANCE_ID", id).args(arguments);
    command
}

/// "Open with nitid" on a folder: the folder's own pictures, from the first
/// by name — not its parent's, and not whichever the disk listed first.
#[test]
fn a_folder_opens_on_its_first_picture() {
    let parent = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for settings");
    picture(&parent.path().join("beside.png"), 5);
    let shoot = parent.path().join("shoot");
    std::fs::create_dir(&shoot).expect("creating a folder");
    for (name, shade) in [("c.png", 60), ("a.png", 120), ("b.png", 180)] {
        picture(&shoot.join(name), shade);
    }

    let id = instance_id("folder");
    let running = Running(viewer(data.path(), &id, &[shoot.as_os_str()]).spawn().expect("starting the viewer"));
    let window = window_once_up(running.0.id());
    title_saying(window, "a.png — 1 of 3");
}

/// A folder handed to a window already open takes the window over: it is a
/// place to walk, not one more file in the walk that was going on.
#[test]
fn a_folder_handed_over_takes_the_window_over() {
    let elsewhere = tempfile::tempdir().expect("a temporary folder");
    let shoot = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for settings");
    picture(&elsewhere.path().join("x.png"), 30);
    for (name, shade) in [("b.png", 90), ("a.png", 150)] {
        picture(&shoot.path().join(name), shade);
    }

    let id = instance_id("handover");
    let first = elsewhere.path().join("x.png");
    let running = Running(viewer(data.path(), &id, &[first.as_os_str()]).spawn().expect("starting the viewer"));
    let window = window_once_up(running.0.id());
    title_saying(window, "x.png");

    let mut messenger = viewer(data.path(), &id, &[shoot.path().as_os_str()])
        .spawn()
        .expect("starting the second launch");
    let status = ends_within(&mut messenger, PATIENCE).expect("the second launch opened a window instead of handing over");
    assert!(status.success(), "the second launch failed: {status:?}");
    title_saying(window, "a.png — 1 of 2");
}

/// A folder with no picture in it opens on the folders the viewer has been
/// to, rather than on an empty canvas.
#[test]
fn a_folder_without_pictures_opens_the_start_screen() {
    let empty = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for settings");
    std::fs::write(empty.path().join("notes.txt"), b"not a picture").expect("writing a file");

    let id = instance_id("empty");
    let running = Running(viewer(data.path(), &id, &[empty.path().as_os_str()]).spawn().expect("starting the viewer"));
    let window = window_once_up(running.0.id());
    title_saying(window, "Recent");
}

/// A look the space bar started is ended by the space bar: the window it
/// opened closes, and nothing of it stays behind.
#[test]
fn the_space_bar_closes_the_window_a_look_opened() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for settings");
    let looked_at = folder.path().join("a.png");
    picture(&looked_at, 70);
    picture(&folder.path().join("b.png"), 140);

    let id = instance_id("peek");
    let mut running = Running(
        viewer(data.path(), &id, &["--peek".as_ref(), looked_at.as_os_str()])
            .spawn()
            .expect("starting the viewer"),
    );
    let window = window_once_up(running.0.id());
    title_saying(window, "a.png — 1 of 2");

    press_space(window);
    let status = ends_within(&mut running.0, PATIENCE).expect("the space bar did not end the look");
    assert!(status.success(), "the viewer ended badly: {status:?}");
}

/// The press that asked for a look is still down when the window comes up, and
/// Windows repeats it there until the finger lifts. That ends nothing: a look
/// closed by the press that opened it is a window that flashes.
#[test]
fn the_press_that_asked_for_a_look_does_not_end_it() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for settings");
    let looked_at = folder.path().join("a.png");
    picture(&looked_at, 90);
    picture(&folder.path().join("b.png"), 160);

    let id = instance_id("held");
    let mut running = Running(
        viewer(data.path(), &id, &["--peek".as_ref(), looked_at.as_os_str()])
            .spawn()
            .expect("starting the viewer"),
    );
    let window = window_once_up(running.0.id());
    title_saying(window, "a.png — 1 of 2");

    let_go_of_space(window);
    assert!(
        ends_within(&mut running.0, Duration::from_secs(1)).is_none(),
        "the press that asked for the look ended it"
    );
    assert!(title(window).starts_with("a.png"), "it walked the folder instead: {:?}", title(window));

    press_space(window);
    ends_within(&mut running.0, PATIENCE).expect("the space bar pressed again did not end the look");
}

/// A look at a window that was already open does not close it — it was the
/// person's before the look — and once the look is over the space bar walks
/// the folder again, as it always has.
#[test]
fn a_look_at_an_open_window_leaves_it_open() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for settings");
    let first = folder.path().join("a.png");
    let looked_at = folder.path().join("b.png");
    picture(&first, 40);
    picture(&looked_at, 200);

    let id = instance_id("raised");
    let mut running = Running(viewer(data.path(), &id, &[first.as_os_str()]).spawn().expect("starting the viewer"));
    let window = window_once_up(running.0.id());
    title_saying(window, "a.png — 1 of 2");

    let mut messenger = viewer(data.path(), &id, &["--peek".as_ref(), looked_at.as_os_str()])
        .spawn()
        .expect("starting the look");
    let status = ends_within(&mut messenger, PATIENCE).expect("the look opened a window instead of handing over");
    assert!(status.success(), "the look failed: {status:?}");
    title_saying(window, "b.png — 2 of 2");

    // The first space ends the look and steps nowhere; the second walks. Had
    // the first one walked, two would have come back round to b.png.
    press_space(window);
    press_space(window);
    title_saying(window, "a.png — 1 of 2");
    assert!(
        running.0.try_wait().expect("asking after the viewer").is_none(),
        "the look closed a window it did not open"
    );
}

/// One resident per session: a second one started beside the first leaves at
/// once, and the first goes when told — which is what installing over it and
/// uninstalling it both rely on.
#[test]
fn one_resident_at_a_time_and_gone_when_told() {
    let id = instance_id("resident");
    let data = tempfile::tempdir().expect("a place for what it leaves word of");
    let resident = || {
        common::keep_data_in(&mut Command::new(binary("nitidw.exe")), data.path())
            .arg("--resident")
            .env("NITID_INSTANCE_ID", &id)
            .spawn()
            .expect("starting the resident")
    };
    let word = || std::fs::read_to_string(data.path().join("lacodda").join("nitid").join(format!("resident{id}"))).unwrap_or_default();

    let mut first = Running(resident());
    let deadline = Instant::now() + PATIENCE;
    while !nitid::testing::resident_running(&id) {
        assert!(Instant::now() < deadline, "the resident never came up");
        std::thread::sleep(Duration::from_millis(50));
    }

    // Guarded like the first: a second resident that stayed would otherwise
    // outlive the test holding its output, and the run would never end.
    let mut second = Running(resident());
    let status = ends_within(&mut second.0, PATIENCE).expect("a second resident stayed beside the first");
    assert!(status.success(), "the second resident failed: {status:?}");
    assert!(
        first.0.try_wait().expect("asking after the resident").is_none(),
        "the first resident went when a second came"
    );

    assert!(
        nitid::testing::stop_resident(&id).expect("telling the resident to go"),
        "no resident was found to stop"
    );
    let status = ends_within(&mut first.0, PATIENCE).expect("the resident did not go when told");
    assert!(status.success(), "the resident ended badly: {status:?}");
    assert!(word().contains("how = told"), "it left no word of how it went: {:?}", word());
    assert!(!nitid::testing::resident_running(&id));
    assert!(!nitid::testing::stop_resident(&id).expect("asking again"), "a resident was stopped twice");
}

/// A window the console binary opened is pinned as the windowed viewer.
///
/// The taskbar starts a pin with the executable of the window it was made
/// from, unless the window says otherwise, and a window `nitid.exe` opened from
/// a terminal flashed a console on every start from its pin. The shell reads
/// what the window says from another process, the way this test does: so
/// what it finds here is what a pin made now would start.
#[test]
fn a_pin_made_from_a_console_window_starts_the_windowed_viewer() {
    use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand, PKEY_AppUserModel_RelaunchIconResource};
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};

    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for settings");
    let first = folder.path().join("a.png");
    picture(&first, 90);

    let id = instance_id("pin");
    let running = Running(viewer(data.path(), &id, &[first.as_os_str()]).spawn().expect("starting the viewer"));
    let window = window_once_up(running.0.id());
    title_saying(window, "a.png");

    let read = |key| -> String {
        // SAFETY: reads of a window handle Windows gave this test.
        unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(window).and_then(|store| store.GetValue(key)) }
            .map(|value| value.to_string())
            .unwrap_or_default()
    };
    // Said after the first frame, so it may come a moment after the title.
    let deadline = Instant::now() + PATIENCE;
    let command = loop {
        let command = read(&PKEY_AppUserModel_RelaunchCommand);
        if !command.is_empty() {
            break command;
        }
        assert!(Instant::now() < deadline, "the window never said how it is started again");
        std::thread::sleep(Duration::from_millis(50));
    };
    let windowed = format!("\"{}\"", binary("nitidw.exe").display());
    assert_eq!(command, windowed, "a pin would start something other than the windowed viewer");
    assert_eq!(
        read(&PKEY_AppUserModel_ID),
        "lacodda.nitid",
        "the shell reads the rest only under the window's own id"
    );
    assert!(
        read(&PKEY_AppUserModel_RelaunchIconResource).starts_with(&binary("nitidw.exe").display().to_string()),
        "the pin's icon is not the viewer's"
    );
}
