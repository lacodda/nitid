//! A viewer started for a test, driven and read from outside.
//!
//! Keys are posted to its window as messages, the way it is driven where there
//! is no desktop to type at. What it shows is read from its title and from the
//! frames it was asked to write down (`NITID_FRAME_RECORD`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WHEEL_DELTA, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL,
};
use windows::core::BOOL;

/// How long the window is given to show a change: a slow test machine's worth.
const PATIENCE: Duration = Duration::from_secs(20);

/// A letter key by its virtual code and the scan code a US keyboard gives it.
///
/// Letters only: a key posted as a message comes with no character, and a
/// letter is the one thing the viewer reads off the key itself.
pub type Key = (u8, u32);

/// The viewer with its window up. Closed, and waited for, when it is dropped.
pub struct Viewer {
    process: Child,
    window: HWND,
    frames: PathBuf,
    /// Its settings go here when it closes, not into those of whoever runs the
    /// test.
    _data: tempfile::TempDir,
}

impl Viewer {
    pub fn open(picture: &Path) -> Self {
        let data = tempfile::tempdir().expect("a place for settings");
        let frames = data.path().join("frame.png");
        let process = super::keep_data_in(&mut Command::new(env!("CARGO_BIN_EXE_nitid")), data.path())
            .arg(picture)
            .env("NITID_NO_SINGLE_INSTANCE", "1")
            .env("NITID_FRAME_RECORD", &frames)
            .spawn()
            .expect("starting the viewer");

        let deadline = Instant::now() + PATIENCE;
        let window = loop {
            if let Some(window) = window_of(process.id()) {
                break window;
            }
            assert!(Instant::now() < deadline, "the viewer never showed a window");
            std::thread::sleep(Duration::from_millis(50));
        };
        Self {
            process,
            window,
            frames,
            _data: data,
        }
    }

    pub fn press(&self, (virtual_key, scan_code): Key) {
        let down = 1 | (scan_code << 16);
        let up = down | (1 << 30) | (1 << 31);
        // SAFETY: posting to a window of a process this test started.
        unsafe {
            PostMessageW(Some(self.window), WM_KEYDOWN, WPARAM(usize::from(virtual_key)), LPARAM(down as isize)).expect("posting the key");
            PostMessageW(Some(self.window), WM_KEYUP, WPARAM(usize::from(virtual_key)), LPARAM(up as isize)).expect("posting the key");
        }
    }

    /// Turn the wheel over the middle of the window, away from oneself.
    pub fn wheel(&self, notches: u32) {
        let mut room = RECT::default();
        // SAFETY: a query about a window that is up.
        unsafe { GetClientRect(self.window, &mut room) }.expect("the window has a size");
        let middle = POINT {
            x: room.right / 2,
            y: room.bottom / 2,
        };
        let packed = |point: POINT| LPARAM(((point.y as u16 as isize) << 16) | point.x as u16 as isize);
        for _ in 0..notches {
            // The wheel says where it is on the screen, the pointer where it
            // is in the window.
            let mut there = middle;
            // SAFETY: posting to a window of a process this test started.
            unsafe {
                let _ = ClientToScreen(self.window, &mut there);
                PostMessageW(Some(self.window), WM_MOUSEMOVE, WPARAM(0), packed(middle)).expect("moving the pointer");
                PostMessageW(Some(self.window), WM_MOUSEWHEEL, WPARAM((WHEEL_DELTA as usize) << 16), packed(there)).expect("turning the wheel");
            }
        }
    }

    pub fn title(&self) -> String {
        title(self.window)
    }

    /// Physical pixels to a logical one, where the window is.
    pub fn scale_factor(&self) -> f32 {
        // SAFETY: a query about a window that is up.
        unsafe { GetDpiForWindow(self.window) as f32 / 96.0 }
    }

    /// Wait until what is on screen gives an answer `right` accepts, and return
    /// it. The last answer is what a failure shows.
    #[track_caller]
    pub fn until<T: std::fmt::Debug>(&self, look: impl Fn(&str, &image::RgbImage) -> Option<T>, right: impl Fn(&T) -> bool) -> T {
        let deadline = Instant::now() + PATIENCE;
        let mut last = None;
        loop {
            if let Some(frame) = image::open(&self.frames).ok().map(|frame| frame.to_rgb8()) {
                let seen = look(&self.title(), &frame);
                if let Some(answer) = seen {
                    if right(&answer) {
                        return answer;
                    }
                    last = Some(answer);
                }
            }
            assert!(
                Instant::now() < deadline,
                "the window never showed it; last seen: {last:?}, titled {:?}",
                self.title()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        // SAFETY: as above.
        let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.process.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The visible window of a process, once it has one.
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
        if owner == search.process && unsafe { IsWindowVisible(window) }.as_bool() && title(window).ends_with("nitid") {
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
