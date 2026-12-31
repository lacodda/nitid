//! The release gate for colour on two displays: **each screen is converted
//! for the display it is on.**
//!
//! The arithmetic is held by `gpu`'s own tests, which draw one picture for
//! two displays in turn and read back what each got. What no unit test
//! reaches is the wiring in the event loop: that the window `D` opens is
//! handed its own display's profile, and that the main window keeps its own.
//! Up to v0.46 both were converted for the primary display's.
//!
//! A machine with one display has one profile, so the other display here is
//! the stand-in `NITID_SECOND_SCREEN_HERE` opens beside the main window, and
//! `NITID_SECOND_SCREEN_PROFILE` gives it a profile of another colour. The
//! startup report then says what each screen is converted into.

#![cfg(windows)]

mod common;

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::window::{Key, Running, press, window_titled};

/// How long the viewer is given to say something, on a slow test machine.
const PATIENCE: Duration = Duration::from_secs(30);

const D: Key = (b'D', 0x20);

/// What the stand-in television's profile calls itself: a name no display
/// this runs on is going to have.
const TELEVISION: &str = "nitid gate television (Display P3)";

/// The lines the viewer writes to stderr, read as they come.
struct Said {
    lines: mpsc::Receiver<String>,
    heard: Vec<String>,
}

impl Said {
    fn of(child: &mut Child) -> Self {
        let stderr = child.stderr.take().expect("stderr was piped");
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        Self { lines, heard: Vec::new() }
    }

    /// The first line containing `wanted`, waiting for it if it has not come
    /// yet; `None` when the viewer stopped talking without saying it.
    fn line_with(&mut self, wanted: &str) -> Option<String> {
        if let Some(line) = self.heard.iter().find(|line| line.contains(wanted)) {
            return Some(line.clone());
        }
        let deadline = Instant::now() + PATIENCE;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let line = self.lines.recv_timeout(left).ok()?;
            self.heard.push(line.clone());
            if line.contains(wanted) {
                return Some(line);
            }
        }
        None
    }

    fn all(&self) -> String {
        self.heard.join("\n")
    }
}

/// `D` opens the other display converted for that display's profile — the
/// television's — while the main window stays converted for its own.
#[test]
fn the_other_display_is_converted_for_its_own_profile() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let data = tempfile::tempdir().expect("a place for the viewer's own files");
    let picture = folder.path().join("a.png");
    image::RgbImage::from_pixel(48, 32, image::Rgb([200, 120, 80]))
        .save(&picture)
        .expect("writing a picture");

    let mut television = moxcms::ColorProfile::new_display_p3();
    television.description = Some(moxcms::ProfileText::PlainString(TELEVISION.to_string()));
    let profile = folder.path().join("television.icm");
    std::fs::write(&profile, television.encode().expect("encoding a profile")).expect("writing a profile");

    let mut child = common::keep_data_in(&mut Command::new(env!("CARGO_BIN_EXE_nitid")), data.path())
        .arg(&picture)
        .env("NITID_NO_SINGLE_INSTANCE", "1")
        .env("NITID_STARTUP_REPORT", "1")
        .env("NITID_SECOND_SCREEN_HERE", "1")
        .env("NITID_SECOND_SCREEN_PROFILE", &profile)
        .stderr(Stdio::piped())
        .spawn()
        .expect("starting the viewer");
    let mut said = Said::of(&mut child);
    let running = Running(child);

    let Some(main) = said.line_with("nitid: display profile: ") else {
        nitid::testing::skip(&format!("the viewer could not open a window here:\n{}", said.all()));
        return;
    };
    assert!(!main.contains(TELEVISION), "the main window was given the other display's profile: {main}");
    if said.line_with("first pixels in").is_none() {
        nitid::testing::skip(&format!("the viewer drew nothing here:\n{}", said.all()));
        return;
    }

    let deadline = Instant::now() + PATIENCE;
    let window = loop {
        // The one with the picture's name: the program says its own first.
        if let Some(window) = window_titled(running.0.id(), " — nitid") {
            break window;
        }
        assert!(Instant::now() < deadline, "the viewer never showed its window:\n{}", said.all());
        std::thread::sleep(Duration::from_millis(50));
    };

    press(window, D);
    let opened = said
        .line_with("other display opened")
        .unwrap_or_else(|| panic!("D opened no other display:\n{}", said.all()));
    assert!(
        opened.contains(&format!("converting into {TELEVISION}")) || opened.contains("in HDR, converting into scRGB"),
        "the other display was not converted for its own profile: {opened}"
    );
}
