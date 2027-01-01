//! A viewer started for a test, driven and read from outside.
//!
//! Keys are posted to its window as messages, the way it is driven where there
//! is no desktop to type at, and so is the pointer: the real one stays where the
//! person left it. What it shows is read from its title, from the frames it was
//! asked to write down (`NITID_FRAME_RECORD`), and from what it tells a screen
//! reader, which is where a control is found by its name.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_NamePropertyId};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetKeyboardState, VK_CONTROL, VK_LCONTROL};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_BOTTOM, IsWindowVisible, MSG, PM_NOREMOVE, PeekMessageW,
    PostMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WHEEL_DELTA, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};
use windows::core::{BOOL, BSTR};

/// How long the window is given to show a change: a slow test machine's worth.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// A letter key by its virtual code and the scan code a US keyboard gives it.
///
/// Letters, and keys with a name of their own: a key posted as a message comes
/// with no character, so a digit or a sign says nothing.
pub type Key = (u8, u32);

pub const ESCAPE: Key = (0x1B, 0x01);

/// The viewer with its window up. Closed, and waited for, when it is dropped.
pub struct Viewer {
    process: Running,
    window: HWND,
    frames: Option<PathBuf>,
    /// Its settings go here when it closes, not into those of whoever runs the
    /// test.
    data: tempfile::TempDir,
}

impl Viewer {
    pub fn open(picture: &Path) -> Self {
        Self::start(picture, "", true)
    }

    /// The same, with these lines in its settings.
    pub fn open_with(picture: &Path, settings: &str) -> Self {
        Self::start(picture, settings, true)
    }

    /// And with no record of its frames: one takes a debug build the better
    /// part of a second.
    pub fn open_unrecorded(picture: &Path, settings: &str) -> Self {
        Self::start(picture, settings, false)
    }

    fn start(picture: &Path, settings: &str, recorded: bool) -> Self {
        // A test is not told of a display's scale unless it asks to be, and
        // Windows then gives it made-up pixels for every window that was.
        // SAFETY: changes only what this thread is told.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let data = tempfile::tempdir().expect("a place for settings");
        let kept = settings_in(data.path());
        std::fs::create_dir_all(kept.parent().expect("a folder of its own")).expect("a place for settings");
        std::fs::write(kept, settings).expect("writing the settings");
        let frames = recorded.then(|| data.path().join("frame.png"));
        let process = super::keep_data_in(&mut Command::new(env!("CARGO_BIN_EXE_nitid")), data.path())
            .arg(picture)
            .env("NITID_NO_SINGLE_INSTANCE", "1")
            .envs(frames.iter().map(|frames| ("NITID_FRAME_RECORD", frames)))
            .spawn()
            .expect("starting the viewer");

        let process = Running(process);
        let window = window_once_up(process.0.id());
        // Behind every other window: whoever is at the machine goes on with
        // what they were doing, and their pointer does not cross the test.
        // SAFETY: a change of the order of a window that is up.
        let _ = unsafe { SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        Self { process, window, frames, data }
    }

    pub fn press(&self, key: Key) {
        press(self.window, key);
    }

    /// Press a key with Ctrl held down, which stays so until `seen` returns.
    ///
    /// A message does not say what else is held: the window asks its own
    /// thread's keyboard, and that is what is told here. The keyboard of
    /// whoever is at the machine is another one.
    pub fn press_with_ctrl(&self, key: Key, seen: impl FnOnce()) {
        let mut keys = [0u8; 256];
        // SAFETY: this thread is given a queue by looking into it, joined to
        // the window's for as long as the key is held, and parted from it.
        unsafe {
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
            let (here, there) = (GetCurrentThreadId(), GetWindowThreadProcessId(self.window, None));
            AttachThreadInput(here, there, true).ok().expect("joining the window's keyboard");
            keys[usize::from(VK_CONTROL.0)] = 0x80;
            keys[usize::from(VK_LCONTROL.0)] = 0x80;
            SetKeyboardState(&keys).expect("holding Ctrl");
            self.press(key);
            seen();
            SetKeyboardState(&[0; 256]).expect("letting Ctrl go");
            let _ = AttachThreadInput(here, there, false);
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

    /// Press the left button of the mouse on a point of the window, in its own
    /// physical pixels.
    ///
    /// All of it at once: the real pointer is somewhere else, so Windows
    /// answers a posted movement with word that the pointer has left, and a
    /// press whose pointer leaves before the button is let go is no click.
    pub fn click(&self, at: POINT) {
        let there = LPARAM(((at.y as u16 as isize) << 16) | at.x as u16 as isize);
        let held = WPARAM(MK_LBUTTON.0 as usize);
        for (message, with) in [(WM_MOUSEMOVE, WPARAM(0)), (WM_LBUTTONDOWN, held), (WM_LBUTTONUP, WPARAM(0))] {
            // SAFETY: posting to a window of a process this test started.
            unsafe { PostMessageW(Some(self.window), message, with, there) }.expect("pressing the button");
        }
    }

    /// Take hold of one point of the window with the left button and let go of
    /// it at another: all at once, for the reason a click is.
    pub fn drag(&self, from: POINT, to: POINT) {
        let packed = |at: POINT| LPARAM(((at.y as u16 as isize) << 16) | at.x as u16 as isize);
        let held = WPARAM(MK_LBUTTON.0 as usize);
        for (message, with, at) in [
            (WM_MOUSEMOVE, WPARAM(0), from),
            (WM_LBUTTONDOWN, held, from),
            (WM_MOUSEMOVE, held, to),
            (WM_LBUTTONUP, WPARAM(0), to),
        ] {
            // SAFETY: posting to a window of a process this test started.
            unsafe { PostMessageW(Some(self.window), message, with, packed(at)) }.expect("dragging with the button");
        }
    }

    /// Make what is inside the window's frame this many logical pixels.
    pub fn resize(&self, (width, height): (u32, u32)) {
        let physical = |points: u32| (points as f32 * self.scale_factor()).round() as i32;
        let (mut inside, mut whole) = (RECT::default(), RECT::default());
        // SAFETY: queries about a window that is up, and a change of its size.
        unsafe {
            GetClientRect(self.window, &mut inside).expect("the window has a size");
            GetWindowRect(self.window, &mut whole).expect("the window has a size");
            SetWindowPos(
                self.window,
                None,
                0,
                0,
                physical(width) + (whole.right - whole.left) - inside.right,
                physical(height) + (whole.bottom - whole.top) - inside.bottom,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .expect("the window takes another size");
    }

    /// The middle of the control called `name`, in the window's own physical
    /// pixels, if there is one now: found as a screen reader finds it.
    pub fn control(&self, name: &str) -> Option<POINT> {
        self.controls(name).into_iter().next()
    }

    /// All the controls called `name`, the highest in the window first.
    pub fn controls(&self, name: &str) -> Vec<POINT> {
        let mut found = self.find(name).unwrap_or_default();
        found.sort_by_key(|at| at.y);
        found
    }

    /// Everything the window says to a screen reader, in its order: what a
    /// failure on a machine nobody is at has to show for itself.
    pub fn words(&self) -> Vec<String> {
        // SAFETY: as in `find`.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let found = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).and_then(|automation: IUIAutomation| {
                automation
                    .ElementFromHandle(self.window)?
                    .FindAll(TreeScope_Descendants, &automation.CreateTrueCondition()?)
            });
            let Ok(found) = found else {
                return Vec::new();
            };
            (0..found.Length().unwrap_or(0))
                .filter_map(|index| found.GetElement(index).and_then(|element| element.CurrentName()).ok())
                .map(|name| name.to_string())
                .filter(|name| !name.is_empty())
                .collect()
        }
    }

    fn find(&self, name: &str) -> Option<Vec<POINT>> {
        // SAFETY: asking for what COM needs once a thread; asked again, it
        // says so and does nothing.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // SAFETY: Windows' own class, asked for by its own name; the calls
        // after it are queries about a window that is up.
        unsafe {
            let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).expect("Windows has UI Automation");
            let called = automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(name)))
                .expect("a condition on a name");
            let found = automation.ElementFromHandle(self.window).ok()?.FindAll(TreeScope_Descendants, &called).ok()?;
            let mut origin = POINT::default();
            let _ = ClientToScreen(self.window, &mut origin);
            let middle = |index| {
                let there = found.GetElement(index).ok()?.CurrentBoundingRectangle().ok()?;
                Some(POINT {
                    x: (there.left + there.right) / 2 - origin.x,
                    y: (there.top + there.bottom) / 2 - origin.y,
                })
            };
            Some((0..found.Length().ok()?).filter_map(middle).collect())
        }
    }

    /// Wait for the control called `name` to be there, or to be gone.
    #[track_caller]
    pub fn waits_for(&self, name: &str, there: bool) -> Option<POINT> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let found = self.control(name);
            if found.is_some() == there {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "{name:?} is {}, titled {:?}",
                if there { "nowhere" } else { "still there" },
                self.title()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The file it keeps its settings in.
    pub fn settings(&self) -> PathBuf {
        settings_in(self.data.path())
    }

    /// Close it as a person does, and see it end.
    pub fn close(&mut self) {
        // SAFETY: posting to a window of a process this test started.
        unsafe { PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.expect("closing the window");
        ends_within(&mut self.process.0, PATIENCE).expect("the viewer did not close");
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.process.0.try_wait(), Ok(None))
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
        let frames = self.frames.as_ref().expect("a viewer that records its frames");
        let deadline = Instant::now() + PATIENCE;
        let mut last = None;
        loop {
            if let Some(frame) = image::open(frames).ok().map(|frame| frame.to_rgb8()) {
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
                "the window never showed it; last seen: {last:?}, titled {:?}, saying {:?}",
                self.title(),
                self.words()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn settings_in(data: &Path) -> PathBuf {
    data.join("lacodda").join("nitid").join("settings.conf")
}

/// A program a test started: asked to close, and waited for, however the test
/// ends.
pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(window) = window_of(self.0.id()) {
            // SAFETY: posting to a window of a process this test started.
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        if ends_within(&mut self.0, Duration::from_secs(10)).is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Wait for a process to end by itself, and say how it did.
pub fn ends_within(child: &mut Child, patience: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + patience;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Press a key on the window: down and up, with the scan code that turns it
/// into its letter.
pub fn press(window: HWND, (virtual_key, scan_code): Key) {
    let down = 1 | (scan_code << 16);
    let up = down | (1 << 30) | (1 << 31);
    // SAFETY: posting to a window of a process this test started.
    unsafe {
        PostMessageW(Some(window), WM_KEYDOWN, WPARAM(usize::from(virtual_key)), LPARAM(down as isize)).expect("posting the key");
        PostMessageW(Some(window), WM_KEYUP, WPARAM(usize::from(virtual_key)), LPARAM(up as isize)).expect("posting the key");
    }
}

/// The window of a process that is starting.
#[track_caller]
pub fn window_once_up(process: u32) -> HWND {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(window) = window_of(process) {
            return window;
        }
        assert!(Instant::now() < deadline, "the viewer never showed a window");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait for the title to say something, and return what it says.
#[track_caller]
pub fn title_saying(window: HWND, wanted: &str) -> String {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let now = title(window);
        if now.starts_with(wanted) {
            return now;
        }
        assert!(Instant::now() < deadline, "the title never said {wanted:?}; it says {now:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The visible window of a process, once it has one.
pub fn window_of(process: u32) -> Option<HWND> {
    window_titled(process, "nitid")
}

/// The same, whose title ends in `ending`: a viewer that shows a picture on
/// two displays has a window on each.
pub fn window_titled(process: u32, ending: &str) -> Option<HWND> {
    struct Search<'a> {
        process: u32,
        ending: &'a str,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the struct below, alive for the enumeration.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: plain queries about a window handle Windows just gave us.
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
        if owner == search.process && unsafe { IsWindowVisible(window) }.as_bool() && title(window).ends_with(search.ending) {
            search.found = Some(window);
            return false.into();
        }
        true.into()
    }
    let mut search = Search { process, ending, found: None };
    // SAFETY: the callback only touches `search`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut search as *mut _ as isize)) };
    search.found
}

pub fn title(window: HWND) -> String {
    let mut text = [0u16; 512];
    // SAFETY: the buffer is as long as it says.
    let length = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}
