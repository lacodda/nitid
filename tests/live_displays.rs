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

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
};
use windows::core::BOOL;

/// How long the viewer is given to say something, on a slow test machine.
const PATIENCE: Duration = Duration::from_secs(30);

/// What the stand-in television's profile calls itself: a name no display
/// this runs on is going to have.
const TELEVISION: &str = "nitid gate television (Display P3)";

/// The viewer's visible window with the chrome, once it has one: the one
/// whose title names the program at the end.
fn window_of(process: u32) -> Option<HWND> {
    struct Search {
        process: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the struct below, alive for the enumeration.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: plain queries about a window handle Windows just gave us.
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
        if owner == search.process && unsafe { IsWindowVisible(window) }.as_bool() && title(window).ends_with(" — nitid") {
            search.found = Some(window);
            return false.into();
        }
        true.into()
    }
    let mut search = Search { process, found: None };
    // SAFETY: the callback only touches `search`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut search as *mut _ as isize)) };
    search.found
}

fn title(window: HWND) -> String {
    let mut text = [0u16; 512];
    // SAFETY: the buffer is as long as it says.
    let length = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

/// Press `D` on the window: down and up, with its virtual key and the scan
/// code of the key in that place, which is what the viewer reads letters by.
fn press_d(window: HWND) {
    const D: usize = 0x44;
    let down = 1 | (0x20 << 16);
    let up = down | (1 << 30) | (1 << 31);
    // SAFETY: posting to a window of a process this test started.
    unsafe {
        PostMessageW(Some(window), WM_KEYDOWN, WPARAM(D), LPARAM(down as isize)).expect("posting the key");
        PostMessageW(Some(window), WM_KEYUP, WPARAM(D), LPARAM(up as isize)).expect("posting the key");
    }
}

/// A viewer this test started, closed and waited for however the test ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(window) = window_of(self.0.id()) {
            // SAFETY: as above.
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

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
        eprintln!("skipping: the viewer could not open a window here:\n{}", said.all());
        return;
    };
    assert!(!main.contains(TELEVISION), "the main window was given the other display's profile: {main}");
    if said.line_with("first pixels in").is_none() {
        eprintln!("skipping: the viewer drew nothing here:\n{}", said.all());
        return;
    }

    let deadline = Instant::now() + PATIENCE;
    let window = loop {
        if let Some(window) = window_of(running.0.id()) {
            break window;
        }
        assert!(Instant::now() < deadline, "the viewer never showed its window:\n{}", said.all());
        std::thread::sleep(Duration::from_millis(50));
    };

    press_d(window);
    let opened = said
        .line_with("other display opened")
        .unwrap_or_else(|| panic!("D opened no other display:\n{}", said.all()));
    assert!(
        opened.contains(&format!("converting into {TELEVISION}")) || opened.contains("in HDR, converting into scRGB"),
        "the other display was not converted for its own profile: {opened}"
    );
}
