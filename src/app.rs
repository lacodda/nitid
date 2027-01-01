//! The window and the event loop.
//!
//! Redraws are event-driven: a still image costs no GPU time, which is what
//! lets a viewer sit open on a laptop without draining the battery. A playing
//! animation is the one exception, and a bounded one — the loop wakes for its
//! next frame and for nothing else, and pausing restores the silence.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowId};

use moxcms::ColorProfile;

use crate::animation::Player;
use crate::color::{self, ColorTransform};
use crate::compare::{self, Layout, Which};
use crate::config::{Arrangement, Config, Opening, Order, Wheel};
use crate::folder::Folder;
use crate::format::Format;
use crate::gpu::Renderer;
use crate::gpu::{Overlay, Painted, Pane, Screen, Slot};
use crate::hdr::Range;
use crate::histogram::Histogram;
use crate::image_source::{self, Depth, Fidelity, LoadedImage, Orientation};
use crate::interface::{Action, Interface, RecentAction, Request as MenuRequest, Status};
use crate::loader::{Asked, Decoded, Loader, Request};
use crate::minimap::Thumbnail;
use crate::pattern::Pattern;
use crate::slideshow::{self, Shuffle};
use crate::startup;
use crate::vector::VectorImage;
use crate::view::{FitMode, View};
use crate::watch::Watch;

/// A wheel notch is 120 units of a high-resolution scroll device; a trackpad
/// reports fractions of that, so dividing keeps both feeling the same.
const PIXELS_PER_NOTCH: f32 = 120.0;

/// The window size used before an image sets one.
const DEFAULT_WINDOW: (u32, u32) = (1280, 800);

/// How often the display is asked whether it is still in HDR mode, while the
/// viewer is on an HDR surface. A second is well under the time it takes to
/// look back at the screen after flipping the setting, and 140 µs of it.
const DISPLAY_WATCH_INTERVAL: Duration = Duration::from_secs(1);

/// How long the open folder has to be quiet before it is read again.
///
/// Windows reports a file being written as it is written, many times over;
/// reading the folder on each report would read it dozens of times for one
/// picture. A quarter of a second is past the burst a generator or a copy
/// makes and well under the time it takes to look at the screen.
const FOLDER_QUIET: Duration = Duration::from_millis(250);

/// The longest a folder that never goes quiet waits to be read — a long copy
/// into it, say — so its pictures still turn up while it goes on.
const FOLDER_PATIENCE: Duration = Duration::from_secs(2);

/// How soon a file that was still being written is looked at again, whether
/// or not the folder says anything more about it.
const FOLDER_RETRY: Duration = Duration::from_millis(400);

/// How long a closing viewer waits for the Jump List to be written: well past
/// what the shell takes, short enough that a shell that hangs does not keep a
/// closed viewer alive.
#[cfg(windows)]
const JUMP_LIST_PATIENCE: Duration = Duration::from_secs(1);

/// Run the viewer, optionally opening a file straight away.
///
/// `peek` says the window is a look from Explorer's space bar, which the
/// space bar sends away again (see `resident`).
pub fn run(paths: Vec<PathBuf>, peek: bool) -> Result<()> {
    start(paths, peek, None)
}

/// The same, for the process that owns the instance pipe.
///
/// The listener is handed over here rather than started earlier because it
/// needs the event loop's proxy to wake the window, and that does not exist
/// until the loop is built.
#[cfg(windows)]
pub fn run_owning(paths: Vec<PathBuf>, peek: bool, listener: crate::single::channel::Listener) -> Result<()> {
    start(paths, peek, Some(listener))
}

/// `listener` is `None` for a viewer that shares no window — either because
/// nothing was claimed, or because this is not Windows, where the whole
/// mechanism lives.
fn start(
    paths: Vec<PathBuf>,
    peek: bool,
    #[cfg(windows)] listener: Option<crate::single::channel::Listener>,
    #[cfg(not(windows))] listener: Option<()>,
) -> Result<()> {
    // The taskbar files a window under the name its process had when the
    // window appeared, so the name comes before anything else.
    #[cfg(windows)]
    crate::taskbar::claim_name();

    // A user event carries a finished background decode, a change in the
    // display, or files handed over by another instance, back to this thread.
    let event_loop = EventLoop::<Event>::with_user_event().build().context("creating the event loop")?;
    // Wait for input rather than spinning: nothing moves unless the user acts.
    event_loop.set_control_flow(ControlFlow::Wait);

    // A second instance wakes this loop the same way a finished decode does,
    // so nothing has to poll and a still image still costs no wakeups.
    #[cfg(windows)]
    if let Some(listener) = listener {
        let proxy = event_loop.create_proxy();
        listener.listen(move |handover| {
            let _ = proxy.send_event(Event::Open(handover));
        });
    }
    #[cfg(not(windows))]
    let _ = listener;

    let proxy = event_loop.create_proxy();
    let loader = Loader::new(move |decoded| {
        // The loop may already be gone if the window was closed mid-decode;
        // there is nobody left to tell, and that is fine.
        let _ = proxy.send_event(Event::Decoded(Box::new(decoded)));
    });

    let mut app = App::new(paths, loader, event_loop.create_proxy());
    // A look from Explorer is a Windows thing, like the hand-over.
    #[cfg(windows)]
    if peek {
        app.peek = Some(Peek::Started);
    }
    #[cfg(not(windows))]
    let _ = peek;
    event_loop.run_app(&mut app).context("running the viewer")?;

    app.into_result()
}

/// What reaches the event loop from elsewhere.
enum Event {
    /// A background decode finished.
    ///
    /// Boxed because a decode carries a whole image and a hand-over carries a
    /// list of paths: without it every event in the queue would be the size of
    /// the larger one.
    Decoded(Box<Decoded>),
    /// A histogram finished counting, for the file it names.
    ///
    /// The path is what makes it safe to arrive late: the user may have
    /// stepped to another image while the count ran, and a histogram of the
    /// picture they left is not a histogram of the one they are looking at.
    Counted(PathBuf, Box<Histogram>),
    /// Another instance handed these files over rather than opening a window.
    #[cfg(windows)]
    Open(crate::single::Handover),
    /// Something changed in a folder being listened to. The folder is named so
    /// that a word from a watch that has since been replaced — another folder
    /// opened in the meantime — is recognised and ignored.
    FolderChanged(PathBuf),
    /// The desktop's picture was changed, or could not be: the sentence to
    /// say, or why not.
    Wallpaper(Result<String, String>),
    /// What the schedule is doing, for the settings dialog.
    Scheduled(Option<String>),
    /// The print dialog sent the page to the printer, or the print system
    /// could not.
    Printed(crate::print::Outcome),
    /// A tile's picture for the start screen was made, or will not be.
    Pictured(crate::recent::pictures::Made),
    /// The hotkey was pressed, in whatever program had the keyboard.
    Hotkey,
    /// The newest picture in the remembered folders, found after a press of
    /// the hotkey — or none in any of them.
    Newest(Option<PathBuf>),
    /// Something asked of Windows did not happen, and why: Explorer would not
    /// show the file, or there was no asking which program to use.
    Unanswered(String),
    /// GitHub was asked about a newer release from the settings, and this is
    /// what came of it.
    #[cfg(windows)]
    Updates(crate::update::Said),
    /// A screen reader wants to know what is in the window, or asked for
    /// something in it to be pressed.
    Accessibility(egui_winit::accesskit_winit::Event),
    /// What was picked in the open dialog — nothing, when it was cancelled —
    /// or why the dialog could not be shown.
    Chosen(Result<Vec<PathBuf>, String>),
    /// A person removed lines from the Jump List: their folders are
    /// forgotten here too (`taskbar`).
    #[cfg(windows)]
    Unlisted,
}

impl From<egui_winit::accesskit_winit::Event> for Event {
    fn from(event: egui_winit::accesskit_winit::Event) -> Self {
        Self::Accessibility(event)
    }
}

/// The start screen, while it is up.
struct StartScreen {
    tiles: Vec<crate::interface::Tile>,
    /// The tile the keyboard is on.
    selected: usize,
}

/// A tile's picture as made so far this session.
struct Pictured {
    picture: Option<Arc<Thumbnail>>,
    /// Whether this is the final picture rather than the embedded thumbnail
    /// standing in for it.
    full: bool,
    /// When the file was written, as it was when the picture was made: a file
    /// written since is a different picture, and its tile is made again.
    modified: Option<std::time::SystemTime>,
}

/// What the viewer is showing, once a file has been opened.
struct Shown {
    /// A quarter turn the user asked for, on top of what the file asks for.
    ///
    /// A viewing transform: the file is untouched, and this goes away with the
    /// picture it belongs to — the next image is shown as its own metadata
    /// asks. Writing a rotation back to the file is a later version.
    turn: Orientation,
    /// Which file this is. Kept so a thumbnail can be told from the picture
    /// it stands in for: `Fidelity` alone says "this is a thumbnail", not
    /// "of what", and a step to the next file arrives as a thumbnail while
    /// the previous file is still what `shown` holds.
    path: PathBuf,
    orientation: Orientation,
    view: View,
    /// Whether this is the real image or the thumbnail standing in for it.
    fidelity: Fidelity,
    /// Whether this picture came from the clipboard rather than from a file.
    ///
    /// It has no path, so everything that names one has to know: the title,
    /// the Info panel, the eyedropper's lookup, and `Ctrl+Shift+C`, which has
    /// no path to copy. Kept as its own fact rather than inferred from an
    /// invented path, which would leak into the folder and the loader's cache.
    pasted: bool,
    /// The document a vector image was drawn from, kept so the picture can be
    /// drawn again when the zoom moves. `None` for raster images.
    vector: Option<VectorImage>,
    /// The size the vector image was last drawn at, in physical pixels.
    ///
    /// Compared against the size the current zoom asks for, so a redraw only
    /// happens when it would actually show more detail.
    rasterised_at: (u32, u32),
    /// The clock of an animated image. `None` for a still, which is to say
    /// nearly always.
    player: Option<Player>,
    /// The image's own size in pixels, after orientation — what the status
    /// line reports, and the one fact `View` keeps to itself.
    size: (u32, u32),
    /// What the bytes turned out to be, and at what depth.
    ///
    /// `None` for a picture pasted from the clipboard, which was never a file
    /// and so is in no format — said rather than answered with an invented
    /// variant nothing else would know what to do with.
    format: Option<Format>,
    depth: Depth,
    /// What the colour transform does, in the words a person would use.
    colour: String,
    /// What the file says about itself: camera, exposure, place.
    metadata: crate::metadata::Metadata,
    /// What this picture was judged to be worth, if anything.
    ///
    /// Read from the same bytes the metadata comes from rather than from a
    /// second trip to the disk, and kept here so the status line can say it
    /// without one either.
    mark: crate::cull::Mark,
    /// The file's size on disk. `None` when it cannot be asked for, which is
    /// a fact about the moment rather than about the file.
    file_size: Option<u64>,
    /// What tones this picture is made of, once something has asked.
    ///
    /// Counted only when the histogram is actually on screen, and on a worker
    /// thread when it is: a file nobody has asked to measure is not measured,
    /// which is what keeps the count off the path to the first pixel.
    histogram: Option<Histogram>,
    /// Whether a count for this picture is already running, so opening and
    /// closing the panel does not start a second one.
    counting: bool,
    /// A small copy of this picture, for the minimap.
    ///
    /// Made once the full image is in hand and kept until the picture changes
    /// — including a quarter turn, which changes the shape of the map. `None`
    /// for a thumbnail standing in: a map of the stand-in is the right scene
    /// at the wrong detail, and it would be replaced a moment later by one
    /// that looks identical.
    thumbnail: Option<Thumbnail>,
}

/// Two pictures on screen at once: the pinned one, and the one the arrow keys
/// walk.
struct Comparison {
    layout: Layout,
    pinned: Pinned,
    /// Where the line between the two is, side by side: how much of the way
    /// across, or down, the pinned one takes.
    ratio: f32,
    /// The blink's clock. Restarted whenever a blink begins, so it always
    /// opens on the picture that was already up.
    blink: compare::Blink,
    /// Which picture the last frame of a blink drew, so a wake-up that finds
    /// the same one still due draws nothing.
    drawn: Option<Which>,
}

impl Comparison {
    /// Which picture fills the window, while blinking.
    fn showing(&self, now: Instant) -> Which {
        self.blink.showing(now)
    }

    /// The two panes `area` is cut into, and which way.
    fn cut(&self, area: compare::Rect, arrangement: Arrangement, gutter: u32) -> (compare::Split, [compare::Rect; 2]) {
        let split = match arrangement {
            Arrangement::Vertical => compare::Split::Across,
            Arrangement::Horizontal => compare::Split::Down,
            Arrangement::Auto => compare::split_for(self.pinned.size, (area.2, area.3), gutter),
        };
        (split, compare::panes(area, split, gutter, self.ratio))
    }
}

/// Where the viewer lands when a comparison ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    /// On the pinned picture, framed as it was: the comparison was about it,
    /// and after a walk through a burst it is the one that beat the rest —
    /// the one a person then wants to mark.
    ToPinned,
    /// Where the arrow keys are: for a crop, which cuts the right-hand
    /// picture, and for a pinned file that has gone.
    Here,
}

/// The picture held beside the one on screen: the one to beat.
///
/// Everything the status line and the table say about it is copied here when
/// it is pinned, because from then on it is not the picture on screen, and
/// the facts about the picture on screen are what `Shown` holds.
struct Pinned {
    /// `None` for a picture pasted from the clipboard, which has no file.
    path: Option<PathBuf>,
    name: String,
    /// What the file asks for, and the turn the person gave it on top.
    file_orientation: Orientation,
    turn: Orientation,
    /// Its size, as it is shown: after both of those.
    size: (u32, u32),
    /// The size a vector picture was last drawn at, as `Shown` has it.
    rasterised_at: (u32, u32),
    format: Option<Format>,
    file_size: Option<u64>,
    metadata: crate::metadata::Metadata,
    mark: crate::cull::Mark,
    /// The pixels, once the whole picture is in hand — what the eyedropper
    /// reads and a drag hands over. `None` while an embedded thumbnail stands
    /// in for it on screen and the full decode is on its way.
    pixels: Option<Pixels>,
}

impl Pinned {
    fn orientation(&self) -> Orientation {
        self.file_orientation.then(self.turn)
    }
}

/// Where a pinned picture's pixels live.
enum Pixels {
    /// Shared with the loader, so pinning a sixty-megapixel photograph copies
    /// nothing.
    File(Arc<LoadedImage>),
    Pasted(Arc<crate::image_source::DecodedImage>),
}

impl Pixels {
    fn image(&self) -> &crate::image_source::DecodedImage {
        match self {
            Self::File(loaded) => &loaded.image,
            Self::Pasted(image) => image,
        }
    }

    fn profile(&self) -> Option<&ColorProfile> {
        match self {
            Self::File(loaded) => loaded.profile.as_ref(),
            // A clipboard bitmap carries no profile (ADR 0005, ADR 0020).
            Self::Pasted(_) => None,
        }
    }
}

/// A slideshow, while one runs.
struct Slideshow {
    order: SlideOrder,
    clock: slideshow::Clock,
    /// Whether the show put the window into full screen, and so takes it out
    /// again when it stops. A window that was full screen already is left as
    /// it was found.
    made_fullscreen: bool,
}

/// Which way a slideshow walks the folder.
enum SlideOrder {
    /// The folder's own order, round and round.
    Folder,
    /// A shuffled deck, dealt again every round.
    Shuffled(Shuffle),
}

impl SlideOrder {
    fn shuffled(&self) -> bool {
        matches!(self, Self::Shuffled(_))
    }
}

/// The picture shown again on another display, for the people in front of it.
///
/// A window of its own with a swapchain of its own on the same device (ADR
/// 0032): full screen on that display, with no chrome, no pointer and no
/// button on the taskbar, and never the one with the keyboard. What it shows
/// is worked out from the main window every time, so the two cannot drift.
struct Presentation {
    window: Arc<Window>,
    /// Which display it is on, so the next press can move it to the one after.
    monitor: MonitorHandle,
    /// What its last frame showed. A change anywhere that leaves this the same
    /// — the toolbar coming down at the laptop, a toast fading — draws nothing
    /// on the television.
    drawn: Option<Shot>,
    /// When its display was last asked about HDR, for the same watch the main
    /// window keeps.
    checked_at: Option<Instant>,
}

/// What one frame of the other display shows: everything that, changed,
/// would make it look different.
#[derive(PartialEq)]
struct Shot {
    /// The renderer's count of changes to the pictures themselves.
    generation: u64,
    size: (u32, u32),
    panes: Vec<Planned>,
}

/// One pane, worked out before anything is drawn into it.
#[derive(Clone, Copy, PartialEq)]
struct Planned {
    slot: Slot,
    rect: compare::Rect,
    view: View,
    orientation: Orientation,
}

impl Planned {
    fn pane(&self) -> Pane<'_> {
        Pane {
            slot: self.slot,
            rect: self.rect,
            view: &self.view,
            orientation: self.orientation,
        }
    }
}

struct App {
    /// The files to open once the window exists.
    initial: Vec<PathBuf>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    folder: Option<Folder>,
    shown: Option<Shown>,
    loader: Loader,
    /// A way to hand a finished background count back to this thread.
    proxy: EventLoopProxy<Event>,
    config: Config,
    /// The display profiles met so far, each file read once. Which one a
    /// screen is converted for lives with that screen in the renderer; ask
    /// [`App::primaries`] for the main one.
    displays: color::Displays,
    /// The display the main window was on when its profile was last asked
    /// for, so a drag within one display asks nothing at all.
    on_display: Option<MonitorHandle>,
    cursor: PhysicalPosition<f64>,
    /// The pointer has come into the window and has not said where it is.
    ///
    /// winit says nothing of a movement to where the pointer already was, and
    /// having left in between does not count for it. The interface forgets the
    /// place when the pointer leaves, so a press after a dialog was closed
    /// from the keyboard, or after Alt+Tab, fell on nothing until the mouse
    /// was moved.
    entered: Option<DeviceId>,
    dragging: bool,
    /// Files dropped on the window, collected until the batch is complete.
    dropped: Dropped,
    /// Whether files are being held over the window right now.
    ///
    /// A drag with no answer from the window looks like a window that will not
    /// take it, so the viewer says so before the button comes up.
    hovering: bool,
    /// Where the left button went down, while it is down.
    ///
    /// The press alone cannot say whether this is a pan, a drag out of the
    /// window, or a click: that is decided by how far the pointer then travels
    /// (`drag::far_enough`). `None` when the button is up.
    pressed_at: Option<PhysicalPosition<f64>>,
    /// Which modifier keys are down.
    ///
    /// winit reports these as their own event rather than on each key, so the
    /// state has to be kept: without it `Ctrl+C` arrives indistinguishable
    /// from `C`, and copying the picture would toggle the clipping zebra.
    modifiers: winit::keyboard::ModifiersState,
    /// When the display was last asked about its dynamic range. `None` until
    /// the first ask; only set while the viewer is on an HDR surface, which is
    /// the only state that can go stale unannounced.
    display_checked_at: Option<Instant>,
    /// A failure that must end the run; reported after the loop exits, since
    /// `ApplicationHandler` methods cannot return one.
    failure: Option<anyhow::Error>,
    /// What the status line and the key sheet show.
    interface: Interface,
    /// egui's own view of the window: pointer, keys, scale factor. Built with
    /// the window, so `None` until then.
    input: Option<egui_winit::State>,
    /// The interface's place on the GPU.
    ///
    /// Built the first time the interface is actually drawn, not with the
    /// renderer: building it costs 64–69 ms — measured — and it sat squarely
    /// between a ready GPU and the first pixels, which is the one stretch of
    /// the run the whole product is a promise about. A viewer opened on a
    /// photograph shows no chrome, so on that path it is never built at all.
    overlay: Option<Overlay>,
    /// What the last laid-out frame said, kept so it can be drawn again
    /// without asking egui to lay it out a second time.
    painted: Option<PaintedFrame>,
    /// When a toast next needs a frame, while one is fading.
    toast_deadline: Option<Instant>,
    /// Whether egui asked for a frame of its own.
    ///
    /// Set from what `on_window_event` reports. Without it the interface is
    /// laid out only when the *status* changes, and a press on a button
    /// changes no status: the toolbar drew and did nothing, which is how it
    /// shipped in v0.17.0 and what a hands-on run found.
    wants_frame: bool,
    /// The pixels of a picture pasted from the clipboard.
    ///
    /// The loader's cache is keyed by path and a pasted picture has none, so
    /// the one copy of it lives here — read by the histogram, the eyedropper
    /// and a second `Ctrl+C`.
    pasted: Option<crate::image_source::DecodedImage>,
    /// Whether the eyedropper is up.
    ///
    /// A mode rather than a held key, because its whole purpose is to be
    /// pointed about the picture and clicked: holding a key down and clicking
    /// at the same time is a two-handed gesture for a one-handed job.
    picking: bool,
    /// What the eyedropper reads under the cursor, while it is up.
    ///
    /// Recomputed on every pointer move rather than stored per pixel: reading
    /// one pixel out of memory the loader is already holding costs nothing
    /// worth caching.
    reading: Option<crate::eyedropper::Reading>,
    /// Whether the framing carries from one image to the next.
    ///
    /// Off by default: a folder of unrelated pictures wants each one framed
    /// for itself. On, it turns the arrow keys into a way to compare a series
    /// — the same magnification over the same part of each frame.
    zoom_locked: bool,
    /// When the idle gate's window runs out and the viewer should quit.
    ///
    /// Only ever set by `NITID_EXIT_AFTER_FIRST_FRAME=idle:<ms>`, which is
    /// how the gate measures what a still picture costs.
    idle_deadline: Option<Instant>,
    /// When the interface asked to be laid out again, if it did.
    interface_due: Option<Instant>,
    /// The crop being framed, while the crop mode is up.
    ///
    /// `None` is the ordinary state: cropping is a mode a person enters, does
    /// one thing in, and leaves. Held here rather than in the interface for
    /// the reason the framing is — it is a statement about the picture, and
    /// the interface draws it rather than owning it.
    cropping: Option<crate::crop::Crop>,
    /// Whether a frame with a picture in it has reached the screen yet.
    ///
    /// The interface waits for that frame. Laying it out and building its
    /// pipeline costs about forty milliseconds — measured — and putting that
    /// in front of the photograph spends the promise the whole product is
    /// built on. The status line arrives on the frame after, which is the
    /// same order the viewer already uses for an embedded thumbnail: show the
    /// picture first, then improve it.
    shown_once: bool,
    /// The comparison, while two pictures are up.
    comparing: Option<Comparison>,
    /// The slideshow, while one runs.
    slideshow: Option<Slideshow>,
    /// The other display, while the picture is shown there too.
    presentation: Option<Presentation>,
    /// Whether the pointer was hidden for a slideshow. It comes back the
    /// moment it moves; kept so a move that finds it showing asks nothing.
    cursor_hidden: bool,
    /// The open folder, listened to for pictures arriving, leaving and being
    /// written again (ADR 0034).
    watch: Option<Watch>,
    /// Which folder the watch was last started for, whether or not it could
    /// be — so a folder that cannot be listened to is tried once rather than
    /// on every pass of the loop.
    watching: Option<PathBuf>,
    /// When the folder is next read again: a moment after it last changed.
    rescan_due: Option<Instant>,
    /// When the present run of changes began, so a folder that keeps changing
    /// is still read every so often.
    changing_since: Option<Instant>,
    /// Whether the newest picture is put up as it arrives (`N`).
    following: bool,
    /// A picture arrived while following, when it could not go up — a box was
    /// open, a crop was being framed. It goes up once that is over.
    arrival_owed: bool,
    /// The desktop's settings as last written, so an edit in the dialog can be
    /// told from a dialog that only opened.
    wallpaper_written: crate::wallpaper::Settings,
    /// Where the viewer has been, a folder to an entry (see `recent`).
    recent: crate::recent::Recent,
    /// The start screen, while it is up.
    start: Option<StartScreen>,
    /// Moved whenever anything on the start screen changes, so the interface
    /// can tell a frame worth laying out from one that is not by one number.
    start_version: u64,
    /// What makes the start screen's pictures, off this thread.
    pictures: crate::recent::pictures::Pictures,
    /// The pictures made this session, by file, so the screen opened a
    /// second time fills at once rather than decoding everything again.
    pictured: HashMap<PathBuf, Pictured>,
    /// The hotkey, while it is being listened for.
    hotkey: Option<crate::hotkey::Listening>,
    /// Which setting `hotkey` was last made from — `None` until the first
    /// time — so a change in the settings is acted on once.
    hotkey_for: Option<Option<crate::hotkey::Hotkey>>,
    /// Which keys are down, and which of them were pressed here rather than
    /// before the window had the keyboard (see `held`).
    held: crate::held::Held,
    /// The window is a look from Explorer's space bar, which the space bar
    /// ends. `None` for every other window, and for this one once it has been
    /// handed a file another way.
    #[cfg(windows)]
    peek: Option<Peek>,
    /// The taskbar's Jump List, which shows `recent` (see `taskbar`).
    #[cfg(windows)]
    jump_list: crate::taskbar::JumpList,
    /// Whether the Jump List has been brought up to date this session: once,
    /// after the first frame, so the shell's work is never in front of it.
    #[cfg(windows)]
    jump_list_offered: bool,
    /// How a pin made from the window starts the viewer again: told to the
    /// shell with the Jump List, after the first frame, and taken back while
    /// the window is still there to take it from (see `taskbar`).
    #[cfg(windows)]
    relaunch: Option<crate::taskbar::Relaunch>,
}

/// How a look from Explorer ends, which depends on how it began.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Peek {
    /// The look started this window, so ending it closes the window: nothing
    /// of it was there before the space bar.
    Started,
    /// The look came to a window that was already open, and ending it gives
    /// the foreground back to the window that asked — the window stays, with
    /// what it was showing, behind it.
    Raised { back: isize },
}

/// One laid-out interface frame, held between the layout and the draw.
struct PaintedFrame {
    jobs: Vec<egui::ClippedPrimitive>,
    textures: egui::TexturesDelta,
    pixels_per_point: f32,
}

impl App {
    fn new(initial: Vec<PathBuf>, loader: Loader, proxy: EventLoopProxy<Event>) -> Self {
        let config = Config::load();
        let hold_zoom = config.behaviour.hold_zoom;
        let interface = Interface::new(config.appearance);
        #[cfg(windows)]
        let jump_list = {
            let proxy = proxy.clone();
            crate::taskbar::JumpList::new(move || {
                let _ = proxy.send_event(Event::Unlisted);
            })
        };
        let pictures = {
            let proxy = proxy.clone();
            crate::recent::pictures::Pictures::new(move |made| {
                // The loop may be gone if the window closed mid-pass.
                let _ = proxy.send_event(Event::Pictured(made));
            })
        };
        Self {
            initial,
            window: None,
            renderer: None,
            folder: None,
            shown: None,
            loader,
            proxy,
            config,
            displays: color::Displays::new(),
            on_display: None,
            cursor: PhysicalPosition::new(0.0, 0.0),
            entered: None,
            dragging: false,
            dropped: Dropped::default(),
            hovering: false,
            pressed_at: None,
            modifiers: winit::keyboard::ModifiersState::empty(),
            display_checked_at: None,
            failure: None,
            interface,
            input: None,
            overlay: None,
            painted: None,
            toast_deadline: None,
            wants_frame: false,
            cropping: None,
            zoom_locked: hold_zoom,
            pasted: None,
            picking: false,
            reading: None,
            shown_once: false,
            idle_deadline: None,
            interface_due: None,
            comparing: None,
            slideshow: None,
            presentation: None,
            cursor_hidden: false,
            watch: None,
            watching: None,
            rescan_due: None,
            changing_since: None,
            following: false,
            arrival_owed: false,
            wallpaper_written: crate::wallpaper::Settings::default(),
            recent: crate::recent::Recent::load(),
            start: None,
            start_version: 0,
            pictures,
            pictured: HashMap::new(),
            hotkey: None,
            hotkey_for: None,
            held: crate::held::Held::default(),
            #[cfg(windows)]
            peek: None,
            #[cfg(windows)]
            jump_list,
            #[cfg(windows)]
            jump_list_offered: false,
            #[cfg(windows)]
            relaunch: None,
        }
    }

    /// Write the list of where the viewer has been, and bring the Jump List
    /// in line with it.
    fn remember(&mut self) {
        self.recent.save();
        #[cfg(windows)]
        self.jump_list.show(self.recent.entries().to_vec());
    }

    /// Forget the folders `pictures` are in: off the list, off the start
    /// screen if it is up, and off the Jump List.
    fn forget_folders(&mut self, pictures: &[PathBuf]) {
        for picture in pictures {
            self.recent.forget(picture);
        }
        self.remember();
        if let Some(start) = self.start.as_mut() {
            start.tiles.retain(|tile| {
                !pictures
                    .iter()
                    .any(|picture| matches!((picture.parent(), tile.path.parent()), (Some(a), Some(b)) if crate::recent::same_path(a, b)))
            });
            start.selected = start.selected.min(start.tiles.len().saturating_sub(1));
        }
        self.start_version += 1;
        self.request_redraw();
    }

    fn into_result(self) -> Result<()> {
        match self.failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Show a file: the quick frame now, the real one as soon as it is ready.
    ///
    /// This is the order of operations the product is built around. Nothing
    /// here blocks on a full decode, so the window keeps answering the user
    /// while a 60-megapixel photo is still being unpacked.
    fn show(&mut self, path: &Path) {
        // Another picture is on its way, and a slideshow counts from its
        // arrival rather than from now: see `slideshow::Clock`.
        if let Some(show) = self.slideshow.as_mut() {
            show.clock.stepped();
        }

        // The name box belongs to the file whose name is in it. The picture
        // can change under it without a key being pressed — the toolbar, the
        // wheel, a dropped file — and a box left standing would put that name
        // on whatever arrived instead.
        self.interface.cancel_rename();

        // The crop box goes with it, and for a stronger reason: the box is
        // held in the *picture's* pixels, so one framed on a 6000-pixel
        // photograph would land somewhere meaningless on the 800-pixel
        // screenshot beside it — and `Enter` would then crop that.
        //
        // Closed rather than carried across: a crop is an intention about one
        // image, and moving it to the next is not a convenience, it is a
        // different request nobody made.
        //
        // Here rather than in `upload`, which runs twice for one picture — the
        // thumbnail first, the full decode after — and would take the box away
        // under a person who framed it while the file was still opening.
        self.cropping = None;

        // Where the viewer has been, for the start screen. Written at once
        // when a folder comes to the front; a step inside one only moves which
        // picture its entry holds, and waits for the window to close.
        if self.recent.record(path, crate::recent::now()) {
            self.remember();
        }
        // A picture going up is the end of the start screen, whichever way it
        // came: a tile, a drop, a hand-over, the open dialog, the hotkey.
        self.close_start();

        match self.loader.request(path) {
            // Prefetched: the neighbour the arrow key asked for is already in
            // memory, so it goes up in this frame with no intermediate.
            Request::Ready(image) => self.upload(path, &image),
            Request::Pending => self.show_quick_frame(path),
        }

        // `refresh` rather than a redraw on its own: a vector image is first
        // drawn at the size its document declares, which is rarely the size it
        // is then fitted to. Drawing it again for the framing it landed in is
        // what makes a 32-pixel icon filling the window look drawn rather than
        // enlarged.
        self.refresh();
        self.prefetch_neighbours();
    }

    /// Open what was named: one file browses its folder, several browse
    /// themselves.
    ///
    /// The two cases differ in what the arrow keys then walk through, and the
    /// difference is the point of multi-select — five chosen files should be
    /// five, not the hundreds sitting beside them.
    ///
    /// The folder is set before the picture is shown because `prefetch` keeps
    /// only the current file's neighbours in the cache: showing first would
    /// have the prefetch of the *old* neighbourhood evict the image just put
    /// on screen.
    fn open(&mut self, paths: &[PathBuf]) {
        let (folder, path) = match paths {
            [] => return,
            // A folder is a place to walk, from where its order begins.
            [dir] if dir.is_dir() => match Folder::of_dir(dir, self.config.behaviour.order, self.config.behaviour.wrap) {
                Ok(folder) => match folder.current().map(Path::to_path_buf) {
                    Some(path) => (Some(folder), path),
                    None => return self.nothing_to_walk(dir, "has no pictures"),
                },
                Err(error) => {
                    eprintln!("nitid: {error:#}");
                    return self.nothing_to_walk(dir, "cannot be read");
                }
            },
            [single] => match Folder::open(single, self.config.behaviour.order, self.config.behaviour.wrap) {
                Ok(folder) => {
                    let path = folder.current().map_or_else(|| single.clone(), Path::to_path_buf);
                    (Some(folder), path)
                }
                Err(error) => {
                    eprintln!("nitid: {error:#}");
                    (None, single.clone())
                }
            },
            several => match Folder::of_selection(several, self.config.behaviour.wrap) {
                Some(folder) => {
                    let Some(path) = folder.current().map(Path::to_path_buf) else {
                        return;
                    };
                    (Some(folder), path)
                }
                // Nothing in the selection is an image this build opens.
                None => return,
            },
        };

        if let Some(folder) = folder {
            self.folder = Some(folder);
        }
        self.show(&path);
    }

    /// A folder was asked for and there is nothing in it to walk.
    ///
    /// Said, and nothing else changes: a picture already on screen stays
    /// there. A window that has nothing on screen yet — started on that
    /// folder — opens on the folders it has been to rather than on an empty
    /// canvas, which would look like a picture that failed to load.
    fn nothing_to_walk(&mut self, dir: &Path, why: &str) {
        self.interface.toast(format!("{} {why}", folder_name(dir)), Instant::now());
        if self.shown.is_none() && self.start.is_none() {
            self.open_start();
        }
        self.request_redraw();
    }

    /// Files from another instance, which chose to hand them over rather than
    /// open a second window.
    ///
    /// Windows only, because the hand-over is: see `single`.
    ///
    /// They join what is already being browsed rather than replacing it: the
    /// window was showing something the user was looking at, and arriving
    /// files are an addition to that, not a reason to forget it. The cursor
    /// moves to the first of them, because that is the file that was just
    /// double-clicked.
    #[cfg(windows)]
    fn handed_over(&mut self, handover: crate::single::Handover) {
        // A messenger is another process and its message is not trusted: only
        // files that exist are opened, so a stray sender cannot make the
        // window jump to an error for a file nobody chose.
        let paths: Vec<PathBuf> = handover.paths.into_iter().filter(|path| crate::single::openable(path)).collect();
        if paths.is_empty() {
            return;
        }

        self.peek = match handover.kind {
            // Asked before the window comes forward, while the window that
            // asked is still the one in front. A window the look started
            // stays one: looked at again, it is still nothing that was there
            // before.
            crate::single::Kind::Peek => Some(match self.peek {
                Some(Peek::Started) => Peek::Started,
                _ => Peek::Raised {
                    back: crate::resident::foreground(),
                },
            }),
            // Opened on purpose — a double-click, "Open with" — the window is
            // the person's now, and the space bar walks it again.
            crate::single::Kind::Open => None,
        };

        // A folder is a place rather than a file to add to the walk: it takes
        // the window over, the way it would have opened a window of its own.
        if let [dir] = paths.as_slice()
            && dir.is_dir()
        {
            self.open(&paths);
            self.raise();
            return;
        }

        match self.folder.as_mut() {
            Some(folder) => match folder.extend(&paths) {
                Some(path) => {
                    let path = path.to_path_buf();
                    self.show(&path);
                }
                None => return,
            },
            // Nothing open yet — the window was started bare.
            None => self.open(&paths),
        }

        self.raise();
    }

    /// Bring the window to the user's attention.
    ///
    /// A hand-over happens because somebody double-clicked a file, and a
    /// window that updates silently behind other windows looks like nothing
    /// happened at all.
    #[cfg(windows)]
    fn raise(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};

        let Some(window) = self.window.as_ref() else {
            return;
        };
        // A minimised window takes the foreground first and is restored
        // after. The other way round — winit's, which restores and then asks —
        // left it behind whatever was in front (live run 17.10, wish 5289),
        // while the same request to a window that was not minimised came
        // forward: a restore by a window that is not in front only
        // un-minimises it, and the foreground asked for after it was refused.
        // Asked while still minimised, the window becomes the foreground one,
        // and a restore done by the foreground window brings it back in
        // front. That is the case the Jump List makes every day: a minimised
        // viewer and a line of its list clicked. `tests/single_instance.rs`
        // holds it, on an unlocked screen, by hand.
        if let Ok(handle) = crate::com::hwnd_of(window)
            // SAFETY: plain calls on this process's own window.
            && unsafe { IsIconic(handle) }.as_bool()
        {
            unsafe {
                let _ = SetForegroundWindow(handle);
                let _ = ShowWindow(handle, SW_RESTORE);
            }
        }
        // winit's own way after it, for the window that was not minimised —
        // which it brings forward — and to keep its idea of the window in
        // step with what happened above.
        window.set_minimized(false);
        window.focus_window();
    }

    /// End a look from Explorer: close the window it opened, or step back
    /// behind the window that asked for it.
    #[cfg(windows)]
    fn end_peek(&mut self, event_loop: &ActiveEventLoop) {
        match self.peek.take() {
            Some(Peek::Started) => event_loop.exit(),
            Some(Peek::Raised { back }) => crate::resident::give_foreground(back),
            None => {}
        }
    }

    /// Put the embedded thumbnail on screen while the full decode runs.
    ///
    /// Decoding it inline is deliberate: it costs single-digit milliseconds
    /// and handing it to a worker would trade that for a scheduling round trip
    /// — the very delay this exists to avoid.
    fn show_quick_frame(&mut self, path: &Path) {
        let Some(thumbnail) = std::fs::read(path).ok().as_deref().and_then(image_source::decode_thumbnail) else {
            // No thumbnail: the window stays on the previous image, or on the
            // background if this is the first. Both beat a flash of white.
            return;
        };

        self.upload(path, &thumbnail);
        startup::milestone("thumbnail up");
    }

    fn upload(&mut self, path: &Path, loaded: &LoadedImage) {
        let scale_factor = self.scale_factor();
        let area = self.picture_area();
        // While two are compared the framing always carries, lock or no lock:
        // the pinned picture is framed from this one, and a step that refitted
        // it would move the one to beat under the eye on every arrow key.
        let locked = self.zoom_locked || self.comparing.is_some();
        let primaries = self.primaries();
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let transform = ColorTransform::for_image(loaded.profile.as_ref(), &primaries);
        startup::milestone(if transform.is_identity {
            "colour: no conversion needed"
        } else {
            "colour: converted to the display profile"
        });
        renderer.set_image(&loaded.image, loaded.profile.as_ref());

        let view = frame_arriving(
            self.shown.as_ref().map(|shown| Previous {
                view: shown.view,
                fidelity: shown.fidelity,
                same_file: shown.path == path,
            }),
            loaded.display_size(),
            area,
            scale_factor,
            locked,
            self.config.behaviour.opening,
        );

        self.shown = Some(Shown {
            // A turn belongs to the picture on screen. The full decode
            // replacing its own thumbnail keeps it; a different file does not.
            turn: match &self.shown {
                Some(shown) if shown.path == path => shown.turn,
                _ => Orientation::Normal,
            },
            path: path.to_path_buf(),
            orientation: loaded.orientation,
            view,
            fidelity: loaded.fidelity,
            pasted: false,
            vector: loaded.vector.clone(),
            rasterised_at: (loaded.image.width, loaded.image.height),
            // An animated image starts playing the moment it is up; the
            // event loop reads the player's clock in `about_to_wait`.
            player: loaded.animation.clone().map(|animation| Player::new(animation, Instant::now())),
            size: loaded.display_size(),
            format: Some(loaded.format),
            depth: loaded.image.depth,
            colour: describe_colour(loaded.profile.as_ref(), &transform),
            metadata: loaded.metadata.clone(),
            mark: loaded.mark,
            file_size: std::fs::metadata(path).ok().map(|entry| entry.len()),
            // A thumbnail is not the picture: its histogram would be the
            // shape of a few hundred pixels standing in for millions, and it
            // would be replaced moments later anyway. The count waits for the
            // real image.
            histogram: None,
            counting: false,
            // Built after the picture is on screen, for the reason the
            // histogram is counted there: nothing goes between the file and
            // the first pixel.
            thumbnail: None,
        });

        // A file replaces whatever was pasted, and the pasted pixels go with
        // it: keeping them would leave a copy of a picture nobody is looking
        // at, and `Ctrl+C` would copy the wrong one.
        self.pasted = None;

        // The whole picture is up, so a slideshow's count starts. Not for the
        // embedded thumbnail: a slide's time is for the picture, not for the
        // stand-in a second before it.
        if loaded.fidelity == Fidelity::Full {
            let hold = self
                .shown
                .as_ref()
                .and_then(|shown| shown.player.as_ref())
                .map_or(Duration::ZERO, Player::cycle);
            if let Some(show) = self.slideshow.as_mut() {
                show.clock.arrived(Instant::now(), hold);
            }
        }

        // If the panel is already open — the user stepped to this image with
        // the histogram up — the new picture has to be counted for itself.
        self.count_if_wanted();
        self.map_if_needed();
        // The same for the eyedropper: a reading belongs to the picture it
        // was taken from, and carrying it across a step would report a colour
        // from the image the user just left.
        self.reading = None;
        self.take_reading();
    }

    /// Draw a vector image again for the size it now occupies on screen.
    ///
    /// A raster image is scaled by the GPU when the zoom changes, which is
    /// right: there is no more detail to be had. A vector image has as much
    /// detail as the size it is drawn at, so zooming into a picture rasterised
    /// for a smaller window shows a blur where the format promises a clean
    /// edge.
    ///
    /// The redraw is deliberately not done on every notch of the wheel: it
    /// costs a full rasterisation, and at a smooth zoom that would land on
    /// every frame. It happens when the size on screen has moved far enough
    /// from what was drawn that the difference is visible.
    fn rerasterise_if_needed(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let current = shown
            .vector
            .as_ref()
            .and_then(|vector| self.redrawn(vector, &shown.view, shown.orientation.then(shown.turn), shown.rasterised_at));
        // The pinned one follows the framing of the one being steered, and is
        // seen at a size of its own.
        let pinned = self.comparing.as_ref().map(|comparison| &comparison.pinned).and_then(|pinned| {
            let Some(Pixels::File(loaded)) = &pinned.pixels else { return None };
            let view = shown.view.matched(pinned.size);
            self.redrawn(loaded.vector.as_ref()?, &view, pinned.orientation(), pinned.rasterised_at)
        });

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        // A vector image carries no profile, so it is passed through the way
        // every untagged image is.
        //
        // The framing knows nothing of any of this. It is in the document's own
        // pixels - 100% is the size the document declares, whatever it was last
        // drawn at - and a texture covers the picture however many of its own it
        // has.
        if let (Some(raster), Some(shown)) = (current, self.shown.as_mut()) {
            renderer.set_image(&raster, None);
            shown.rasterised_at = (raster.width, raster.height);
            startup::milestone(&format!("vector redrawn at {}x{}", raster.width, raster.height));
        }
        if let (Some(raster), Some(comparison)) = (pinned, self.comparing.as_mut()) {
            renderer.set_pinned(&raster, None);
            comparison.pinned.rasterised_at = (raster.width, raster.height);
            startup::milestone(&format!("pinned vector redrawn at {}x{}", raster.width, raster.height));
        }
    }

    /// A vector picture drawn for the size `view` shows it at, if it was last
    /// drawn for a size too far from that.
    fn redrawn(&self, vector: &VectorImage, view: &View, orientation: Orientation, drawn: (u32, u32)) -> Option<crate::image_source::DecodedImage> {
        // Drawn for the larger of the two screens when the picture is on
        // another display too: a television several times the laptop's size
        // would otherwise show an icon drawn for the laptop, enlarged.
        let mut wanted = view.scaled_size();
        if let (Some(presentation), Some(second)) = (
            self.presentation.as_ref(),
            self.renderer.as_ref().and_then(|renderer| renderer.size(Screen::Second)),
        ) {
            let there = view.on_screen(second, presentation.window.scale_factor() as f32).scaled_size();
            if there.0 > wanted.0 {
                wanted = there;
            }
        }
        let (width, height) = raster_for(wanted, orientation, drawn)?;
        // A rasterisation that fails leaves the previous one on screen, which
        // is a blurrier picture rather than no picture.
        vector.rasterise(width, height).ok()
    }

    /// Start comparing, change how the comparison is shown, or stop — the
    /// same key twice is the way out, the other key switches the layout.
    fn compare(&mut self, layout: Layout) {
        match self.comparing.as_mut() {
            Some(comparison) if comparison.layout == layout => self.stop_comparing(Leave::ToPinned),
            Some(comparison) => {
                comparison.layout = layout;
                comparison.blink = compare::Blink::new(Instant::now());
                comparison.drawn = None;
                self.fit_to_area();
                self.refresh();
            }
            // A slideshow walks the folder on a clock and a comparison walks
            // it by hand against a pinned picture: one at a time.
            None => {
                self.stop_slideshow();
                self.start_comparing(layout);
            }
        }
    }

    /// Pin the picture on screen and put the next one beside it.
    ///
    /// The next, or the one before at the end of a folder that does not wrap:
    /// a comparison started on the last frame of a burst compares it with the
    /// frame before rather than refusing.
    fn start_comparing(&mut self, layout: Layout) {
        let next = self.folder.as_mut().and_then(|folder| folder.next().map(Path::to_path_buf));
        let next = next.or_else(|| self.folder.as_mut().and_then(|folder| folder.previous().map(Path::to_path_buf)));
        let Some(next) = next else {
            self.interface.toast("nothing beside this one to compare it with", Instant::now());
            self.request_redraw();
            return;
        };
        let Some(pinned) = self.pin_what_is_shown() else {
            return;
        };

        // The crop and a comparison both want the whole window and the mouse.
        self.cropping = None;
        self.comparing = Some(Comparison {
            layout,
            pinned,
            ratio: 0.5,
            blink: compare::Blink::new(Instant::now()),
            drawn: None,
        });
        self.show(&next);
    }

    /// The right-hand picture becomes the one to beat, and the walk moves on.
    ///
    /// Refused at the end of a folder that does not wrap rather than pinning
    /// the last picture against itself: a comparison of a picture with itself
    /// looks like two identical frames, which is a claim about the burst.
    fn pin_current(&mut self) {
        let Some(next) = self.folder.as_mut().and_then(|folder| folder.next().map(Path::to_path_buf)) else {
            self.interface.toast("nothing after this one to compare it with", Instant::now());
            self.request_redraw();
            return;
        };
        let Some(pinned) = self.pin_what_is_shown() else {
            return;
        };
        if let Some(comparison) = self.comparing.as_mut() {
            comparison.pinned = pinned;
        }
        // The new pinned picture may be of another shape, and the split is
        // decided by it.
        self.fit_to_area();
        self.show(&next);
    }

    /// Take the picture on screen as the pinned one: its facts, its pixels,
    /// and its textures, which move to the pinned slot on the GPU.
    ///
    /// When only the embedded thumbnail is up the loader is asked to hold the
    /// full picture, and it replaces the thumbnail in the pane when it lands
    /// (`held`) — pinning is not refused for being quick.
    fn pin_what_is_shown(&mut self) -> Option<Pinned> {
        let shown = self.shown.as_ref()?;
        let pixels = if shown.pasted {
            self.pasted.clone().map(|image| Pixels::Pasted(Arc::new(image)))
        } else if shown.fidelity == Fidelity::Full {
            self.loader.hold(&shown.path).map(Pixels::File)
        } else {
            // Asked for here and answered in `held`.
            let _ = self.loader.hold(&shown.path);
            None
        };
        let pinned = Pinned {
            path: (!shown.pasted).then(|| shown.path.clone()),
            name: if shown.pasted { "clipboard".to_string() } else { name_of(&shown.path) },
            file_orientation: shown.orientation,
            turn: shown.turn,
            size: shown.size,
            rasterised_at: shown.rasterised_at,
            format: shown.format,
            file_size: shown.file_size,
            metadata: shown.metadata.clone(),
            mark: shown.mark,
            pixels,
        };
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.pin_main();
        }
        Some(pinned)
    }

    /// The full picture a pinned thumbnail was standing in for has arrived.
    fn held(&mut self, path: &Path, result: Result<LoadedImage, String>) {
        let Some(pinned) = self.comparing.as_mut().map(|comparison| &mut comparison.pinned) else {
            return;
        };
        // Pinned again since it was asked for, or already whole: the answer
        // is for a picture that is no longer waiting.
        if pinned.path.as_deref() != Some(path) || pinned.pixels.is_some() {
            return;
        }
        let loaded = match result {
            Ok(loaded) => Arc::new(loaded),
            Err(error) => {
                eprintln!("nitid: {}: {error}", path.display());
                let name = pinned.name.clone();
                self.interface.toast(format!("{name} will not open"), Instant::now());
                self.request_redraw();
                return;
            }
        };

        // The thumbnail's facts were a stand-in's: the size, the depth and
        // what the file says are the full picture's from here on.
        pinned.file_orientation = loaded.orientation;
        pinned.size = size_after_turn(loaded.display_size(), Orientation::Normal, pinned.turn).unwrap_or(loaded.display_size());
        pinned.rasterised_at = (loaded.image.width, loaded.image.height);
        pinned.format = Some(loaded.format);
        pinned.metadata = loaded.metadata.clone();
        pinned.mark = loaded.mark;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_pinned(&loaded.image, loaded.profile.as_ref());
        }
        pinned.pixels = Some(Pixels::File(loaded));
        self.fit_to_area();
        self.refresh();
    }

    /// Put the pinned picture away and give the window back to one.
    ///
    /// Going back to the pinned picture uses the pixels the comparison has
    /// been holding, so a sixty-megapixel frame pinned ten steps ago comes
    /// back at once rather than being decoded again. It is only possible for
    /// a file still in the listing whose full picture arrived; otherwise the
    /// viewer stays where it is, which is never wrong, only less helpful.
    fn stop_comparing(&mut self, leave: Leave) {
        let Some(comparison) = self.comparing.take() else {
            return;
        };
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.unpin();
        }

        let pinned = comparison.pinned;
        let steered = self.shown.as_ref().map(|shown| shown.view);
        let back = match (leave, pinned.path, pinned.pixels) {
            (Leave::ToPinned, Some(path), Some(Pixels::File(loaded))) if self.folder.as_mut().is_some_and(|folder| folder.go_to(&path)) => Some((path, loaded)),
            _ => None,
        };
        let Some((path, loaded)) = back else {
            self.fit_to_area();
            self.refresh();
            return;
        };

        // What `show` does before a picture changes: the name box and the
        // crop belong to the picture that is leaving.
        self.interface.cancel_rename();
        self.cropping = None;
        self.upload(&path, &loaded);

        let window = self.picture_area();
        let scale_factor = self.scale_factor();
        if let Some(shown) = self.shown.as_mut() {
            // The turn it was given while it was pinned is still its turn.
            shown.turn = pinned.turn;
            if let Some(turned) = size_after_turn(shown.size, Orientation::Normal, pinned.turn) {
                shown.size = turned;
            }
            // And the framing it was seen in: landing on it at a fresh fit
            // would move the picture under the eye at the moment it becomes
            // the only one.
            if let Some(steered) = steered {
                let mut kept = steered.matched(shown.size);
                kept.resize(window, scale_factor);
                shown.view = kept;
            }
            shown.thumbnail = None;
        }
        self.map_if_needed();
        self.refresh();
        self.prefetch_neighbours();
    }

    /// The gap between two panes, in physical pixels.
    fn gutter(&self) -> u32 {
        (compare::GUTTER * self.scale_factor()).round() as u32
    }

    /// Where the two panes are while the pictures are side by side, pinned
    /// first, and which way the window is split. `None` with one picture up,
    /// and during a blink, which gives the whole window to each in turn.
    fn pane_rects(&self) -> Option<(compare::Split, [compare::Rect; 2])> {
        let comparison = self.comparing.as_ref().filter(|comparison| comparison.layout == Layout::Side)?;
        let window = self.renderer.as_ref()?.size(Screen::Main)?;
        Some(comparison.cut(self.compared_area(window, Layout::Side), self.config.behaviour.split, self.gutter()))
    }

    /// The part of the window two compared pictures have: what the bars that
    /// stay up beside them leave. Side by side that is the toolbar too, which
    /// holds the choice of split; a blink has it only when it is pinned open.
    fn compared_area(&self, window: (u32, u32), layout: Layout) -> compare::Rect {
        let (top, bottom) = self.interface.taken_by_comparison();
        let top = match layout {
            Layout::Side => top,
            Layout::Blink => self.interface.taken_by_pinned().0,
        };
        compare::between(window, (top, bottom), self.scale_factor())
    }

    /// The part of the window a picture on its own has: all of it but for the
    /// bars that are pinned open.
    fn single_area(&self, window: (u32, u32)) -> compare::Rect {
        compare::between(window, self.interface.taken_by_pinned(), self.scale_factor())
    }

    /// Where in the window the picture on screen is framed: its pane while two
    /// are side by side, what the bars leave otherwise.
    fn picture_rect(&self) -> compare::Rect {
        match (self.pane_rects(), self.comparing.as_ref()) {
            (Some((_, [_, current])), _) => current,
            (None, Some(comparison)) => self.compared_area(self.window_size(), comparison.layout),
            (None, None) => self.single_area(self.window_size()),
        }
    }

    /// The size the picture on screen is framed against.
    fn picture_area(&self) -> (u32, u32) {
        let (_, _, width, height) = self.picture_rect();
        (width, height)
    }

    /// Frame the picture on screen for the area it has now — after a
    /// comparison starts or stops, the window changes, or the pinned picture
    /// changes shape and with it the split.
    fn fit_to_area(&mut self) {
        let area = self.picture_area();
        let scale_factor = self.scale_factor();
        if let Some(shown) = self.shown.as_mut() {
            shown.view.resize(area, scale_factor);
        }
    }

    /// Which picture a window position is over, and the position inside its
    /// pane — what a zoom anchors to and what the eyedropper reads.
    fn which_at(&self, position: (f32, f32)) -> (Which, (f32, f32)) {
        match (self.comparing.as_ref(), self.pane_rects()) {
            (_, Some((split, rects))) => compare::pane_at(&rects, split, position),
            (comparing, None) => (
                comparing.map_or(Which::Current, |comparison| comparison.showing(Instant::now())),
                compare::within(self.picture_rect(), position),
            ),
        }
    }

    /// Which picture the pointer is over, and where in the room it has.
    fn under_pointer(&self) -> (Which, (f32, f32)) {
        self.which_at(self.cursor_position())
    }

    /// Rewrite the title bar: file name, position in the folder, and the zoom
    /// once the user has left the default framing.
    ///
    /// The title carries this until v0.7.0 brings a real status line.
    fn set_title(&self) {
        let Some(window) = &self.window else {
            return;
        };
        if self.start.is_some() {
            window.set_title("Recent — nitid");
            return;
        }

        let name = match self.shown.as_ref().is_some_and(|shown| shown.pasted) {
            // A pasted picture has no name, and the title has to say what is
            // on screen rather than the name of the file that was open before.
            true => "clipboard",
            false => self
                .folder
                .as_ref()
                .and_then(Folder::current)
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or("nitid"),
        };

        let mut title = name.to_string();
        if let Some(folder) = &self.folder
            && folder.len() > 1
        {
            title.push_str(&format!(" — {} of {}", folder.position() + 1, folder.len()));
        }
        if let Some(shown) = &self.shown
            && shown.view.mode() == FitMode::Free
        {
            title.push_str(&format!(" — {:.0}%", shown.view.scale() * 100.0));
        }
        // The frame counter is the status line this stage has: the toolbar
        // and a real status row arrive with the interface stage.
        if let Some(player) = self.shown.as_ref().and_then(|shown| shown.player.as_ref()) {
            let (frame, count) = player.position();
            title.push_str(&format!(" — frame {frame}/{count}"));
            if player.paused() {
                title.push_str(" — paused");
            }
        }
        title.push_str(" — nitid");

        window.set_title(&title);
    }

    /// Decode the images either side of the current one, ahead of the request.
    ///
    /// This is what makes a held arrow key smooth: by the time the user asks
    /// for the next image, it is already in memory.
    fn prefetch_neighbours(&self) {
        let Some(folder) = &self.folder else {
            return;
        };
        // A shuffled show's next picture is not beside this one in the
        // folder: the deck says which it is, and the one before, for the
        // left arrow.
        if let Some(SlideOrder::Shuffled(shuffle)) = self.slideshow.as_ref().map(|show| &show.order) {
            let walks = |path: &Path| folder.walks(path);
            let wanted: Vec<PathBuf> = folder
                .current()
                .into_iter()
                .chain(shuffle.upcoming(walks))
                .chain(shuffle.before(walks))
                .map(Path::to_path_buf)
                .collect();
            self.loader.prefetch(&wanted);
            return;
        }
        self.loader.prefetch(&folder.neighbourhood(Loader::radius()));
    }

    /// A background decode came back.
    fn decoded(&mut self, decoded: Decoded) {
        let Decoded { asked, path, result } = decoded;
        match asked {
            Asked::Held => return self.held(&path, result),
            // A reply for an image the user has already left is not an error,
            // just work that finished too late to matter.
            Asked::Shown(generation) if !self.loader.is_current(generation) => return,
            Asked::Shown(_) => {}
        }

        match result {
            Ok(image) => {
                startup::milestone("full image up");
                self.upload(&path, &image);
                // `refresh` rather than a redraw on its own: a vector image
                // arrives drawn at its document size and has to be drawn again
                // for the framing it is fitted into.
                self.refresh();
            }
            Err(error) => {
                // A file that will not open is a fact about the file, not a
                // reason to close the viewer: name it and keep the window.
                //
                // The toast is how it gets said at all. The windowed binary
                // has no console — `nitidw.exe` is linked for the GUI
                // subsystem and its standard handles go nowhere — so until
                // now this line reached nobody who double-clicked a broken
                // file.
                eprintln!("nitid: {}: {error}", path.display());
                let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("that file");
                self.interface.toast(format!("{name} will not open"), Instant::now());
                // A slideshow gives the failure its interval, with the
                // message up, rather than skipping at once: a folder of files
                // that will not open would otherwise race through them all.
                if let Some(show) = self.slideshow.as_mut() {
                    show.clock.arrived(Instant::now(), Duration::ZERO);
                }
                self.request_redraw();
            }
        }
    }

    /// Note the window's placement so the next run opens in the same spot.
    ///
    /// A maximised window keeps the size it had before being maximised: the
    /// maximised flag restores the state, and storing the full-screen size
    /// would leave the window stuck at that size once it is restored.
    fn remember_placement(&mut self) {
        let Some(window) = &self.window else {
            return;
        };

        let maximised = window.is_maximized();
        self.config.placement.maximised = maximised;

        if maximised {
            return;
        }

        if let Ok(position) = window.outer_position() {
            self.config.placement.position = Some((position.x, position.y));
        }
        let size = window.inner_size();
        if size.width > 0 && size.height > 0 {
            self.config.placement.size = Some((size.width, size.height));
        }
    }

    /// The main window's drawing surface, in physical pixels.
    fn window_size(&self) -> (u32, u32) {
        self.renderer.as_ref().and_then(|renderer| renderer.size(Screen::Main)).unwrap_or((1, 1))
    }

    /// Physical pixels per logical pixel on the monitor showing the window.
    fn scale_factor(&self) -> f32 {
        self.window.as_ref().map(|window| window.scale_factor() as f32).unwrap_or(1.0)
    }

    /// The framing changed: redraw a vector image for its new size, repaint,
    /// and let the title follow the zoom.
    fn refresh(&mut self) {
        self.rerasterise_if_needed();
        self.set_title();
        self.request_redraw();
    }

    /// Put a changed setting into effect, and write it down.
    ///
    /// Called on every frame the dialog reported an edit, so a slider being
    /// dragged is felt while it is dragged rather than on the next start.
    /// The file is small and the write is not on any hot path: a viewer that
    /// batched these would be one that loses them on a crash.
    fn settings_changed(&mut self) {
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_thresholds(crate::gpu::Thresholds {
                high: self.config.tools.clip_high,
                low: self.config.tools.clip_low,
            });
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_backdrop(self.config.appearance.backdrop);
        }
        // The chrome that is pinned or hidden by setting rather than by the
        // pointer has to be told: the toolbar's own rule only answers to
        // where the pointer is.
        self.interface.set_chrome(self.config.appearance);
        // And the picture takes the room that leaves it.
        self.fit_to_area();
        // The folder that is open takes the new order too. A selection keeps
        // its own until it is asked for one.
        let order = self.config.behaviour.order;
        if let Some(folder) = self.folder.as_mut().filter(|folder| folder.order().is_some_and(|now| now != order)) {
            folder.reorder(order);
            self.set_title();
            self.prefetch_neighbours();
        }
        // A show that is running takes the new pace at once.
        if let Some(show) = self.slideshow.as_mut() {
            show.clock.set_interval(Duration::from_secs(u64::from(self.config.slideshow.interval)));
        }
        // The desktop's settings go to their own file, and from there to the
        // schedule and the desktop — on a worker, because the Task Scheduler
        // is another process to talk to.
        if self.config.wallpaper != self.wallpaper_written {
            self.wallpaper_written = self.config.wallpaper.clone();
            self.ask_wallpaper(crate::wallpaper::Request::Settings(self.config.wallpaper.clone()));
        }
        self.config.save();
        self.request_redraw();
    }

    /// The settings dialog has just opened: read the desktop's settings
    /// afresh — the command line may have changed them — and ask what the
    /// schedule is doing.
    fn settings_opened(&mut self) {
        #[cfg(windows)]
        {
            self.interface.set_update_status(Some(crate::update::status()));
            self.interface.set_resident_status(Some(crate::resident::standing()));
        }
        self.config.wallpaper = crate::wallpaper::Settings::load();
        self.wallpaper_written = self.config.wallpaper.clone();
        let proxy = self.proxy.clone();
        let _ = std::thread::Builder::new().name("wallpaper status".into()).spawn(move || {
            let _ = proxy.send_event(Event::Scheduled(crate::wallpaper::scheduled()));
        });
    }

    /// `W`: the picture on screen, on the desktop.
    fn wallpaper_picture(&mut self) {
        let Some(path) = self.file_on_screen() else {
            return;
        };
        self.interface.toast(format!("putting {} on the desktop", name_of(&path)), Instant::now());
        self.request_redraw();
        self.ask_wallpaper(crate::wallpaper::Request::Picture(path));
    }

    /// `Shift+W`: the desktop's picture from this folder on a schedule,
    /// starting with the picture on screen and narrowed by the name pattern
    /// that is up — or, when that is what is running already, stop it.
    fn wallpaper_folder(&mut self) {
        let Some(path) = self.file_on_screen() else {
            return;
        };
        let Some(folder) = self.folder.as_ref().filter(|folder| folder.watched().is_some()) else {
            self.interface
                .toast("a selection of files is not a folder to change the desktop from", Instant::now());
            self.request_redraw();
            return;
        };
        let only = folder.pattern().cloned();
        self.ask_wallpaper(crate::wallpaper::Request::Folder { first: path, only });
    }

    /// Hand a request about the desktop to a worker; the answer comes back as
    /// an event.
    fn ask_wallpaper(&self, request: crate::wallpaper::Request) {
        let proxy = self.proxy.clone();
        let started = std::thread::Builder::new().name("wallpaper".into()).spawn(move || {
            let outcome = crate::wallpaper::carry_out(request).map_err(|error| format!("{error:#}"));
            let _ = proxy.send_event(Event::Wallpaper(outcome));
        });
        if let Err(error) = started {
            eprintln!("nitid: {error}");
        }
    }

    /// A request about the desktop came back.
    fn wallpaper_done(&mut self, outcome: Result<String, String>) {
        match outcome {
            Ok(said) if said.is_empty() => {}
            Ok(said) => self.interface.toast(said, Instant::now()),
            Err(error) => {
                eprintln!("nitid: the desktop's picture: {error}");
                self.interface.toast(format!("the desktop's picture: {error}"), Instant::now());
            }
        }
        // The worker may have written a new folder or pattern.
        self.config.wallpaper = crate::wallpaper::Settings::load();
        self.wallpaper_written = self.config.wallpaper.clone();
        if self.interface.settings_shown() {
            self.settings_opened();
        }
        self.request_redraw();
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Step through the folder, if a step is possible.
    ///
    /// During a slideshow the arrow keys walk the show: through the shuffled
    /// deck when it is shuffled, and round the folder's ends whatever the
    /// setting says, because a show for a room goes on rather than stopping
    /// at the last photograph.
    fn navigate(&mut self, step: Step) {
        let Some(folder) = self.folder.as_mut() else {
            return;
        };
        let showing = self.slideshow.is_some();
        let next = match (step, self.slideshow.as_mut().map(|show| &mut show.order)) {
            (Step::Next, Some(SlideOrder::Shuffled(shuffle))) => shuffle.next(|path| folder.walks(path), || folder.walked()),
            (Step::Previous, Some(SlideOrder::Shuffled(shuffle))) => shuffle.previous(|path| folder.walks(path)),
            (Step::Next, _) => match folder.next().map(Path::to_path_buf) {
                None if showing => folder.first().map(Path::to_path_buf),
                next => next,
            },
            (Step::Previous, _) => match folder.previous().map(Path::to_path_buf) {
                None if showing => folder.last().map(Path::to_path_buf),
                previous => previous,
            },
            (Step::First, _) => folder.first().map(Path::to_path_buf),
            (Step::Last, _) => folder.last().map(Path::to_path_buf),
        };
        let Some(next) = next else {
            return;
        };
        // A shuffle names a file rather than moving the folder's cursor, and
        // the cursor is what the status line counts and the next step
        // starts from.
        folder.go_to(&next);
        self.show(&next);
    }

    /// `S` and `Shift+S`: a slideshow in the folder's order or a shuffled
    /// one. The same key again stops it and the other switches the order —
    /// the way `V` and `Shift+V` treat a comparison.
    fn toggle_slideshow(&mut self, shuffled: bool) {
        match self.slideshow.as_ref().map(|show| show.order.shuffled()) {
            Some(running) if running == shuffled => self.stop_slideshow(),
            Some(_) => {
                let order = self.slide_order(shuffled);
                if let Some(show) = self.slideshow.as_mut() {
                    show.order = order;
                }
                self.interface
                    .toast(if shuffled { "slideshow: shuffled" } else { "slideshow: in folder order" }, Instant::now());
                self.prefetch_neighbours();
                self.request_redraw();
            }
            None => self.start_slideshow(shuffled),
        }
    }

    fn slide_order(&self, shuffled: bool) -> SlideOrder {
        match (shuffled, self.folder.as_ref()) {
            (true, Some(folder)) => match folder.current() {
                Some(current) => SlideOrder::Shuffled(Shuffle::new(current, folder.walked(), slideshow::seed())),
                None => SlideOrder::Folder,
            },
            _ => SlideOrder::Folder,
        }
    }

    fn start_slideshow(&mut self, shuffled: bool) {
        let walked = self.folder.as_ref().map_or(0, Folder::len);
        let pasted = self.shown.as_ref().is_none_or(|shown| shown.pasted);
        if walked < 2 || pasted {
            self.interface.toast("nothing here to show one after another", Instant::now());
            self.request_redraw();
            return;
        }

        // Both want the arrow keys and the whole window.
        self.stop_comparing(Leave::Here);
        self.cropping = None;

        // Full screen, unless the picture is on another display already: then
        // the window at the laptop stays as it is, which is the point of
        // putting it on the other one.
        let mut made_fullscreen = false;
        if self.presentation.is_none()
            && let Some(window) = self.window.as_ref()
            && window.fullscreen().is_none()
        {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
            made_fullscreen = true;
        }

        let interval = self.config.slideshow.interval;
        let mut clock = slideshow::Clock::new(Duration::from_secs(u64::from(interval)));
        // The picture on screen is the first slide; if it is already whole,
        // its count starts now.
        if let Some(shown) = self.shown.as_ref()
            && shown.fidelity == Fidelity::Full
        {
            clock.arrived(Instant::now(), shown.player.as_ref().map_or(Duration::ZERO, Player::cycle));
        }
        let order = self.slide_order(shuffled);
        self.slideshow = Some(Slideshow { order, clock, made_fullscreen });

        self.interface.toast(
            format!(
                "{}: {} a picture · Space pauses · Esc stops",
                if shuffled { "shuffled slideshow" } else { "slideshow" },
                slideshow::interval_text(interval)
            ),
            Instant::now(),
        );
        self.hide_cursor();
        self.prefetch_neighbours();
        self.request_redraw();
    }

    /// Stop the show, and give back the window as the show found it.
    fn stop_slideshow(&mut self) {
        let Some(show) = self.slideshow.take() else {
            return;
        };
        if show.made_fullscreen
            && let Some(window) = self.window.as_ref()
            && window.fullscreen().is_some()
        {
            window.set_fullscreen(None);
        }
        self.show_cursor();
        self.interface.toast("slideshow stopped", Instant::now());
        // The cache was holding the shuffle's next picture; the arrow keys
        // want the folder's neighbours again.
        self.prefetch_neighbours();
        self.request_redraw();
    }

    fn pause_slideshow(&mut self) {
        let Some(show) = self.slideshow.as_mut() else {
            return;
        };
        let paused = show.clock.toggle_paused(Instant::now());
        self.interface
            .toast(if paused { "slideshow paused" } else { "slideshow goes on" }, Instant::now());
        self.request_redraw();
    }

    /// `Up` and `Down` during a show: longer or shorter on each picture.
    ///
    /// Written to the settings, so the next show runs at the pace this one
    /// was left at — the pace someone chose while watching is a better
    /// default than one chosen in a dialog.
    fn change_interval(&mut self, longer: bool) {
        let Some(show) = self.slideshow.as_mut() else {
            return;
        };
        let current = self.config.slideshow.interval;
        let seconds = if longer { slideshow::longer(current) } else { slideshow::shorter(current) };
        self.config.slideshow.interval = seconds;
        show.clock.set_interval(Duration::from_secs(u64::from(seconds)));
        self.config.save();
        self.interface.toast(format!("{} a picture", slideshow::interval_text(seconds)), Instant::now());
        self.request_redraw();
    }

    /// Move the show on, when its time has come and nothing is in the way.
    fn advance_slideshow(&mut self, now: Instant) {
        // A box over the picture is about this picture: a name being typed,
        // a format being chosen, a crop being framed. The count waits for as
        // long as one is up.
        let busy = self.busy();
        let Some(show) = self.slideshow.as_mut() else {
            return;
        };
        if busy {
            show.clock.hold_still(now);
            return;
        }
        if !show.clock.is_due(now) {
            return;
        }
        // Restarted before the step, so a step that goes nowhere — a filter
        // that left one picture to walk — waits an interval before trying
        // again rather than waking the loop at once, for ever.
        show.clock.hold_still(now);
        self.navigate(Step::Next);
        self.hide_cursor();
    }

    /// Hide the pointer over a slideshow in the window itself. Not when the
    /// show is on another display: the person at the laptop is using it.
    fn hide_cursor(&mut self) {
        if self.slideshow.is_none() || self.presentation.is_some() || self.cursor_hidden {
            return;
        }
        if let Some(window) = self.window.as_ref() {
            window.set_cursor_visible(false);
            self.cursor_hidden = true;
        }
    }

    fn show_cursor(&mut self) {
        if !self.cursor_hidden {
            return;
        }
        if let Some(window) = self.window.as_ref() {
            window.set_cursor_visible(true);
        }
        self.cursor_hidden = false;
    }

    /// What goes where in a window `window` pixels big: one pane for a single
    /// picture, two for a comparison side by side, and the one a blink has up
    /// at `now`.
    ///
    /// `mirrored` is for the other display: each picture is framed from the
    /// main window's framing — the same part, at the same share of the screen
    /// (`View::on_screen`) — rather than taken as it stands. One function for
    /// both, so the television cannot come to lay out a comparison the laptop
    /// does not.
    fn plan(&self, window: (u32, u32), scale_factor: f32, now: Instant, mirrored: bool) -> Vec<Planned> {
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        let whole = (0, 0, window.0, window.1);
        let framed = |view: &View, rect: compare::Rect| if mirrored { view.on_screen((rect.2, rect.3), scale_factor) } else { *view };
        let current = |rect| Planned {
            slot: Slot::Main,
            rect,
            view: framed(&shown.view, rect),
            orientation: shown.orientation.then(shown.turn),
        };
        // The other display has no bars on it.
        let Some(comparison) = self.comparing.as_ref() else {
            return vec![current(if mirrored { whole } else { self.single_area(window) })];
        };

        // The pinned picture is framed from the one being steered, every
        // frame: the two can never drift apart, because there is only one
        // framing and the other is worked out from it.
        let pinned_view = shown.view.matched(comparison.pinned.size);
        let pinned = |rect| Planned {
            slot: Slot::Pinned,
            rect,
            view: framed(&pinned_view, rect),
            orientation: comparison.pinned.orientation(),
        };
        let area = if mirrored { whole } else { self.compared_area(window, comparison.layout) };
        match comparison.layout {
            Layout::Side => {
                let gutter = (compare::GUTTER * scale_factor).round() as u32;
                let (_, [first, second]) = comparison.cut(area, self.config.behaviour.split, gutter);
                vec![pinned(first), current(second)]
            }
            Layout::Blink => match comparison.showing(now) {
                Which::Pinned => vec![pinned(area)],
                Which::Current => vec![current(area)],
            },
        }
    }

    /// What the other display should show now, if it is up.
    fn presentation_shot(&self, now: Instant) -> Option<Shot> {
        let presentation = self.presentation.as_ref()?;
        let renderer = self.renderer.as_ref()?;
        let size = renderer.size(Screen::Second)?;
        let scale_factor = presentation.window.scale_factor() as f32;
        Some(Shot {
            generation: renderer.generation(),
            size,
            panes: self.plan(size, scale_factor, now, true),
        })
    }

    /// `D`: show the picture on another display, move it on to the next one,
    /// or take it away after the last.
    fn present(&mut self, event_loop: &ActiveEventLoop) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let here = window.current_monitor();
        let others: Vec<MonitorHandle> = window
            .available_monitors()
            .filter(|monitor| second_screen_here() || Some(monitor) != here.as_ref())
            .collect();
        let showing_on = self.presentation.as_ref().map(|presentation| presentation.monitor.clone());

        match (next_display(&others, showing_on.as_ref()), showing_on.is_some()) {
            (Some(monitor), true) => self.move_presentation(monitor),
            (Some(monitor), false) => self.open_presentation(event_loop, monitor),
            (None, true) => {
                self.close_presentation();
                self.interface.toast("the other display is off", Instant::now());
            }
            (None, false) => self.interface.toast("there is no other display", Instant::now()),
        }
        self.request_redraw();
    }

    fn open_presentation(&mut self, event_loop: &ActiveEventLoop, monitor: MonitorHandle) {
        let attributes = Window::default_attributes()
            .with_title("nitid")
            .with_visible(false)
            // The keyboard stays with the person at the laptop.
            .with_active(false)
            .with_window_icon(crate::icon::small());
        // On another display, the whole of it. Under the test lever, a plain
        // window beside this one, so both can be seen on the one display a
        // laptop on its own has.
        let attributes = match second_screen_here() {
            false => attributes.with_fullscreen(Some(Fullscreen::Borderless(Some(monitor.clone())))),
            true => attributes.with_inner_size(LogicalSize::new(640, 400)),
        };
        // One viewer, one button on the taskbar: the other display is a part
        // of this window, not a second program to switch to.
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes.with_skip_taskbar(true)
        };
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.report(anyhow::Error::new(error).context("opening a window on the other display"));
                return;
            }
        };
        // Over the television the pointer is in the picture and nowhere else.
        window.set_cursor_visible(false);

        let size = window.inner_size();
        // Its own display's profile: a television is not the laptop's panel.
        let display = self.other_display_profile(Some(&monitor));
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if let Err(error) = renderer.open_second(window.clone(), (size.width, size.height), display) {
            self.report(error);
            return;
        }
        let hdr = renderer.range(Screen::Second) == Range::High;
        let primaries = renderer.primaries(Screen::Second).unwrap_or_else(color::assumed_srgb);
        startup::milestone(&format!(
            "other display opened{}, converting into {}",
            if hdr { ", in HDR" } else { "" },
            color::name_of(&primaries)
        ));
        self.interface
            .toast(format!("{}{}", self.display_name(&monitor), if hdr { " · HDR" } else { "" }), Instant::now());
        self.presentation = Some(Presentation {
            window: window.clone(),
            monitor,
            drawn: None,
            checked_at: None,
        });
        // The show at the laptop gives the window back: with the picture on
        // the television, the laptop is where the person works.
        if let Some(show) = self.slideshow.as_mut()
            && show.made_fullscreen
        {
            show.made_fullscreen = false;
            if let Some(main) = self.window.as_ref() {
                main.set_fullscreen(None);
            }
        }
        self.show_cursor();

        window.set_visible(true);
        window.request_redraw();
        if let Some(main) = self.window.as_ref() {
            main.focus_window();
        }
        // A vector picture is drawn again for the larger screen.
        self.rerasterise_if_needed();
    }

    fn move_presentation(&mut self, monitor: MonitorHandle) {
        let name = self.display_name(&monitor);
        let display = self.other_display_profile(Some(&monitor));
        let Some(presentation) = self.presentation.as_mut() else {
            return;
        };
        if !second_screen_here() {
            presentation.window.set_fullscreen(Some(Fullscreen::Borderless(Some(monitor.clone()))));
        }
        presentation.monitor = monitor;
        presentation.drawn = None;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_display(Screen::Second, display);
        }
        self.interface.toast(name, Instant::now());
    }

    /// The profile the other display is converted for: the one Windows has
    /// assigned to `monitor` — or, under `NITID_SECOND_SCREEN_PROFILE`, the
    /// profile in the file it names, which is how a machine with one display
    /// gives its stand-in second screen a display of another colour.
    fn other_display_profile(&mut self, monitor: Option<&MonitorHandle>) -> Arc<ColorProfile> {
        if let Some(profile) = second_screen_profile().and_then(|path| self.displays.read(&path)) {
            return profile;
        }
        self.displays.of(monitor.and_then(MonitorHandle::name).as_deref())
    }

    /// Hand the renderer the profile of the display the other screen's window
    /// is on now — Windows moves it when a display goes, and the profile may
    /// have been changed while it was up.
    fn follow_other_display_profile(&mut self) {
        let Some(monitor) = self.presentation.as_ref().map(|presentation| presentation.window.current_monitor()) else {
            return;
        };
        let display = self.other_display_profile(monitor.as_ref());
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if renderer.set_display(Screen::Second, display) {
            let primaries = renderer.primaries(Screen::Second).unwrap_or_else(color::assumed_srgb);
            startup::milestone(&format!("other display colour: {}", color::name_of(&primaries)));
        }
    }

    /// Take the picture off the other display.
    fn close_presentation(&mut self) {
        if self.presentation.is_none() {
            return;
        }
        // The swapchain first: it draws into the window, and a surface
        // outliving its window is the driver's undefined behaviour.
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.close_second();
        }
        self.presentation = None;
        if let Some(main) = self.window.as_ref() {
            main.focus_window();
        }
        self.request_redraw();
    }

    /// A display the way the toast names it: its place in the system's list,
    /// and its size, which is how a person tells a television from a monitor.
    fn display_name(&self, monitor: &MonitorHandle) -> String {
        let all: Vec<MonitorHandle> = self.window.as_ref().map(|window| window.available_monitors().collect()).unwrap_or_default();
        let place = all.iter().position(|other| other == monitor).map_or(0, |index| index + 1);
        let size = monitor.size();
        format!("on display {place} of {} · {}×{}", all.len(), size.width, size.height)
    }

    /// Close the other display when it is not another display any more:
    /// unplugged, so Windows moved its window onto the laptop, or the main
    /// window dragged onto it. A full-screen picture over the person's own
    /// screen is the one thing it must never become.
    fn check_presentation_display(&mut self) {
        let (Some(presentation), Some(window)) = (self.presentation.as_ref(), self.window.as_ref()) else {
            return;
        };
        if second_screen_here() {
            return;
        }
        let (there, here) = (presentation.window.current_monitor(), window.current_monitor());
        if there.is_some() && there == here {
            self.close_presentation();
            self.interface
                .toast("the other display is off: both windows were on one display", Instant::now());
        }
    }

    /// An event for the other display's window.
    fn presentation_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        match event {
            // Alt+F4 over the television, or the system closing it.
            WindowEvent::CloseRequested | WindowEvent::Destroyed => self.close_presentation(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(Screen::Second, (size.width, size.height));
                }
                self.forget_presentation_frame();
                self.check_presentation_display();
            }
            WindowEvent::Moved(_) | WindowEvent::Focused(true) | WindowEvent::ScaleFactorChanged { .. } => {
                // Asked whether or not the display changed: a move to another
                // display of the same kind still needs a frame drawn for it,
                // and that display has a profile of its own. These events are
                // rare for a window that never moves under a pointer, so the
                // profile is simply asked again each time.
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.follow_display(Screen::Second);
                }
                self.follow_other_display_profile();
                self.forget_presentation_frame();
                self.check_presentation_display();
            }
            WindowEvent::RedrawRequested => self.draw_presentation(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            // Keys pressed with the television in front — someone clicked it —
            // do what they do at the laptop.
            WindowEvent::KeyboardInput { event, is_synthetic, .. } if event.state.is_pressed() => {
                if self.held.press(event.physical_key, is_synthetic, event.repeat) {
                    self.key_pressed(&event, event_loop);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.held.release(event.physical_key);
                if is_loupe(&latin_key(&event.logical_key, &event.physical_key, self.modifiers.shift_key())) {
                    self.release_loupe();
                }
            }
            WindowEvent::Focused(false) => self.held.forget(),
            _ => {}
        }
    }

    /// Its next frame has to be drawn whatever it shows: the window changed.
    fn forget_presentation_frame(&mut self) {
        if let Some(presentation) = self.presentation.as_mut() {
            presentation.drawn = None;
            presentation.window.request_redraw();
        }
    }

    fn draw_presentation(&mut self) {
        let Some(shot) = self.presentation_shot(Instant::now()) else {
            return;
        };
        let panes: Vec<Pane<'_>> = shot.panes.iter().map(Planned::pane).collect();
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if let Err(error) = renderer.render(Screen::Second, &panes, None) {
            // The other display failing is not a reason to end the viewer at
            // the laptop.
            self.close_presentation();
            self.report(error.context("drawing on the other display"));
            return;
        }
        drop(panes);
        if let Some(presentation) = self.presentation.as_mut() {
            presentation.drawn = Some(shot);
        }
    }

    /// Ask the other display for a frame when what it shows has changed.
    ///
    /// Asked here, where the loop settles, rather than after the main
    /// window's frame: a laptop window minimised while the show goes on draws
    /// no frames, and the television must go on regardless.
    fn offer_presentation_frame(&mut self, now: Instant) {
        let Some(shot) = self.presentation_shot(now) else {
            return;
        };
        if let Some(presentation) = self.presentation.as_ref()
            && presentation.drawn.as_ref() != Some(&shot)
        {
            presentation.window.request_redraw();
        }
    }

    /// One key, from either window.
    fn key_pressed(&mut self, event: &winit::event::KeyEvent, event_loop: &ActiveEventLoop) {
        let key = latin_key(&event.logical_key, &event.physical_key, self.modifiers.shift_key());
        // A chord is answered here rather than in `handle_key`, which
        // knows nothing about modifiers: `Ctrl+C` and `C` are
        // different keys to a person and must be to the viewer.
        // The name box owns the keyboard while it is up. Without
        // this, typing "gull.jpg" would step to the next picture on
        // the "g", turn it on the "r", and delete nothing only by
        // luck. Escape is left to egui, which the box watches for.
        if self.boxed() {
            return;
        }
        // A menu is put away by Esc before anything else hears it, and so is
        // a sheet: to the viewer a bare Esc ends the program, and a key meant
        // for what is in front must not close the window behind it.
        let settings = self.interface.settings_shown();
        if key == Key::Named(NamedKey::Escape) && (self.interface.close_menu() || (!settings && self.interface.close_sheet())) {
            self.wants_frame = true;
            self.request_redraw();
            return;
        }
        // The settings dim the window behind them because it waits. Two keys
        // are still the viewer's: the ones that put them away.
        if settings && !puts_settings_away(&key) {
            return;
        }
        if self.interface.menu_open() {
            match in_a_menu(&key) {
                // egui walks the menu with these, and has heard them already.
                InMenu::Walks => return,
                InMenu::Leaves => {}
                // Anything else is a key of the viewer's, which the menu was
                // open to look up. It is done, and the menu is done with.
                InMenu::Acts => {
                    self.interface.close_menu();
                    self.wants_frame = true;
                }
            }
        }
        // The start screen answers its own keys: the arrows move between
        // tiles there, and the keys that act on a picture have no picture to
        // act on.
        if self.start.is_some() {
            return self.start_key(&key, event_loop);
        }
        match route_for(self.modifiers) {
            // Ctrl and Alt together, decided before either alone: the
            // copy-as key is the one chord with two modifiers, and a
            // branch that asked about Alt first would swallow it.
            Route::DoubleChord => {
                if let Some(chord) = double_chord_for(&key) {
                    self.handle_double_chord(chord);
                }
            }
            // Alt and a digit hand the picture to a program. The
            // digits belong to sorting under Ctrl, so the programs
            // take a modifier of their own rather than a gesture
            // that is already spoken for. Read from the physical key
            // for the same reason sorting is.
            Route::Program => {
                if let Some(digit) = digit_key(&event.physical_key) {
                    self.open_in_program(Some(digit));
                }
            }
            // A digit sorts the file into a folder; Shift makes it a
            // copy. Asked of the physical key, because Ctrl+Shift+1
            // does not deliver the character "1" on any layout.
            Route::Chord => match digit_key(&event.physical_key) {
                Some(digit) => self.sort_current(digit, self.modifiers.shift_key()),
                None => self.handle_chord(&key),
            },
            Route::Bare => self.handle_key(&key, event_loop),
        }
    }

    fn cursor_position(&self) -> (f32, f32) {
        (self.cursor.x as f32, self.cursor.y as f32)
    }

    /// Take a pointer that came in without a word to be where it last was,
    /// which is the one place winit leaves unsaid.
    fn place_pointer(&mut self, event_loop: &ActiveEventLoop) {
        let Some(device_id) = self.entered.take() else { return };
        let Some(window) = self.window.as_ref().map(|window| window.id()) else {
            return;
        };
        let position = self.cursor;
        self.window_event(event_loop, window, WindowEvent::CursorMoved { device_id, position });
    }

    /// Tell the interface where the pointer is, in the units it lays out in.
    ///
    /// Returns whether the toolbar's visibility changed, which is the only
    /// reason a bare pointer move would need a frame.
    fn follow_pointer(&mut self, position: Option<PhysicalPosition<f64>>) -> bool {
        let scale = self.window.as_ref().map_or(1.0, |window| window.scale_factor());
        let logical = position.map(|position| ((position.x / scale) as f32, (position.y / scale) as f32));
        self.interface.follow_pointer(logical)
    }

    fn handle_key(&mut self, key: &Key, event_loop: &ActiveEventLoop) {
        match key {
            // With the settings up, Esc puts them away rather than ending
            // the program: one key that both closes a dialog and quits is a
            // key nobody presses with confidence.
            // A crop in progress owns Esc and Enter, for the reason the
            // settings dialog owns Esc: while a mode is up, the key that
            // leaves it must leave *it* rather than the program. A viewer
            // that quit on Esc mid-crop would lose the framing and the window
            // together.
            Key::Named(NamedKey::Escape) if self.cropping.is_some() => {
                self.cropping = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) if self.cropping.is_some() => self.take_crop(),
            Key::Named(NamedKey::Escape) if self.interface.settings_shown() => {
                self.interface.close_settings();
                self.request_redraw();
            }
            // A comparison is a mode too, and Esc leaves it rather than the
            // program — the dialog first, when both are up, because it is
            // the thing in front.
            Key::Named(NamedKey::Escape) if self.comparing.is_some() => self.stop_comparing(Leave::ToPinned),
            // The right-hand picture beat the pinned one: it becomes the one
            // to beat, and the walk goes on to the next.
            Key::Named(NamedKey::Enter) if self.comparing.is_some() => self.pin_current(),
            // The show is a mode too, and so is the other display — left one
            // at a time, the show first, because it is what is moving.
            Key::Named(NamedKey::Escape) if self.slideshow.is_some() => self.stop_slideshow(),
            Key::Named(NamedKey::Escape) if self.presentation.is_some() => {
                self.close_presentation();
                self.interface.toast("the other display is off", Instant::now());
            }
            Key::Named(NamedKey::Escape) => event_loop.exit(),
            // During a show the space bar is the show's pause, which is what
            // a person watching one reaches for.
            Key::Named(NamedKey::Space) if self.slideshow.is_some() => self.pause_slideshow(),
            // A look from Explorer ends on the key that began it, the way a
            // glance does: tap, look, tap. A comparison is a mode of its own
            // and keeps the key, as a show does.
            #[cfg(windows)]
            Key::Named(NamedKey::Space) if self.peek.is_some() && self.comparing.is_none() => self.end_peek(event_loop),
            // Up for longer on each picture, down for shorter: the arrows
            // nothing else in the viewer uses, and only during a show.
            Key::Named(NamedKey::ArrowUp) => self.change_interval(true),
            Key::Named(NamedKey::ArrowDown) => self.change_interval(false),
            // On an animated image the space bar is its pause; everywhere
            // else it steps to the next file, as it always has.
            Key::Named(NamedKey::Space) => match self.shown.as_mut().and_then(|shown| shown.player.as_mut()) {
                Some(player) => {
                    player.toggle_paused(Instant::now());
                    self.set_title();
                }
                None => self.navigate(Step::Next),
            },
            Key::Named(NamedKey::ArrowRight | NamedKey::PageDown) => {
                self.navigate(Step::Next);
            }
            Key::Named(NamedKey::ArrowLeft | NamedKey::PageUp | NamedKey::Backspace) => {
                self.navigate(Step::Previous);
            }
            Key::Named(NamedKey::Home) => self.navigate(Step::First),
            Key::Named(NamedKey::End) => self.navigate(Step::Last),
            Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
            // To the recycle bin, and on to the next picture. Undoable from
            // the bin and from Explorer's own undo, which is what lets this
            // go without a confirmation on every frame.
            Key::Named(NamedKey::Delete) => self.recycle_current(),
            // The name box opens with the name in it, selected — F2 means
            // "change this name", and typing should replace it.
            Key::Named(NamedKey::F2) => self.begin_rename(),
            Key::Character(character) => match character.as_str() {
                // The order the arrows walk the folder in, and the other way
                // round.
                "a" => self.step_order(false),
                "A" => self.step_order(true),
                "+" | "=" => self.zoom(1.0),
                "-" | "_" => self.zoom(-1.0),
                "0" => self.reframe(Reframe::Fit),
                "1" => self.reframe(Reframe::Actual),
                // What the file says about itself. The panel is an overlay,
                // so the picture keeps its framing while it is up.
                "i" | "I" => {
                    self.interface.toggle_info();
                    self.request_redraw();
                }
                // What shows through a transparent pixel. A cut-out judged
                // against one backdrop is a cut-out judged against one
                // background, which is how a halo reaches a customer.
                "b" | "B" => {
                    if let Some(renderer) = self.renderer.as_mut() {
                        let next = renderer.backdrop().next();
                        renderer.set_backdrop(next);
                        self.interface.toast(
                            match next.name() {
                                Some(name) => format!("backdrop: {name}"),
                                None => "backdrop: the viewer's own".to_string(),
                            },
                            Instant::now(),
                        );
                        self.request_redraw();
                    }
                }
                // A quarter turn of the view. Shift for the other way, which
                // arrives as the capital letter and needs no modifier state.
                "r" => self.turn(true),
                "R" => self.turn(false),
                // Mirror. Horizontal is the common one - a selfie, a scan fed
                // in the wrong way round - so it gets the bare key.
                "f" => self.flip(true),
                "F" => self.flip(false),
                // Hold the framing across a step, for comparing a series
                // frame by frame. Announced by a toast and shown in the
                // status line: a mode with no sign of itself is a mode the
                // user fights rather than uses.
                "l" | "L" => {
                    self.zoom_locked = !self.zoom_locked;
                    self.interface
                        .toast(if self.zoom_locked { "zoom locked" } else { "zoom unlocked" }, Instant::now());
                    self.request_redraw();
                }
                // A look at the pixels, held rather than toggled. The release
                // is answered in the event loop, not here.
                "z" | "Z" => self.hold_loupe(),
                // Going through a shoot: keep, reject, and take it back.
                //
                // `P` and `X` are the letters Lightroom uses, which is what
                // the hands of anyone who has culled a shoot already know —
                // and culling is the one job where the keys are pressed
                // hundreds of times in a row, so meeting the habit matters
                // more here than anywhere else in the viewer. `U` for
                // unmarked follows them.
                //
                // Both letters were in use, which is why v0.33 moved three
                // other keys to clear them: the eyedropper to `C`, the
                // clipping zebra to `G`, the crop to `Ctrl+X`.
                "p" | "P" => self.mark_current(crate::cull::Mark::Keep),
                "x" | "X" => self.mark_current(crate::cull::Mark::Reject),
                "u" | "U" => self.mark_current(crate::cull::Mark::Unmarked),
                // Walk only the pictures that have been judged, or the whole
                // folder again.
                "m" | "M" => self.toggle_filter(),
                // Two pictures at once: this one pinned, the next beside it.
                // Shift for the blink, the way Shift turns the other way on
                // `R` — the same comparison, shown one over the other.
                "v" => self.compare(Layout::Side),
                "V" => self.compare(Layout::Blink),
                // A slideshow, in the folder's order or shuffled — Shift for
                // the other way of going through the same folder, as it is on
                // `V`.
                "s" => self.toggle_slideshow(false),
                "S" => self.toggle_slideshow(true),
                // The picture on another display: a television, a projector.
                "d" | "D" => self.present(event_loop),
                // The newest picture, now and as each new one arrives.
                "n" | "N" => self.toggle_following(),
                // The desktop: this picture, or this folder on a schedule —
                // Shift for the folder, the way Shift on `S` is the other way
                // through the same pictures.
                "w" => self.wallpaper_picture(),
                "W" => self.wallpaper_folder(),
                // The colour under the cursor. A mode, so it can be pointed
                // about the picture and clicked with one hand.
                "c" | "C" => self.toggle_picking(),
                // The settings. A dialog rather than a panel: it is a place
                // you go to and come back from, not something to look at a
                // picture alongside.
                "," => {
                    self.interface.toggle_settings();
                    if self.interface.settings_shown() {
                        self.settings_opened();
                    }
                    self.request_redraw();
                }
                // The colour path, spelled out. Reachable from the keyboard
                // as well as by clicking the status line's colour chip: the
                // toolbar and the status line carry nothing the keys do not.
                "k" => {
                    self.interface.toggle_passport();
                    self.request_redraw();
                }
                // The same passport, on the clipboard as Markdown: the
                // answer to "why does it look wrong" is usually wanted by
                // somebody else.
                "K" => self.copy_passport(),
                // Where the viewer has been, over the picture.
                "o" | "O" => self.toggle_start(),
                // Which pixels the file itself clipped. A viewing aid, so
                // it belongs to the renderer rather than to the picture: it
                // costs one uniform write and survives a step to the next
                // image, which is what makes it usable for checking a series.
                //
                // `G` since v0.33 — "gamut", and the nearest free letter to
                // the idea. `C` went to the eyedropper, which the owner asked
                // for, and the eyedropper's `P` went to the keep mark.
                "g" | "G" => {
                    if let Some(renderer) = self.renderer.as_mut() {
                        let next = !renderer.zebra();
                        renderer.set_zebra(next);
                        self.interface.toast(if next { "clipping shown" } else { "clipping hidden" }, Instant::now());
                        self.request_redraw();
                    }
                }
                // What tones the picture is made of. The count is started
                // here rather than at load: a file nobody asked to measure
                // stays unmeasured, which is what keeps this off the path to
                // the first pixel.
                // Hand the picture to the program that edits it. Windows
                // knows which one that is, so the key works before anyone
                // has opened the settings.
                "e" | "E" => self.open_in_program(None),
                "h" | "H" => {
                    self.interface.toggle_histogram();
                    self.count_if_wanted();
                    self.request_redraw();
                }
                // The chrome disappears by design, so the list of what the
                // keys do has to be reachable from the keys themselves.
                "?" => {
                    self.interface.toggle_keys();
                    self.request_redraw();
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Count the tones of the picture on screen, if the histogram is showing
    /// and this picture has not been counted yet.
    ///
    /// The count runs on a worker thread and comes back as an event, for the
    /// same reason a decode does: a 60-megapixel file takes long enough that
    /// doing it here would stall the key that asked for it. The pixels are
    /// taken from the loader's cache, which is already holding them for the
    /// picture on screen — nothing is decoded twice.
    fn count_if_wanted(&mut self) {
        if !self.interface.histogram_shown() {
            return;
        }
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        // Already counted, already counting, or standing in for the real
        // image — in each case there is nothing to start.
        if shown.histogram.is_some() || shown.counting || shown.fidelity != Fidelity::Full {
            return;
        }
        let path = shown.path.clone();
        // A pasted picture is not in the loader's cache — it was never a file
        // — so its pixels come from the one copy the application holds.
        let pixels = if shown.pasted {
            self.pasted.clone()
        } else {
            match self.loader.request(&path) {
                Request::Ready(image) => Some(image.image.clone()),
                // The full decode is still on its way. `upload` calls back
                // here when it lands, so the count is not lost — only deferred.
                Request::Pending => None,
            }
        };
        let Some(pixels) = pixels else {
            return;
        };

        if let Some(shown) = self.shown.as_mut() {
            shown.counting = true;
        }

        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let histogram = Histogram::of(&pixels);
            // The window may be gone by the time this finishes; there is
            // nobody left to tell, and that is fine.
            let _ = proxy.send_event(Event::Counted(path, Box::new(histogram)));
        });
    }

    /// Make the small copy the minimap draws, if the picture on screen has
    /// not got one.
    ///
    /// On this thread rather than a worker, unlike the histogram: the copy is
    /// a sampled grid of at most 160 by 160, which is twenty-five thousand
    /// reads however large the file is — a fraction of a millisecond, where
    /// counting a sixty-megapixel histogram is tens of them. A worker would
    /// cost an event round-trip to save nothing.
    ///
    /// Made whether or not the minimap is on screen, because it is what
    /// `Minimap::Zoomed` needs in hand the instant a zoom crosses the point
    /// where the map appears — building it there would put a decode-sized
    /// pause inside a wheel notch.
    fn map_if_needed(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        // A thumbnail standing in for the picture is the right scene at the
        // wrong detail, and the map would be replaced moments later by one
        // that looks the same.
        if shown.thumbnail.is_some() || shown.fidelity != Fidelity::Full {
            return;
        }

        let path = shown.path.clone();
        // The composition the renderer draws with, so the map is turned the
        // way the picture is.
        let orientation = shown.orientation.then(shown.turn);
        let pasted = shown.pasted;

        let (pixels, transform) = if pasted {
            let Some(pixels) = self.pasted.clone() else {
                return;
            };
            (pixels, ColorTransform::identity())
        } else {
            let Request::Ready(image) = self.loader.request(&path) else {
                // The full decode is still on its way; `upload` calls back
                // here when it lands.
                return;
            };
            let transform = ColorTransform::for_image(image.profile.as_ref(), &self.primaries());
            (image.image.clone(), transform)
        };

        let thumbnail = Thumbnail::of(&pixels, orientation, &transform);
        if let Some(shown) = self.shown.as_mut() {
            shown.thumbnail = thumbnail;
        }
    }

    /// A background count came back.
    fn counted(&mut self, path: PathBuf, histogram: Histogram) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        // The user may have stepped away while it ran. A histogram of the
        // picture they left is not a histogram of the one they are looking at.
        if shown.path != path {
            return;
        }
        shown.histogram = Some(histogram);
        shown.counting = false;
        self.request_redraw();
    }

    /// What is happening to the colour of the picture on screen.
    ///
    /// Built on demand rather than kept: it is asked for only while the panel
    /// is open, and it costs a couple of profile lookups.
    fn passport(&self) -> Option<crate::color::Passport> {
        if !self.interface.passport_shown() {
            return None;
        }
        self.passport_now()
    }

    /// The same, whether or not the panel is up: copying it does not need
    /// the panel open.
    fn passport_now(&self) -> Option<crate::color::Passport> {
        let shown = self.shown.as_ref()?;
        // What this window's screen is converted into: its display's profile,
        // or scRGB while it is in HDR.
        let primaries = self.primaries();
        if shown.pasted {
            // A clipboard bitmap carries no profile, so it is passed through
            // like an untagged file — and the passport says exactly that.
            return Some(crate::color::Passport::new(None, &primaries, &ColorTransform::identity()));
        }
        let Request::Ready(image) = self.loader.request(&shown.path) else {
            return None;
        };
        let transform = ColorTransform::for_image(image.profile.as_ref(), &primaries);
        Some(
            crate::color::Passport::new(image.profile.as_ref(), &primaries, &transform)
                .with_caveat(image.caveat.clone())
                .with_codes(image.codes),
        )
    }

    /// Answer a key pressed with Ctrl held.
    ///
    /// Kept apart from `handle_key` because the two answer different keys:
    /// `C` toggles the clipping zebra and `Ctrl+C` copies the picture, and a
    /// handler that could not tell them apart would do the wrong one.
    fn handle_chord(&mut self, key: &Key) {
        match chord_for(key) {
            Some(Chord::CopyPath) => self.copy_path(),
            Some(Chord::CopyPicture) => self.copy_picture(),
            Some(Chord::Paste) => self.paste_picture(),
            Some(Chord::SaveTurn) => self.save_turn(),
            Some(Chord::SaveAs) => self.begin_save_as(),
            Some(Chord::CleanCopy) => self.begin_clean(),
            Some(Chord::Crop) => self.toggle_crop(),
            Some(Chord::Pattern) => self.begin_pattern(),
            Some(Chord::Print) => self.print(),
            Some(Chord::Open) => self.browse(),
            None => {}
        }
    }

    /// Answer a chord that needs both modifiers.
    fn handle_double_chord(&mut self, chord: DoubleChord) {
        match chord {
            DoubleChord::CopyForSending => self.copy_for_sending(),
        }
    }

    /// Copy the picture in a shape somebody can actually send.
    ///
    /// Two things go on the clipboard at once, the way a drag offers two
    /// (ADR 0021): a JPEG file, shrunk and compressed to fit the budget in the
    /// settings, and the pixels. A chat window or a mail client takes the file
    /// and sends what it weighs; an editor that paints takes the pixels.
    ///
    /// The budget is why the file exists at all. `Ctrl+C` puts a bitmap on the
    /// clipboard and a bitmap has no size to speak of — whoever receives it
    /// compresses it their own way, at their own quality. Asking for "under
    /// 500 KB" only means something if what travels is a file.
    fn copy_for_sending(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let orientation = shown.orientation.then(shown.turn);

        let image = if shown.pasted {
            self.pasted.clone()
        } else {
            let path = shown.path.clone();
            match self.loader.request(&path) {
                Request::Ready(image) => Some(image.image.clone()),
                Request::Pending => None,
            }
        };
        let Some(image) = image else {
            self.interface.toast("still opening", Instant::now());
            self.request_redraw();
            return;
        };

        let sending = self.config.sending;
        let profile = self.profile_on_screen();

        // The colour is baked: what travels is a file going to somebody whose
        // program will very likely ignore a profile, which is the case baking
        // exists for.
        let smaller = crate::export::shrink(&image, sending.width);
        let request = crate::export::Request {
            image: &smaller,
            profile: profile.as_ref(),
            target: crate::export::Target::Jpeg,
            colour: crate::export::Colour::BakeToSrgb,
            quality: 90,
            // Nothing reads a warning on a copy: it goes straight onto the
            // clipboard with no box to say it in. The passport still does.
            caveat: None,
            // The way up it is on screen: whoever receives it has no tag to
            // turn it by.
            orientation,
            exif: None,
        };

        let budget = sending.budget_kb as usize * 1024;
        let found = match crate::export::within_budget(&request, budget) {
            Ok(found) => found,
            Err(error) => {
                self.report(error);
                self.request_redraw();
                return;
            }
        };

        let Some((bytes, quality)) = found else {
            // Said rather than silently exceeded: a copy that broke the budget
            // would be found out by the mail client, not here.
            self.interface
                .toast(format!("cannot fit {} KB — try a smaller width", sending.budget_kb), Instant::now());
            self.request_redraw();
            return;
        };

        match self.write_temporary(&bytes) {
            Ok(path) => {
                let hdrop = crate::drag::to_hdrop(&[&path]);
                let dib = crate::clipboard::to_dib(&smaller);
                let payloads: [(u32, &[u8]); 2] = [(crate::clipboard::HDROP_FORMAT, &hdrop), (crate::clipboard::DIB_FORMAT, &dib)];

                match crate::clipboard::set_formats(&payloads) {
                    Ok(()) => {
                        let kb = bytes.len().div_ceil(1024);
                        self.interface.toast(format!("copied as {kb} KB JPEG, quality {quality}"), Instant::now());
                    }
                    Err(error) => {
                        eprintln!("nitid: {error:#}");
                        self.interface.toast("could not reach the clipboard", Instant::now());
                    }
                }
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Write bytes to a file in the temporary directory, for the clipboard to
    /// point at.
    ///
    /// A viewer does not write to disk unasked (ADR 0020), and this is asked:
    /// the whole point of the key is a file somebody can attach. It goes to
    /// the temporary directory rather than beside the picture, so nothing
    /// appears in the folder a person is looking at, and it is named after the
    /// picture so what lands in a chat carries a name that means something.
    fn write_temporary(&mut self, bytes: &[u8]) -> anyhow::Result<PathBuf> {
        use anyhow::Context;

        let stem = self
            .shown
            .as_ref()
            .filter(|shown| !shown.pasted)
            .and_then(|shown| shown.path.file_stem().map(|stem| stem.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "picture".to_string());

        // A folder of our own inside the temporary directory, named for the
        // process: two viewers copying at once must not write the same path,
        // and a name collision here would hand the clipboard the other one's
        // picture.
        let folder = std::env::temp_dir().join(format!("nitid-{}", std::process::id()));
        std::fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;

        let path = folder.join(format!("{stem}.jpg"));
        std::fs::write(&path, bytes).with_context(|| format!("writing {}", path.display()))?;
        Ok(path)
    }

    /// Take hold of the crop box under the pointer, if a crop is up.
    ///
    /// Answers whether the press belongs to the crop, so the caller can leave
    /// the pan and the drag-out alone rather than asking again about state it
    /// does not own.
    fn begin_crop_drag(&mut self) -> bool {
        let (_, cursor) = self.under_pointer();
        let Some(shown) = self.shown.as_ref() else {
            return false;
        };
        // How much of the picture one screen pixel covers, which is what makes
        // the handles the same size under the pointer at any zoom.
        let per_screen_pixel = 1.0 / shown.view.scale().max(f32::MIN_POSITIVE);
        let point = shown.view.point_in_image(cursor);

        let Some(crop) = self.cropping.as_mut() else {
            return false;
        };
        match crop.handle_at(point, per_screen_pixel) {
            Some(handle) => crop.begin(handle, point),
            // Away from the box: a person who pressed well clear of their crop
            // has changed their mind about where it goes, so a new one is
            // drawn from here rather than the old one dragged over.
            None => crop.begin_fresh(point),
        }
        true
    }

    /// Carry a crop drag to where the pointer is now.
    ///
    /// Answers whether anything moved, so the caller asks for a frame only
    /// when there is a new one to draw.
    fn carry_crop_drag(&mut self) -> bool {
        let (_, cursor) = self.under_pointer();
        let Some(shown) = self.shown.as_ref() else {
            return false;
        };
        let point = shown.view.point_in_image(cursor);

        let Some(crop) = self.cropping.as_mut() else {
            return false;
        };
        if !crop.dragging() {
            return false;
        }
        crop.drag_to(point);
        true
    }

    /// Open or close the crop mode.
    ///
    /// A mode rather than a held key, for the reason the eyedropper is one:
    /// its whole business is to be dragged about with the mouse, and a
    /// gesture that also needs a key held down is a two-handed job.
    fn toggle_crop(&mut self) {
        if self.cropping.is_some() {
            self.cropping = None;
            self.request_redraw();
            return;
        }
        // A crop is framed on one picture over the whole window, and the
        // file it writes is the one on the right: the comparison goes first,
        // so the box is drawn over the picture it will cut.
        self.stop_comparing(Leave::Here);

        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        // The oriented size, which is the picture as the person sees it. The
        // crop is framed in those coordinates.
        self.cropping = Some(crate::crop::Crop::new(shown.size));
        self.request_redraw();
    }

    /// What the crop overlay should draw, in the window's own points.
    ///
    /// The mapping from image pixels to the screen is the view's
    /// (`point_on_screen`), so the interface never works out where the picture
    /// is: one rule, in the module whose business it is.
    fn crop_view(&self) -> Option<crate::interface::CropView> {
        let crop = self.cropping.as_ref()?;
        let shown = self.shown.as_ref()?;
        let scale = self.scale_factor().max(0.01);

        let area = crop.area();
        let top_left = shown.view.point_on_screen((area.left, area.top));
        let bottom_right = shown.view.point_on_screen((area.right, area.bottom));
        // The view answers in physical pixels of the room the picture has;
        // egui lays out in logical points of the window. A window on a 200%
        // display would otherwise draw the box at twice the size of the
        // picture it sits over, and one with a bar pinned open, above it.
        let (left, top, _, _) = self.picture_rect();
        let in_points = |(x, y): (f32, f32)| egui::pos2((x + left as f32) / scale, (y + top as f32) / scale);
        let rect = egui::Rect::from_min_max(in_points(top_left), in_points(bottom_right));

        let (_, _, width, height) = area.to_pixels(crop.image());
        Some(crate::interface::CropView {
            rect,
            size: (width, height),
            ratio: crop.ratio,
            lossless: self.lossless_offer(),
            // Asked of the picture on screen rather than of the path: a
            // sixteen-bit source narrows whenever it is re-encoded, and the
            // bar says so beside whichever message it is showing.
            narrows: shown.depth == crate::image_source::Depth::Sixteen,
        })
    }

    /// What a lossless crop of the file on screen would do with the box.
    ///
    /// `None` when the file cannot be cropped without an encoder at all,
    /// which the bar says out loud: a person who chose this viewer for its
    /// honesty is owed the reason rather than a silently different result.
    fn lossless_offer(&self) -> Option<crate::interface::Lossless> {
        let crop = self.cropping.as_ref()?;
        let shown = self.shown.as_ref()?;
        if shown.pasted {
            return None;
        }
        // A turned picture is framed in the coordinates it is seen in, and the
        // file's grid is in the coordinates it is stored in. Rather than
        // mapping one onto the other — a second place for the orientation rule
        // to live, and so to drift — the lossless path is offered only where
        // the two agree.
        if shown.orientation != Orientation::Normal || shown.turn != Orientation::Normal {
            return None;
        }

        let grid = self.grid_on_screen()?;
        let (x, y, width, height) = crop.area().to_pixels(crop.image());
        let wanted = crate::jpeg_lossless::Rect::new(x, y, width, height);
        let snapped = crate::jpeg_lossless::snap(wanted, crop.image(), grid)?;

        Some(crate::interface::Lossless {
            snapped: (snapped.x, snapped.y, snapped.width, snapped.height),
            exact: snapped == wanted,
        })
    }

    /// The compression grid of the file on screen, if it has one.
    fn grid_on_screen(&self) -> Option<crate::jpeg_lossless::Grid> {
        let shown = self.shown.as_ref()?;
        if shown.format != Some(crate::format::Format::Jpeg) {
            return None;
        }
        let bytes = std::fs::read(&shown.path).ok()?;
        crate::jpeg_lossless::grid_of(&bytes)
    }

    /// Do what the crop bar asked for.
    fn act_on_crop(&mut self, action: crate::interface::CropAction) {
        match action {
            crate::interface::CropAction::Cancel => self.cropping = None,
            crate::interface::CropAction::Reset => {
                if let Some(crop) = self.cropping.as_mut() {
                    crop.reset();
                }
            }
            crate::interface::CropAction::Ratio(ratio) => {
                if let Some(crop) = self.cropping.as_mut() {
                    crop.set_ratio(ratio);
                }
            }
            crate::interface::CropAction::Take => self.take_crop(),
        }
        self.request_redraw();
    }

    /// Write the framed crop out, as a copy beside the original.
    ///
    /// A copy, never in place. Cropping throws pixels away, and a viewer that
    /// did that to the file itself could destroy a photograph with one
    /// keystroke and no undo. The turn saved by `Ctrl+S` is the opposite case,
    /// and is why the two are different keys: that one changes a label and can
    /// be turned back.
    fn take_crop(&mut self) {
        let Some(crop) = self.cropping else {
            return;
        };
        let Some(path) = self.file_on_screen() else {
            return;
        };

        let (x, y, width, height) = crop.area().to_pixels(crop.image());
        let lossless = self.lossless_offer();

        // Beside the original, under a name of its own. The name is not asked
        // for: the crop bar is already a modal gesture, and a second box on
        // top of it to type into would turn one action into a form.
        let Some(folder) = path.parent().map(Path::to_path_buf) else {
            self.interface.toast("nowhere to save it", Instant::now());
            self.request_redraw();
            return;
        };
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "picture".to_string());

        let outcome = match lossless {
            // The file can carry the crop without an encoder, so it does.
            Some(offer) => {
                let extension = path
                    .extension()
                    .map(|extension| extension.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "jpg".to_string());
                match free_name(&folder, &stem, &extension) {
                    Some(destination) => self.crop_losslessly(&path, offer, &destination),
                    None => Err(anyhow::anyhow!("there is nowhere to put the crop")),
                }
            }
            None => match free_name(&folder, &stem, "png") {
                Some(destination) => self.crop_by_re_encoding((x, y, width, height), &destination),
                None => Err(anyhow::anyhow!("there is nowhere to put the crop")),
            },
        };

        match outcome {
            Ok(name) => {
                self.cropping = None;
                self.interface.toast(format!("cropped to {name}"), Instant::now());
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Write the crop by moving the file's own coefficients.
    fn crop_losslessly(&mut self, path: &Path, offer: crate::interface::Lossless, destination: &Path) -> anyhow::Result<String> {
        let bytes = std::fs::read(path)?;
        let (x, y, width, height) = offer.snapped;
        let rect = crate::jpeg_lossless::Rect::new(x, y, width, height);

        match crate::jpeg_lossless::crop(&bytes, rect)? {
            Ok(cropped) => {
                save_new(destination, &cropped)?;
                self.adopt(destination);
                Ok(name_of(destination))
            }
            // The offer was worked out from this same file a moment ago, so
            // this is not the ordinary path. It is reported rather than
            // quietly re-encoded: the person was told the crop would not be.
            Err(refusal) => anyhow::bail!("this crop cannot be done without re-encoding: {}", refusal.reason()),
        }
    }

    /// Write the crop by decoding, cutting and encoding again.
    ///
    /// The path for everything that is not a baseline JPEG on the grid. PNG is
    /// the format, because it is lossless: a crop that has to be re-encoded
    /// should at least not lose anything a second time.
    fn crop_by_re_encoding(&mut self, rect: (u32, u32, u32, u32), destination: &Path) -> anyhow::Result<String> {
        let Some(shown) = self.shown.as_ref() else {
            anyhow::bail!("there is no picture to crop");
        };
        let pasted = shown.pasted;
        let source = shown.path.clone();
        let orientation = shown.orientation.then(shown.turn);

        let image = if pasted {
            self.pasted.clone()
        } else {
            match self.loader.request(&source) {
                Request::Ready(image) => Some(image.image.clone()),
                Request::Pending => None,
            }
        };
        let Some(image) = image else {
            anyhow::bail!("the picture is still opening");
        };

        let profile = self.profile_on_screen();
        let cut = crate::export::cut(&image, orientation, rect)?;
        let request = crate::export::Request {
            image: &cut,
            profile: profile.as_ref(),
            target: crate::export::Target::Png,
            colour: crate::export::Colour::KeepProfile,
            quality: 100,
            caveat: None,
            // The cut is upright already.
            orientation: Orientation::Normal,
            exif: None,
        };
        crate::export::save(&request, destination)?;
        self.adopt(destination);
        Ok(name_of(destination))
    }

    /// Write the turn on screen into the file, and stop calling it a turn.
    ///
    /// What is written is the orientation the picture *is*, not the turn that
    /// was asked for: the file already carried one, and the two compose the
    /// same way the renderer composes them to draw the thing. Saving only
    /// `turn` would throw away the file's own orientation and land a
    /// photograph somewhere nobody asked for.
    ///
    /// Afterwards the turn is folded into the file's orientation and cleared.
    /// The picture on screen does not move - it is the same composition,
    /// described differently - but pressing save again now writes the same
    /// value rather than turning it further, and stepping away and back shows
    /// what was saved.
    fn save_turn(&mut self) {
        let Some(path) = self.file_on_screen() else {
            return;
        };
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let saved = shown.orientation.then(shown.turn);
        let name = name_of(&path);

        match crate::rotate::save_orientation(&path, saved) {
            Ok(()) => {
                if let Some(shown) = self.shown.as_mut() {
                    shown.orientation = saved;
                    shown.turn = Orientation::Normal;
                }
                // The loader holds what the file said when it was read, and
                // that is now out of date - without this, stepping away and
                // back would show the turn undone.
                self.loader.forget(&path);
                if let Some(folder) = self.folder.as_mut() {
                    folder.restamp(&path);
                }
                self.interface.toast(format!("{name} keeps the turn"), Instant::now());
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Say what this picture is worth, and write it into the file.
    ///
    /// Written straight through rather than gathered up and saved at the end.
    /// A cull is hundreds of presses and the answer has to survive the window
    /// closing, the power going, and the folder being opened somewhere else —
    /// a pass held in memory until a save key is pressed is a pass that gets
    /// lost, and the person doing it has no way to tell that it has.
    ///
    /// Pressing the mark a picture already carries takes it off. That is what
    /// makes the three keys enough: `P` on a kept frame is the same "no, not
    /// that" as `U`, and reaching for a different key to undo the key just
    /// pressed is a thing to remember rather than a thing to do.
    fn mark_current(&mut self, mark: crate::cull::Mark) {
        let Some(path) = self.file_on_screen() else {
            return;
        };
        let name = name_of(&path);

        // The same key twice is "take it back". Read from the file rather
        // than from anything held here: another program may have written to
        // it since, and the mark on screen is a claim about the file.
        let current = crate::cull::read(&path);
        let mark = if current == mark { crate::cull::Mark::Unmarked } else { mark };

        match crate::cull::write(&path, mark) {
            Ok(()) => {
                if let Some(shown) = self.shown.as_mut() {
                    shown.mark = mark;
                }
                // The loader is holding the bytes as they were before the tag
                // went in; left alone, stepping away and back would show the
                // mark undone. The same reason the saved turn forgets.
                self.loader.forget(&path);
                // The viewer's own write, not news from outside: the folder
                // watch must not answer it by loading the picture again.
                if let Some(folder) = self.folder.as_mut() {
                    folder.restamp(&path);
                }
                self.interface.toast(
                    match mark {
                        crate::cull::Mark::Unmarked => format!("{name}: mark taken off"),
                        other => format!("{name}: {}", other.name()),
                    },
                    Instant::now(),
                );
                // A picture that has just stopped belonging in the filtered
                // walk has to leave it, or the arrow keys keep landing on it
                // and the filter reads as broken.
                self.refilter();
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Walk only the pictures that have been judged, or the whole folder.
    fn toggle_filter(&mut self) {
        let Some(folder) = self.folder.as_mut() else {
            return;
        };

        if folder.marked_only() {
            let count = folder.set_marked(None);
            // The name pattern may still be up, and then "the whole folder"
            // would be a lie about what the arrow keys now walk.
            let message = match folder.pattern() {
                Some(pattern) => format!("every picture named {}: {count}", pattern.text()),
                None => format!("the whole folder: {count}"),
            };
            self.interface.toast(message, Instant::now());
        } else {
            let count = folder.set_marked(Some(Box::new(|path: &Path| crate::cull::read(path).is_marked())));
            // Nothing marked is a real answer and it is said, rather than
            // leaving a person with arrow keys that have quietly stopped
            // working. The filter stays up: it is what they asked for, and
            // one mark makes it useful without pressing anything else.
            self.interface.toast(
                match count {
                    0 => "no picture here is marked yet".to_string(),
                    1 => "1 marked picture".to_string(),
                    many => format!("{many} marked pictures"),
                },
                Instant::now(),
            );
        }
        self.request_redraw();
    }

    /// Re-run the filters, if any are up, against the marks as they stand now.
    fn refilter(&mut self) {
        if let Some(folder) = self.folder.as_mut() {
            folder.refilter();
        }
    }

    /// `Ctrl+P`: print the picture on screen, through the dialog Windows
    /// prints with (ADR 0036).
    ///
    /// What is printed is what is shown: the turn on screen, the frame of an
    /// animation that is up, a vector drawn for the paper, a pasted picture.
    /// The colour is made sRGB on the way, by the print module, on one of the
    /// print system's threads — the window does not wait for a sixty-megapixel
    /// photograph to be converted before the dialog opens.
    fn print(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let orientation = shown.orientation.then(shown.turn);
        let title = if shown.pasted { "pasted picture".to_string() } else { name_of(&shown.path) };

        let picture = if let Some(vector) = &shown.vector {
            Some(crate::print::Picture::Vector(vector.clone()))
        } else if shown.pasted {
            // Numbers with nothing said about them — see ADR 0020.
            self.pasted.clone().map(|image| crate::print::Picture::Raster { image, profile: None })
        } else {
            match self.loader.request(&shown.path) {
                Request::Ready(loaded) => {
                    let image = shown.player.as_ref().map_or_else(|| loaded.image.clone(), |player| player.frame().clone());
                    Some(crate::print::Picture::Raster {
                        image,
                        profile: loaded.profile.clone().map(Box::new),
                    })
                }
                Request::Pending => None,
            }
        };
        let Some(picture) = picture else {
            self.interface.toast("still opening", Instant::now());
            self.request_redraw();
            return;
        };
        let Some(window) = self.window.as_ref() else {
            return;
        };

        let job = crate::print::Job { title, picture, orientation };
        let proxy = self.proxy.clone();
        if let Err(error) = crate::print::show(window, job, move |outcome| {
            let _ = proxy.send_event(Event::Printed(outcome));
        }) {
            self.report(error.context("the print dialog did not open"));
        }
        self.request_redraw();
    }

    /// `Ctrl+F`: open the box that narrows the walk to names matching a
    /// pattern, with the pattern that is up already in it.
    fn begin_pattern(&mut self) {
        let Some(folder) = self.folder.as_ref() else {
            return;
        };
        let typed = folder.pattern().map(|pattern| pattern.text().to_string()).unwrap_or_default();
        self.interface.begin_pattern(&typed);
        self.request_redraw();
    }

    /// Walk only the names the typed pattern admits; an empty box walks every
    /// name again.
    fn apply_pattern(&mut self, typed: &str) {
        let Some(folder) = self.folder.as_mut() else {
            return;
        };
        let pattern = Pattern::parse(typed);
        let text = pattern.as_ref().map(|pattern| pattern.text().to_string());
        let count = folder.set_pattern(pattern);
        // Said with the count, for the reason the marks filter says it: a
        // pattern that matches nothing is a real answer, and arrow keys that
        // have quietly stopped working are not.
        let message = match (&text, count) {
            (None, count) => format!("every name again: {count}"),
            (Some(text), 0) => format!("no picture here is named {text}"),
            (Some(text), 1) => format!("1 picture named {text}"),
            (Some(text), count) => format!("{count} pictures named {text}"),
        };
        self.interface.toast(message, Instant::now());
        // Following the folder means the newest of what is walked, and the
        // walk has just changed under it.
        if self.following {
            self.go_to_newest();
        }
        self.request_redraw();
    }

    /// `N`: put the newest picture up now and every new one as it arrives,
    /// or stop.
    ///
    /// A mode, said in a toast and in the status line, rather than a rule the
    /// viewer applies by itself — "jump when the newest was on screen" would
    /// jump on the viewer's own crop and on a mark written into the newest
    /// file, and a picture that moves by a rule nobody stated is a picture the
    /// person fights. Esc does not end it, any more than it ends the held
    /// framing: it is a way of looking, not a box in front of the picture.
    fn toggle_following(&mut self) {
        if self.following {
            self.following = false;
            self.arrival_owed = false;
            self.interface.toast("no longer following the folder", Instant::now());
            self.request_redraw();
            return;
        }

        let Some(folder) = self.folder.as_ref() else {
            self.interface.toast("open a picture to follow its folder", Instant::now());
            self.request_redraw();
            return;
        };
        if folder.watched().is_none() {
            self.interface.toast("a selection of files has no folder to follow", Instant::now());
            self.request_redraw();
            return;
        }

        self.following = true;
        let message = match folder.pattern() {
            Some(pattern) => format!("following the folder: the newest {} comes up as it arrives", pattern.text()),
            None => "following the folder: the newest picture comes up as it arrives".to_string(),
        };
        self.interface.toast(message, Instant::now());
        self.go_to_newest();
        self.request_redraw();
    }

    /// Show the newest picture the arrow keys walk, if it is not up already.
    fn go_to_newest(&mut self) {
        let Some(folder) = self.folder.as_mut() else {
            return;
        };
        let Some(newest) = folder.newest().map(Path::to_path_buf) else {
            return;
        };
        let on_screen = self.shown.as_ref().filter(|shown| !shown.pasted).map(|shown| shown.path.as_path());
        if on_screen == Some(newest.as_path()) {
            return;
        }
        folder.go_to(&newest);
        self.show(&newest);
    }

    /// Put the start screen up: the folders the viewer has been to, newest
    /// first, each showing the picture last looked at there.
    ///
    /// Over a picture, the keyboard starts on the second tile — the folder
    /// before this one — the way switching windows starts on the window
    /// before this one: the first tile is where you already are.
    fn open_start(&mut self) {
        let now = crate::recent::now();
        let mut wanted = Vec::new();
        let tiles: Vec<crate::interface::Tile> = self
            .recent
            .reachable()
            .into_iter()
            .map(|entry| {
                let modified = std::fs::metadata(&entry.path).and_then(|metadata| metadata.modified()).ok();
                let made = self.pictured.get(&entry.path).filter(|made| made.modified == modified);
                let full = made.is_some_and(|made| made.full);
                if !full {
                    wanted.push(entry.path.clone());
                }
                crate::interface::Tile {
                    folder: entry.title(),
                    name: name_of(&entry.path),
                    ago: crate::recent::ago(now, entry.when),
                    picture: made.and_then(|made| made.picture.clone()),
                    waiting: !full,
                    path: entry.path,
                }
            })
            .collect();
        if !wanted.is_empty() {
            self.pictures.make(wanted, &self.primaries());
        }

        let selected = first_tile(self.shown.is_some(), tiles.len());
        self.start = Some(StartScreen { tiles, selected });
        self.start_version += 1;
        // Modes that belong to the picture end here: the picture is not on
        // screen to be read, cropped or compared.
        self.picking = false;
        self.cropping = None;
        self.set_title();
        self.wants_frame = true;
        self.request_redraw();
    }

    /// Take the start screen away, if it is up.
    fn close_start(&mut self) {
        if self.start.take().is_none() {
            return;
        }
        // The pictures still being made are for nobody now.
        self.pictures.stop();
        self.start_version += 1;
        self.set_title();
        self.wants_frame = true;
        self.request_redraw();
    }

    /// `O`: the start screen over the picture, or the picture again.
    ///
    /// With nothing behind it, the screen stays: there is nothing to go back
    /// to, and an empty window is the thing the screen replaced.
    fn toggle_start(&mut self) {
        match self.start {
            Some(_) if self.shown.is_some() => self.close_start(),
            Some(_) => {}
            None => self.open_start(),
        }
    }

    /// A key, while the start screen is up.
    fn start_key(&mut self, key: &Key, event_loop: &ActiveEventLoop) {
        match route_for(self.modifiers) {
            // Two chords mean something here: another picture from a dialog,
            // and the one on the clipboard. The rest act on a picture.
            Route::Chord => match chord_for(key) {
                Some(Chord::Open) => self.browse(),
                Some(Chord::Paste) => self.paste_picture(),
                _ => {}
            },
            Route::Bare => {
                let columns = self.interface.recent_columns();
                let Some(start) = self.start.as_mut() else {
                    return;
                };
                if let Some(selected) = step_in_grid(key, start.selected, start.tiles.len(), columns) {
                    if selected != start.selected {
                        start.selected = selected;
                        self.start_version += 1;
                        self.request_redraw();
                    }
                    return;
                }
                let chosen = start.tiles.get(start.selected).map(|tile| tile.path.clone());
                match key {
                    Key::Named(NamedKey::Enter) => {
                        if let Some(path) = chosen {
                            self.act_on_start(RecentAction::Open(path));
                        }
                    }
                    Key::Named(NamedKey::Delete) => {
                        if let Some(path) = chosen {
                            self.act_on_start(RecentAction::Forget(path));
                        }
                    }
                    Key::Named(NamedKey::Escape) if self.interface.settings_shown() => {
                        self.interface.close_settings();
                        self.request_redraw();
                    }
                    // Back to the picture behind the screen, or — with none
                    // behind it — out, as Esc always did on an empty window.
                    Key::Named(NamedKey::Escape) => match self.shown {
                        Some(_) => self.close_start(),
                        None => event_loop.exit(),
                    },
                    Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
                    Key::Character(character) => match character.as_str() {
                        "o" | "O" => self.toggle_start(),
                        "?" => {
                            self.interface.toggle_keys();
                            self.request_redraw();
                        }
                        "," => {
                            self.interface.toggle_settings();
                            if self.interface.settings_shown() {
                                self.settings_opened();
                            }
                            self.request_redraw();
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            Route::DoubleChord | Route::Program => {}
        }
    }

    /// Do what the start screen asked.
    fn act_on_start(&mut self, asked: RecentAction) {
        match asked {
            // Back to that picture, in its folder. A file deleted since is
            // not a dead end: the folder opens on its first picture instead.
            RecentAction::Open(path) => self.open(&[path]),
            RecentAction::Forget(path) => self.forget_folders(&[path]),
            RecentAction::Browse => self.browse(),
        }
    }

    /// A tile's picture arrived from the worker.
    fn pictured(&mut self, made: crate::recent::pictures::Made) {
        let crate::recent::pictures::Made { path, picture, full } = made;
        let modified = std::fs::metadata(&path).and_then(|metadata| metadata.modified()).ok();
        let entry = self.pictured.entry(path.clone()).or_insert(Pictured {
            picture: None,
            full: false,
            modified,
        });
        // A sharp picture that could not be made leaves the embedded one in
        // place rather than taking it away: it is still the right picture.
        if picture.is_some() {
            entry.picture = picture;
        }
        entry.full |= full;
        entry.modified = modified;

        let (picture, full) = (entry.picture.clone(), entry.full);
        let Some(start) = self.start.as_mut() else {
            return;
        };
        if let Some(tile) = start.tiles.iter_mut().find(|tile| tile.path == path) {
            tile.picture = picture;
            tile.waiting = !full;
            self.start_version += 1;
            self.request_redraw();
        }
    }

    /// Listen for the hotkey the settings name — once there is a window to
    /// bring forward, and again whenever the settings change it.
    ///
    /// Asked on every pass of the loop and answered at once when nothing
    /// changed: one comparison, and no thread or registration until there is
    /// something to do.
    fn keep_hotkey(&mut self) {
        if self.window.is_none() || !(self.shown_once || self.start.is_some()) {
            return;
        }
        let wanted = self.config.behaviour.hotkey;
        if self.hotkey_for == Some(wanted) {
            return;
        }
        self.hotkey_for = Some(wanted);
        // The old combination is let go of first: asked for again — the
        // same key, saved again by the dialog — it would be refused as held,
        // by this very window.
        self.hotkey = None;

        let said = match wanted {
            None => "Off: no key is taken from the rest of Windows.".to_string(),
            Some(hotkey) => {
                let proxy = self.proxy.clone();
                match crate::hotkey::listen(hotkey, move || {
                    let _ = proxy.send_event(Event::Hotkey);
                }) {
                    Ok(listening) => {
                        self.hotkey = Some(listening);
                        format!("{hotkey} is listening.")
                    }
                    Err(refused) => {
                        // Said when it happens, as well as in the settings: a
                        // key that silently does nothing is a key that gets
                        // pressed harder.
                        self.interface.toast(format!("{hotkey} is not listening: {refused}"), Instant::now());
                        self.request_redraw();
                        format!("{hotkey} is not listening: {refused}. Choose another.")
                    }
                }
            }
        };
        self.interface.set_hotkey_status(Some(said));
    }

    /// The hotkey was pressed: find the newest picture in the folders on the
    /// start screen, off this thread — a network folder can take seconds to
    /// list, and the window must keep answering meanwhile.
    fn hotkey_pressed(&mut self) {
        let folders: Vec<PathBuf> = self.recent.entries().iter().filter_map(|entry| entry.folder().map(Path::to_path_buf)).collect();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(Event::Newest(crate::recent::newest(&folders)));
        });
    }

    /// The newest picture was found: bring the window forward with it.
    fn newest_found(&mut self, found: Option<PathBuf>) {
        #[cfg(windows)]
        self.raise();
        let Some(path) = found else {
            self.interface.toast("no pictures in the folders on the start screen", Instant::now());
            self.request_redraw();
            return;
        };
        let on_screen = self.shown.as_ref().filter(|shown| !shown.pasted).map(|shown| shown.path.as_path());
        if on_screen == Some(path.as_path()) {
            self.close_start();
            return;
        }
        // In the folder already being walked, it is a step there; anywhere
        // else, its folder opens on it.
        if self.folder.as_mut().is_some_and(|folder| folder.go_to(&path)) {
            self.show(&path);
        } else {
            self.open(&[path]);
        }
    }

    /// `Ctrl+O`, or the start screen's button: Windows' own open dialog,
    /// starting in the folder on screen.
    fn browse(&mut self) {
        #[cfg(windows)]
        {
            let Some(window) = self.window.clone() else {
                return;
            };
            let folder = self.folder.as_ref().and_then(Folder::watched).map(Path::to_path_buf);
            let proxy = self.proxy.clone();
            crate::browse::choose(&window, folder.as_deref(), move |chosen| {
                let _ = proxy.send_event(Event::Chosen(chosen));
            });
        }
        #[cfg(not(windows))]
        {
            let _ = Event::Chosen(Ok(Vec::new()));
            self.interface.toast("the open dialog is Windows' own", Instant::now());
            self.request_redraw();
        }
    }

    /// What the open dialog came back with.
    fn chosen(&mut self, chosen: Result<Vec<PathBuf>, String>) {
        match chosen {
            // Cancelled: whatever was up stays up.
            Ok(paths) if paths.is_empty() => {}
            Ok(paths) => self.open(&paths),
            Err(why) => {
                eprintln!("nitid: the open dialog: {why}");
                self.interface.toast("the open dialog could not be shown", Instant::now());
                self.request_redraw();
            }
        }
    }

    /// `Shift+K`: the colour passport on the clipboard, as Markdown.
    fn copy_passport(&mut self) {
        let Some(passport) = self.passport_now() else {
            self.interface.toast("open a picture to say what its colour is doing", Instant::now());
            self.request_redraw();
            return;
        };
        let status = self.status();
        let picture = status.size.map(|(width, height)| {
            let mut said = Vec::new();
            if let Some(format) = status.format {
                said.push(format.name().to_string());
            }
            if let Some(depth) = status.depth {
                said.push(
                    match depth {
                        Depth::Eight => "8-bit",
                        Depth::Sixteen => "16-bit",
                    }
                    .to_string(),
                );
            }
            said.push(format!("{width}×{height}"));
            said.join(", ")
        });
        let markdown = passport.markdown(&crate::color::About {
            name: &status.name,
            picture,
            range: self.range(),
        });
        self.interface.context().copy_text(markdown);
        self.interface.toast("colour passport copied as Markdown", Instant::now());
        self.request_redraw();
    }

    /// Whether a box has the keyboard: a name, a pattern, a format being
    /// chosen, a clean copy being decided.
    fn boxed(&self) -> bool {
        self.interface.typing() || self.interface.saving() || self.interface.cleaning()
    }

    /// Whether the picture must not change by itself right now: a box is up,
    /// or a crop is being framed. A slideshow waits for this, and so does a
    /// picture arriving in a followed folder.
    fn busy(&self) -> bool {
        // The start screen too: a followed folder or a slideshow putting a
        // picture up would take the screen away from under the person
        // choosing on it.
        self.boxed() || self.cropping.is_some() || self.start.is_some()
    }

    /// Listen to the folder being walked, and only to it.
    ///
    /// Started once the first picture is on screen, not before: listening
    /// costs a thread and a kernel handle, and nothing that is not the picture
    /// is allowed in front of the picture. The folder is read once as soon as
    /// the watch begins, for whatever arrived between opening it and now.
    fn keep_watch(&mut self) {
        if !self.shown_once {
            return;
        }
        let wanted = self.folder.as_ref().and_then(Folder::watched).map(Path::to_path_buf);
        if self.watching == wanted {
            return;
        }

        self.watch = None;
        self.rescan_due = None;
        self.changing_since = None;
        self.watching = wanted.clone();
        let Some(dir) = wanted else {
            return;
        };

        let proxy = self.proxy.clone();
        let named = dir.clone();
        match Watch::start(&dir, move || {
            // The loop may be gone if the window closed mid-change; there is
            // nobody left to tell.
            let _ = proxy.send_event(Event::FolderChanged(named.clone()));
        }) {
            Ok(watch) => {
                self.watch = Some(watch);
                self.rescan_due = Some(Instant::now());
            }
            // A folder that cannot be listened to — some network shares — is
            // still a folder that can be walked; it just does not follow.
            Err(error) => eprintln!("nitid: {error:#}"),
        }
    }

    /// The folder said something changed: read it once it has gone quiet.
    fn folder_changed(&mut self, dir: &Path) {
        if self.watch.as_ref().map(Watch::dir) != Some(dir) {
            return;
        }
        let now = Instant::now();
        let first = *self.changing_since.get_or_insert(now);
        self.rescan_due = Some(rescan_at(first, now));
    }

    /// Read the folder again and answer what changed in it.
    ///
    /// Every answer is about what is on screen or what the arrow keys walk:
    /// the picture on screen written again is loaded afresh where it is
    /// framed, the picture on screen gone gives way to the next one the way a
    /// delete does, and an arrival is put up when the folder is followed and
    /// named in a toast when it is not.
    fn rescan_folder(&mut self) {
        self.rescan_due = None;
        self.changing_since = None;
        let Some(folder) = self.folder.as_mut() else {
            return;
        };
        let was_empty = folder.is_empty();
        let changes = match folder.rescan() {
            Ok(changes) => changes,
            Err(error) => {
                eprintln!("nitid: {error:#}");
                return;
            }
        };
        if changes.unsettled {
            self.rescan_due = Some(Instant::now() + FOLDER_RETRY);
        }
        if changes.is_quiet() {
            return;
        }

        // What the loader holds of a file that went or was written again is
        // a picture of something that is not on disk any more.
        for path in changes.removed.iter().chain(&changes.rewritten) {
            self.loader.forget(path);
        }

        let on_screen = self.shown.as_ref().filter(|shown| !shown.pasted).map(|shown| shown.path.clone());

        // Comparing against a file that has gone would be comparing against a
        // memory of it — the rule a delete in the viewer follows.
        if self
            .comparing
            .as_ref()
            .and_then(|comparison| comparison.pinned.path.as_ref())
            .is_some_and(|pinned| changes.removed.contains(pinned))
        {
            self.stop_comparing(Leave::Here);
        }

        if let (Some(renamed), Some(old)) = (&changes.renamed, &on_screen) {
            if let Some(shown) = self.shown.as_mut() {
                shown.path = renamed.clone();
            }
            if let Some(pinned) = self.comparing.as_mut().map(|comparison| &mut comparison.pinned)
                && pinned.path.as_ref() == Some(old)
            {
                pinned.name = name_of(renamed);
                pinned.path = Some(renamed.clone());
            }
            self.interface
                .toast(format!("{} is now called {}", name_of(old), name_of(renamed)), Instant::now());
        }

        let mut next: Option<PathBuf> = None;
        let Some(folder) = self.folder.as_ref() else {
            return;
        };
        if changes.current_gone {
            let gone = on_screen.as_deref().map(name_of).unwrap_or_default();
            match folder.current() {
                Some(current) => {
                    next = Some(current.to_path_buf());
                    self.interface.toast(format!("{gone} is gone"), Instant::now());
                }
                None => self
                    .interface
                    .toast(format!("{gone} is gone, and nothing is left in the folder"), Instant::now()),
            }
        } else if was_empty {
            // A folder emptied earlier has filled again: the window was still
            // showing a picture of a file that is not there.
            next = folder.current().map(Path::to_path_buf);
        } else if let Some(path) = on_screen.as_ref().filter(|path| changes.rewritten.contains(path)) {
            next = Some(path.clone());
            self.interface.toast(format!("{} changed on disk", name_of(path)), Instant::now());
        }

        let arrived: Vec<PathBuf> = changes.added.iter().filter(|path| folder.walks(path)).cloned().collect();
        if !arrived.is_empty() {
            if self.following {
                if self.busy() {
                    self.arrival_owed = true;
                } else if let Some(newest) = folder.newest_of(&arrived) {
                    // The picture itself is the message.
                    next = Some(newest.to_path_buf());
                }
            }
            if !self.following || self.arrival_owed {
                self.interface.toast(arrivals_message(&arrived, self.following), Instant::now());
            }
        }

        match next {
            Some(next) => {
                if let Some(folder) = self.folder.as_mut() {
                    folder.go_to(&next);
                }
                self.show(&next);
            }
            // Nothing new on screen, but the neighbours may have changed —
            // the next picture along may be one that just arrived.
            None => self.prefetch_neighbours(),
        }
        self.set_title();
        self.request_redraw();
    }

    /// A picture that arrived while following, held back by a box or a crop,
    /// goes up once they are out of the way.
    fn put_up_owed_arrival(&mut self) {
        if !self.arrival_owed || self.busy() {
            return;
        }
        self.arrival_owed = false;
        if self.following {
            self.go_to_newest();
        }
    }

    /// Offer a clean copy of the file on screen: put the box up, having read
    /// what the file is actually carrying.
    ///
    /// Read first, then offered. A box that said "strip metadata" before knowing
    /// whether there is any would be asking a person to authorise nothing, and a
    /// file with nothing to strip is told so rather than copied for no reason.
    fn begin_clean(&mut self) {
        let Some(path) = self.file_on_screen() else {
            return;
        };

        let Some(format) = self.format_on_screen() else {
            self.interface.toast("this file's kind is not known", Instant::now());
            self.request_redraw();
            return;
        };
        if !crate::scrub::supported(format) {
            self.interface.toast(
                format!("{} cannot be cleaned: {}", name_of(&path), crate::scrub::Refusal::Unsupported.reason()),
                Instant::now(),
            );
            self.request_redraw();
            return;
        }

        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.report(anyhow::Error::new(error).context(format!("reading {}", name_of(&path))));
                return;
            }
        };

        let found = match crate::scrub::survey(&bytes, format) {
            Ok(found) => found,
            Err(refusal) => {
                self.interface.toast(format!("{}: {}", name_of(&path), refusal.reason()), Instant::now());
                self.request_redraw();
                return;
            }
        };

        // The orientation the file carries, which is the one field that is both
        // metadata and load-bearing. `shown.orientation` is what the file says;
        // the turn on screen is not part of this, because a clean copy is about
        // the file rather than about how it is being looked at.
        let orientation = self.shown.as_ref().map(|shown| shown.orientation).unwrap_or_default();
        let turn = crate::jpeg_lossless::Turn::of(orientation);
        let bakeable =
            turn != crate::jpeg_lossless::Turn::None && format == crate::format::Format::Jpeg && matches!(crate::jpeg_lossless::turn(&bytes, turn), Ok(Ok(_)));

        if !found.anything(crate::scrub::Keep::Profile) && turn == crate::jpeg_lossless::Turn::None {
            self.interface.toast(format!("{} carries nothing to strip", name_of(&path)), Instant::now());
            self.request_redraw();
            return;
        }

        self.interface
            .begin_clean(&name_of(&path), found, orientation.words().map(str::to_string), bakeable);
        self.request_redraw();
    }

    /// Write the clean copy the box asked for.
    ///
    /// Beside the original, never over it. A scrub is not an edit of the
    /// photograph: it makes the version that goes to somebody else, and the one
    /// that stays is the one with the camera and the date in it. Overwriting
    /// would be a viewer deciding that the owner no longer wants their own
    /// metadata, which is not a decision a viewer gets to make.
    fn write_clean_copy(&mut self, keep: crate::scrub::Keep, bake_turn: bool) {
        let Some(path) = self.file_on_screen() else {
            return;
        };
        let Some(format) = self.format_on_screen() else {
            return;
        };

        let outcome = self.clean_copy(&path, format, keep, bake_turn);
        match outcome {
            Ok((name, note)) => {
                let message = match note {
                    Some(note) => format!("{name} — {note}"),
                    None => format!("{name} saved clean"),
                };
                self.interface.toast(message, Instant::now());
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Build the clean copy and put it beside the original.
    ///
    /// Returns the new file's name, and a note when something the box offered
    /// could not be done — a bake that the file's pixels would not take. The
    /// note is not an error: everything else was still done, and saying so is
    /// better than either failing the whole copy or staying quiet about it.
    fn clean_copy(
        &mut self,
        path: &Path,
        format: crate::format::Format,
        keep: crate::scrub::Keep,
        bake_turn: bool,
    ) -> anyhow::Result<(String, Option<String>)> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", name_of(path)))?;

        let orientation = self.shown.as_ref().map(|shown| shown.orientation).unwrap_or_default();
        let turn = crate::jpeg_lossless::Turn::of(orientation);

        // The turn goes in first, because baking it is what makes the
        // orientation tag safe to remove. Out of order, the tag would be gone
        // before the pixels were turned and the picture would be left sideways.
        let mut note = None;
        let mut carried = bytes;
        if bake_turn && turn != crate::jpeg_lossless::Turn::None {
            if format == crate::format::Format::Jpeg {
                match crate::jpeg_lossless::turn(&carried, turn) {
                    Ok(Ok(turned)) => carried = turned,
                    Ok(Err(refusal)) => note = Some(format!("the turn was kept as a tag: {}", refusal.reason())),
                    Err(error) => return Err(error),
                }
            } else {
                note = Some("the turn was kept as a tag: only a JPEG's pixels can be turned without re-compressing them".to_string());
            }
        }

        // The orientation survives the scrub when the pixels were not turned:
        // stripping it from a photograph that still needs it is the one way a
        // clean copy could make the picture wrong rather than anonymous.
        let keep_orientation = note.is_some() || !bake_turn;
        let cleaned = crate::scrub::scrub(&carried, format, keep).map_err(|refusal| anyhow::anyhow!("{}", refusal.reason()))?;
        let cleaned = if keep_orientation && turn != crate::jpeg_lossless::Turn::None {
            // Put the tag back, because the picture still needs it. Written into
            // the scrubbed file rather than kept out of the scrub, so there is
            // one rule about what a scrub removes and one exception applied
            // afterwards where it can be seen.
            restore_orientation(&cleaned, orientation)?
        } else {
            cleaned
        };

        let folder = path.parent().ok_or_else(|| anyhow::anyhow!("there is nowhere to put the copy"))?;
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "picture".to_string());
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().into_owned())
            .unwrap_or_else(|| "jpg".to_string());
        let destination = free_name_tagged(folder, &stem, "clean", &extension).ok_or_else(|| anyhow::anyhow!("there is nowhere to put the copy"))?;

        save_new(&destination, &cleaned)?;
        self.adopt(&destination);
        Ok((name_of(&destination), note))
    }

    /// Send the file on screen to the recycle bin and move on.
    ///
    /// The bin, never oblivion — see the `files` module. Nothing is asked
    /// first: the operation is undoable both from the bin and from Explorer's
    /// own undo, and a confirmation on every frame is what makes people stop
    /// culling in a viewer and go back to a file manager.
    fn recycle_current(&mut self) {
        let Some(path) = self.file_on_screen() else {
            return;
        };

        match crate::files::recycle(&path) {
            Ok(_) => {
                let name = name_of(&path);
                self.after_removal();
                self.interface.toast(format!("{name} → recycle bin"), Instant::now());
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Put the file on screen into the folder bound to a digit key.
    ///
    /// A move takes it out of this folder, so the viewer steps on the way a
    /// delete does; a copy leaves it where it is and the picture stays.
    fn sort_current(&mut self, digit: usize, copy: bool) {
        let Some(folder) = self.config.sorting.folder(digit).map(Path::to_path_buf) else {
            // Said rather than ignored: a key that does nothing silently is a
            // key the person presses again, harder.
            self.interface.toast(format!("no folder set for {digit}"), Instant::now());
            self.request_redraw();
            return;
        };
        let Some(path) = self.file_on_screen() else {
            return;
        };

        let name = name_of(&path);
        let destination = folder_name(&folder);
        let outcome = match copy {
            true => crate::files::copy_to(&path, &folder),
            false => crate::files::move_to(&path, &folder),
        };

        match outcome {
            Ok(crate::files::Outcome::Copied(copy)) => {
                // A sorting folder can be the folder being walked; then the
                // copy is one more picture in it.
                self.adopt(&copy);
                self.interface.toast(format!("{name} copied to {destination}"), Instant::now());
            }
            Ok(_) => {
                self.after_removal();
                self.interface.toast(format!("{name} → {destination}"), Instant::now());
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Hand the picture on screen to a program.
    ///
    /// `None` means the editor key `E`, which asks Windows for whatever edits
    /// this kind of file unless the settings name a program; a digit means one
    /// of the nine keys, which does nothing until it has been assigned.
    ///
    /// Nothing waits for the program to finish. It takes as long as a person
    /// takes; when it saves over the file, the folder watch sees the file
    /// written again and the picture on screen is loaded afresh (ADR 0034).
    fn open_in_program(&mut self, digit: Option<usize>) {
        let program = match program_for(&self.config.programs, digit) {
            Chosen::Named(program) => Some(program),
            Chosen::AskWindows => None,
            Chosen::Unset(digit) => {
                // Said rather than ignored, for the same reason the sorting
                // keys say it: a key that does nothing silently is a key the
                // person presses again, harder.
                self.interface.toast(format!("no program set for Alt+{digit}"), Instant::now());
                self.request_redraw();
                return;
            }
        };

        let Some(path) = self.file_on_screen() else {
            return;
        };
        let name = name_of(&path);

        let outcome = match &program {
            Some(program) => crate::editor::run(program, &path),
            // No program named: Windows knows which one edits this kind of
            // file, and that is the whole point of the key working before
            // anyone opens the settings.
            None => crate::editor::edit(&path),
        };

        match outcome {
            Ok(()) => {
                let opened_in = match &program {
                    Some(program) => name_of(program),
                    None => "its editor".into(),
                };
                self.interface.toast(format!("{name} → {opened_in}"), Instant::now());
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Open the name box on the file on screen.
    fn begin_rename(&mut self) {
        let Some(path) = self.file_on_screen() else {
            return;
        };
        self.interface.begin_rename(&name_of(&path));
        self.request_redraw();
    }

    /// Give the file on screen the name that was typed.
    fn rename_current(&mut self, name: String) {
        let Some(path) = self.file_on_screen() else {
            return;
        };

        match crate::files::rename(&path, &name) {
            Ok(crate::files::Outcome::At(renamed)) => {
                // The same picture under another name: the cursor stays on it
                // and nothing is reloaded — the pixels have not changed.
                if let Some(folder) = self.folder.as_mut() {
                    folder.rename_current(renamed.clone());
                }
                if let Some(shown) = self.shown.as_mut() {
                    shown.path = renamed.clone();
                }
                // Stepped onto itself, the pinned picture is the file just
                // renamed, and a tag naming the old name would name nothing.
                if let Some(pinned) = self.comparing.as_mut().map(|comparison| &mut comparison.pinned)
                    && pinned.path.as_ref() == Some(&path)
                {
                    pinned.name = name_of(&renamed);
                    pinned.path = Some(renamed.clone());
                }
                self.set_title();
                self.interface.toast(format!("renamed to {}", name_of(&renamed)), Instant::now());
            }
            Ok(_) => {}
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// Open the save box for the picture on screen.
    ///
    /// The box is opened rather than a file written straight away, because
    /// every choice it offers — the format, whether the colour is baked, what
    /// a JPEG costs in quality — changes what arrives at the other end, and a
    /// viewer that guessed them would be guessing on the user's behalf about a
    /// file they are about to send someone.
    fn begin_save_as(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };

        // A pasted picture has no name of its own, so the box opens on one
        // that says what it is rather than on an empty field.
        let name = if shown.pasted { "pasted.png".to_string() } else { name_of(&shown.path) };

        let profile = self.profile_on_screen();
        let hdr = crate::export::is_hdr(profile.as_ref());
        // A picture whose colour would move is the case baking exists for, and
        // the box starts with it on. Asked of the transform rather than of the
        // profile's name: what matters is whether the numbers change.
        let wide = profile
            .as_ref()
            .is_some_and(|profile| !crate::color::ColorTransform::new(profile, &moxcms::ColorProfile::new_srgb()).is_identity);

        self.interface.begin_save(&name, hdr, wide);
        self.request_redraw();
    }

    /// Ask the export module what the save box's current choice would cost,
    /// and hand the answer to the box.
    fn refresh_save_losses(&mut self) {
        let Some((target, bake, quality)) = self.interface.saving_request() else {
            return;
        };
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let orientation = shown.orientation.then(shown.turn);

        let image = if shown.pasted {
            self.pasted.clone()
        } else {
            let path = shown.path.clone();
            match self.loader.request(&path) {
                Request::Ready(image) => Some(image.image.clone()),
                Request::Pending => None,
            }
        };
        let Some(image) = image else {
            return;
        };

        let profile = self.profile_on_screen();
        let caveat = self.caveat_on_screen();
        let losses = crate::export::warnings(&crate::export::Request {
            image: &image,
            profile: profile.as_ref(),
            target,
            colour: if bake {
                crate::export::Colour::BakeToSrgb
            } else {
                crate::export::Colour::KeepProfile
            },
            quality,
            caveat: caveat.as_deref(),
            orientation,
            exif: None,
        });
        // The colour passport says the same thing at more length.
        let losses = losses
            .into_iter()
            .map(|line| {
                if Some(&line) == caveat.as_ref() {
                    format!("{line} See the colour passport (K).")
                } else {
                    line
                }
            })
            .collect();
        self.interface.set_save_losses(losses);
    }

    /// What the file on screen states about its colour that the viewer could
    /// not honour, if anything.
    ///
    /// Read from the loaded image rather than from the file again: it was
    /// worked out once, where the bytes were already in hand.
    fn caveat_on_screen(&mut self) -> Option<String> {
        let shown = self.shown.as_ref()?;
        if shown.pasted {
            return None;
        }
        let path = shown.path.clone();
        match self.loader.request(&path) {
            Request::Ready(image) => image.caveat.clone(),
            Request::Pending => None,
        }
    }

    /// The colour profile of the picture on screen, if it carries one.
    fn profile_on_screen(&mut self) -> Option<moxcms::ColorProfile> {
        let shown = self.shown.as_ref()?;
        if shown.pasted {
            // A pasted picture arrives as numbers with nothing said about
            // them — see ADR 0020.
            return None;
        }
        match self.loader.request(&shown.path) {
            Request::Ready(image) => image.profile.clone(),
            Request::Pending => None,
        }
    }

    /// Write the picture on screen as another file.
    fn save_as(&mut self, saved: crate::interface::Saved) {
        let crate::interface::Saved::As { name, target, bake, quality } = saved else {
            return;
        };

        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        let pasted = shown.pasted;
        let beside = shown.path.clone();
        let orientation = shown.orientation.then(shown.turn);

        let image = if pasted {
            self.pasted.clone()
        } else {
            match self.loader.request(&beside) {
                Request::Ready(image) => Some(image.image.clone()),
                Request::Pending => None,
            }
        };

        let Some(image) = image else {
            self.interface.toast("still opening", Instant::now());
            self.request_redraw();
            return;
        };

        let profile = self.profile_on_screen();
        let caveat = self.caveat_on_screen();
        let request = crate::export::Request {
            image: &image,
            profile: profile.as_ref(),
            target,
            colour: if bake {
                crate::export::Colour::BakeToSrgb
            } else {
                crate::export::Colour::KeepProfile
            },
            quality,
            caveat: caveat.as_deref(),
            // The way up it is on screen, turns included: the save is the
            // screen (ADR 0025), and the new file has no tag to turn it by.
            orientation,
            exif: None,
        };

        // Beside the file it came from, which is where a person looking at
        // that folder expects it to appear. A pasted picture has no file of
        // its own, so it goes beside the folder the viewer is walking.
        let beside = if pasted {
            self.folder.as_ref().and_then(Folder::current).map(Path::to_path_buf)
        } else {
            Some(beside)
        };
        let Some(folder) = beside.as_deref().and_then(|path| path.parent()).map(|parent| parent.to_path_buf()) else {
            self.interface.toast("nowhere to save it", Instant::now());
            self.request_redraw();
            return;
        };
        let path = folder.join(&name);

        // A save must not quietly replace something. The name came from a box
        // the user typed into, and a viewer that overwrote a neighbouring file
        // on a name collision would destroy a picture to write one.
        if path.exists() {
            self.interface.toast(format!("{name} is already there"), Instant::now());
            self.request_redraw();
            return;
        }

        match crate::export::save(&request, &path) {
            Ok(()) => {
                // One more picture in the folder being walked, joining it now
                // rather than being announced as an arrival a moment later.
                self.adopt(&path);
                self.interface.toast(format!("saved as {name}"), Instant::now());
            }
            Err(error) => self.report(error),
        }
        self.request_redraw();
    }

    /// The file the picture on screen came from, or `None` when there is not
    /// one to act on.
    ///
    /// A pasted picture has no file behind it, so there is nothing to delete,
    /// rename or sort — said in a message rather than ignored, because the key
    /// did nothing and the reason is not on screen.
    fn file_on_screen(&mut self) -> Option<PathBuf> {
        let shown = self.shown.as_ref()?;
        if shown.pasted {
            self.interface.toast("this picture is not a file", Instant::now());
            self.request_redraw();
            return None;
        }
        Some(shown.path.clone())
    }

    /// A file the viewer itself just wrote: into the listing now, so the
    /// folder watch does not announce it as somebody else's arrival.
    fn adopt(&mut self, path: &Path) {
        if let Some(folder) = self.folder.as_mut() {
            folder.adopt(path);
        }
    }

    /// What kind of file the picture on screen came from.
    fn format_on_screen(&self) -> Option<crate::format::Format> {
        self.shown.as_ref().and_then(|shown| shown.format)
    }

    /// Show something else, the file on screen having left the folder.
    ///
    /// The next picture, or — at the end of the folder — the one before it.
    /// With nothing left the window keeps what it is showing: a blank window
    /// is a worse answer than the last picture of a folder that is now empty,
    /// and the message already says what happened.
    fn after_removal(&mut self) {
        // The pinned picture was the file on screen too — stepped onto itself
        // — and it has just gone. Comparing against a file that is no longer
        // there would be comparing against a memory of it.
        if self
            .comparing
            .as_ref()
            .and_then(|comparison| comparison.pinned.path.as_ref())
            .is_some_and(|path| !path.exists())
        {
            self.stop_comparing(Leave::Here);
        }
        let next = self.folder.as_mut().and_then(|folder| folder.remove_current().map(Path::to_path_buf));
        match next {
            Some(path) => self.show(&path),
            None => {
                // The listing is empty, so stepping has nowhere to go. The
                // title still names the file that was there, which is now
                // wrong, so it is rewritten from what is left.
                self.set_title();
            }
        }
    }

    /// Report a failed file operation to the person, and to the terminal.
    ///
    /// The message says what went wrong rather than "failed": these operations
    /// fail for reasons a person can act on — a file open elsewhere, a
    /// read-only volume, a folder that cannot be made.
    fn report(&mut self, error: anyhow::Error) {
        eprintln!("nitid: {error:#}");
        // The outermost context, which is the sentence written for this
        // situation; the chain below it is for the terminal.
        self.interface.toast(format!("{error}"), Instant::now());
    }

    /// Put the picture on the clipboard.
    ///
    /// The file's own pixels, unconverted — see the clipboard module and
    /// ADR 0019. What is copied is the whole picture as the file holds it, not
    /// what is framed on screen: a zoomed-in view is a way of looking at the
    /// picture rather than a crop of it, and cropping by accident is worse
    /// than copying more than was wanted.
    fn copy_picture(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };

        let image = if shown.pasted {
            // A pasted picture has no file to go back to, so the pixels on
            // screen are the only copy there is.
            self.pasted.clone()
        } else {
            match self.loader.request(&shown.path) {
                Request::Ready(image) => Some(image.image.clone()),
                Request::Pending => None,
            }
        };

        let Some(image) = image else {
            self.interface.toast("still opening", Instant::now());
            self.request_redraw();
            return;
        };

        match crate::clipboard::set_dib(&crate::clipboard::to_dib(&image)) {
            Ok(()) => self.interface.toast("picture copied", Instant::now()),
            Err(error) => {
                eprintln!("nitid: {error:#}");
                self.interface.toast("could not reach the clipboard", Instant::now());
            }
        }
        self.request_redraw();
    }

    /// Hand the picture to another window.
    ///
    /// The gesture is Ctrl and a left drag (decision of the owner): the bare
    /// left drag is panning, and a viewer whose main gesture changed meaning
    /// with the zoom would be one nobody could pan with confidence.
    ///
    /// What travels is the file, and where there is no file, the picture —
    /// see `drag`. The pixels are the file's own, unconverted, which is the
    /// same promise `Ctrl+C` makes and the same one ADR 0019 records.
    ///
    /// This blocks until the drop: `DoDragDrop` runs its own message loop.
    /// The viewer is unresponsive for that stretch by the shell's design —
    /// every application that can be dragged from behaves this way.
    fn drag_out(&mut self, from: PhysicalPosition<f64>) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };

        let (which, _) = self.which_at((from.x as f32, from.y as f32));
        let pinned = self.comparing.as_ref().map(|comparison| &comparison.pinned).filter(|_| which == Which::Pinned);

        let (image, hdrop) = if let Some(pinned) = pinned {
            // Dragged from the pinned pane: that file, not the one the status
            // line names. Handing over the other picture would be the wrong
            // file with nothing on screen to say so.
            (
                pinned.pixels.as_ref().map(|pixels| pixels.image().clone()),
                pinned.path.as_deref().map(|path| crate::drag::to_hdrop(&[path])),
            )
        } else if shown.pasted {
            // Nothing on disk to hand over, so only the pixels travel. A
            // temporary file would be writing to disk unasked, which ADR 0020
            // says the viewer does not do.
            (self.pasted.clone(), None)
        } else {
            let image = match self.loader.request(&shown.path) {
                Request::Ready(image) => Some(image.image.clone()),
                Request::Pending => None,
            };
            (image, Some(crate::drag::to_hdrop(&[shown.path.as_path()])))
        };

        let Some(image) = image else {
            self.interface.toast("still opening", Instant::now());
            self.request_redraw();
            return;
        };

        let payload = crate::drag::Payload {
            hdrop,
            dib: crate::clipboard::to_dib(&image),
        };

        // The pointer is somewhere else by the time this returns and the
        // button is up, so whatever the press started is over.
        self.dragging = false;
        self.pressed_at = None;

        match crate::drag::start(payload) {
            Ok(true) => self.interface.toast("picture handed over", Instant::now()),
            // A drag that ended nowhere is not a failure worth reporting: the
            // user let go over the desktop, which is the ordinary way to
            // change your mind.
            Ok(false) => {}
            Err(error) => {
                eprintln!("nitid: {error:#}");
                self.interface.toast("could not hand the picture over", Instant::now());
            }
        }
        self.request_redraw();
    }

    /// Open the files of a completed drop, as one batch.
    ///
    /// Called once the event loop has delivered the whole drop: winit reports
    /// one event per file, and opening each as it arrived would rescan the
    /// folder once per file and land on the last one alone.
    fn open_dropped(&mut self) {
        let dropped = self.dropped.finish();
        if dropped.is_empty() {
            return;
        }
        self.open(&dropped);
    }

    /// Put the file's path on the clipboard, quoted for a terminal.
    fn copy_path(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            return;
        };
        if shown.pasted {
            // Nothing to copy: a pasted picture is not anywhere.
            self.interface.toast("this picture has no file", Instant::now());
            self.request_redraw();
            return;
        }

        let quoted = crate::clipboard::quote_for_shell(&shown.path.display().to_string());
        self.interface.context().copy_text(quoted.clone());
        self.interface.done("path copied", quoted, Instant::now());
        self.request_redraw();
    }

    /// Show whatever picture is on the clipboard.
    ///
    /// Nothing is written to disk: the picture is shown as itself, with no
    /// file behind it (owner's decision). A viewer that quietly saved a
    /// temporary file on every paste would be writing to disk without being
    /// asked and leaving the results behind.
    fn paste_picture(&mut self) {
        let bytes = match crate::clipboard::get_dib() {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                self.interface.toast("no picture on the clipboard", Instant::now());
                self.request_redraw();
                return;
            }
            Err(error) => {
                eprintln!("nitid: {error:#}");
                self.interface.toast("could not reach the clipboard", Instant::now());
                self.request_redraw();
                return;
            }
        };

        let Some(image) = crate::clipboard::from_dib(&bytes) else {
            self.interface.toast("the clipboard holds a bitmap nitid cannot read", Instant::now());
            self.request_redraw();
            return;
        };

        self.show_pasted(image);
    }

    /// Put a picture with no file behind it on screen.
    fn show_pasted(&mut self, image: crate::image_source::DecodedImage) {
        // The folder goes with a paste, and a show has nothing left to walk.
        self.stop_slideshow();
        self.close_start();
        let scale_factor = self.scale_factor();
        let area = self.picture_area();
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        // A clipboard bitmap says nothing about its colours, so it is passed
        // through untouched — the same rule an untagged file gets (ADR 0005).
        renderer.set_image(&image, None);

        let size = (image.width, image.height);
        let view = View::new(size, area, scale_factor);

        // The folder goes with the file: there is nothing beside a pasted
        // picture to step to, and leaving the old folder in place would let
        // an arrow key silently replace the paste with a neighbour of the
        // file that used to be open.
        self.folder = None;
        self.shown = Some(Shown {
            turn: Orientation::Normal,
            path: PathBuf::new(),
            orientation: Orientation::Normal,
            view,
            fidelity: Fidelity::Full,
            pasted: true,
            vector: None,
            rasterised_at: size,
            player: None,
            size,
            format: None,
            depth: image.depth,
            colour: "from the clipboard".to_string(),
            metadata: crate::metadata::Metadata::default(),
            // A pasted picture is not a file, so there is nothing that could
            // carry a mark and nowhere to write one.
            mark: crate::cull::Mark::Unmarked,
            file_size: None,
            histogram: None,
            counting: false,
            // Built after the picture is on screen, for the reason the
            // histogram is counted there: nothing goes between the file and
            // the first pixel.
            thumbnail: None,
        });
        self.pasted = Some(image);

        // The tools that read pixels look them up by path, which a pasted
        // picture has not got: whatever they were showing belongs to the file
        // that was open before.
        self.reading = None;
        self.count_if_wanted();
        self.map_if_needed();
        self.refresh();
    }

    /// Show or hide the eyedropper.
    fn toggle_picking(&mut self) {
        self.picking = !self.picking;
        if self.picking {
            self.take_reading();
        } else {
            self.reading = None;
        }
        self.request_redraw();
    }

    /// Read the pixel under the cursor, if the eyedropper is up.
    ///
    /// The pixels come from the loader's cache — the same ones the histogram
    /// counts — so pointing about a picture costs a lookup rather than a
    /// read-back from the GPU, which would stall the pipeline on every mouse
    /// move.
    fn take_reading(&mut self) {
        if !self.picking {
            return;
        }
        let (which, cursor) = self.under_pointer();
        if which == Which::Pinned {
            self.reading = self.read_pinned(cursor);
            return;
        }
        let Some(shown) = self.shown.as_ref() else {
            self.reading = None;
            return;
        };
        // A thumbnail stands in for the picture at a fraction of its size, so
        // its pixels are not the file's: the eyedropper waits for the real
        // image rather than reporting a colour off an approximation.
        if shown.fidelity != Fidelity::Full {
            self.reading = None;
            return;
        }

        let Some(at) = shown.view.pixel_under(cursor) else {
            // Off the picture: no reading rather than a stale one, or the
            // panel would keep reporting the last pixel that was under the
            // cursor as though it still were.
            self.reading = None;
            return;
        };

        let path = shown.path.clone();
        // What the file asks for, then what the user asked for on top of it —
        // the same composition the renderer draws with, so the pixel named is
        // the pixel shown.
        let orientation = shown.orientation.then(shown.turn);
        let pasted = shown.pasted;

        // A pasted picture has no file behind it, so its pixels come from the
        // application's own copy and pass through untagged.
        let (pixels, transform) = if pasted {
            let Some(pixels) = self.pasted.clone() else {
                self.reading = None;
                return;
            };
            (pixels, ColorTransform::identity())
        } else {
            let Request::Ready(image) = self.loader.request(&path) else {
                self.reading = None;
                return;
            };
            let transform = ColorTransform::for_image(image.profile.as_ref(), &self.primaries());
            (image.image.clone(), transform)
        };
        self.reading = crate::eyedropper::read(&pixels, orientation, &transform, at);
    }

    /// Read the pinned picture at a place in its pane.
    ///
    /// The eyedropper reads whichever picture it is over: two variants of a
    /// cover are compared by their colours as often as by their shapes, and
    /// a reading that always named the right-hand picture would name the
    /// wrong one half the time with nothing to say so.
    fn read_pinned(&self, cursor: (f32, f32)) -> Option<crate::eyedropper::Reading> {
        let shown = self.shown.as_ref()?;
        let pinned = &self.comparing.as_ref()?.pinned;
        // A thumbnail standing in is not the file's pixels, for the reason
        // the picture on screen waits for its own.
        let pixels = pinned.pixels.as_ref()?;
        let at = shown.view.matched(pinned.size).pixel_under(cursor)?;
        let transform = ColorTransform::for_image(pixels.profile(), &self.primaries());
        crate::eyedropper::read(pixels.image(), pinned.orientation(), &transform, at)
    }

    /// Put the colour under the cursor on the clipboard.
    ///
    /// The file's value, not the display's, for the reason the module states:
    /// it is a fact about the picture rather than about this monitor.
    fn copy_reading(&mut self) {
        let Some(reading) = self.reading else {
            return;
        };
        let copied = reading.copied(self.config.tools.units, self.config.tools.copies);
        self.interface.context().copy_text(copied.clone());
        self.interface.toast(format!("{copied} copied"), Instant::now());
        self.request_redraw();
    }

    /// Hold the loupe: 100% under the cursor, until the key comes back up.
    ///
    /// The cursor is where the eye already is, which is what makes this
    /// cheaper than zooming: no pan to the place, no pan back.
    fn hold_loupe(&mut self) {
        let (_, cursor) = self.under_pointer();
        if let Some(shown) = self.shown.as_mut() {
            if shown.view.loupe_held() {
                return;
            }
            shown.view.hold_loupe(cursor);
            self.refresh();
        }
    }

    /// Give the framing back.
    ///
    /// Called on the key's release, and again whenever the window loses focus:
    /// a key let go while another window is in front sends its release there,
    /// and without this the picture would stay at 100% with nothing holding
    /// it — a mode entered by accident and with no key to leave by.
    fn release_loupe(&mut self) {
        let held = self.shown.as_ref().is_some_and(|shown| shown.view.loupe_held());
        if !held {
            return;
        }
        if let Some(shown) = self.shown.as_mut() {
            shown.view.release_loupe();
        }
        self.refresh();
    }

    fn zoom(&mut self, notches: f32) {
        // Keyboard zoom has no cursor to anchor to, so it uses the centre —
        // of the pane, while two pictures share the window.
        let (width, height) = self.picture_area();
        let centre = (width as f32 / 2.0, height as f32 / 2.0);

        if let Some(shown) = self.shown.as_mut() {
            shown.view.zoom_at(notches, centre);
            self.refresh();
        }
    }

    /// Turn the picture on screen a quarter turn.
    ///
    /// The view is reframed afterwards because a turned image has swapped its
    /// width and height: a landscape photograph fitted to the window is a
    /// portrait one that no longer fits.
    fn turn(&mut self, clockwise: bool) {
        if self.renderer.is_none() {
            return;
        }
        let window = self.picture_area();
        let scale_factor = self.scale_factor();
        let Some(shown) = self.shown.as_mut() else {
            return;
        };

        let before = shown.turn;
        shown.turn = shown.turn.turned(clockwise);
        // The map is drawn in the picture's oriented shape, so a turn makes
        // the one in hand the wrong way round.
        shown.thumbnail = None;

        if let Some(turned) = size_after_turn(shown.size, before, shown.turn) {
            shown.size = turned;
            shown.view = View::new(turned, window, scale_factor);
        }
        self.map_if_needed();
        self.refresh();
    }

    /// Mirror the picture on screen.
    ///
    /// Unlike a turn, this never exchanges width and height, so the framing
    /// the person set still fits and is deliberately left alone: a mirror that
    /// also refitted the view would move the picture under their eyes for no
    /// reason they asked for.
    fn flip(&mut self, horizontal: bool) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        shown.turn = shown.turn.flipped(horizontal);
        // The map is drawn in the picture's oriented shape, so mirroring makes
        // the one in hand the wrong way round - the same reason a turn drops it.
        shown.thumbnail = None;
        self.map_if_needed();
        self.refresh();
    }

    fn reframe(&mut self, how: Reframe) {
        if let Some(shown) = self.shown.as_mut() {
            match how {
                Reframe::Fit => shown.view.fit(),
                Reframe::Actual => shown.view.set_actual(),
                Reframe::Toggle => shown.view.toggle_fit_actual(),
            }
            self.refresh();
        }
    }

    /// Follow the display the main window is on: reconfigure the swapchain if
    /// its dynamic range has changed, and convert for its profile if the
    /// window is on another display — or, when `asked_again`, if Windows has
    /// assigned this one another profile since. True when anything changed.
    ///
    /// Asking about HDR costs about 140 microseconds — small next to a decode
    /// and far too much for a frame that would otherwise be free, which is
    /// why it happens on the events that can precede a change rather than on
    /// every redraw. The profile is asked only when the window has crossed to
    /// another display, or has come back to the front. The viewer's idle loop
    /// stays asleep either way.
    fn follow_display(&mut self, asked_again: bool) -> bool {
        let before = self.primaries();
        let surface = self.renderer.as_mut().is_some_and(|renderer| renderer.follow_display(Screen::Main));
        if surface {
            // The interface is composited by a pipeline built against the
            // format it writes, and encoded by a rule that depends on the
            // surface. Both have just changed, so both are redone — the same
            // reason the image pipeline is rebuilt next door.
            if let (Some(overlay), Some(renderer)) = (self.overlay.as_mut(), self.renderer.as_ref()) {
                renderer.follow_interface(overlay);
            }
        }
        let profile = self.follow_display_profile(asked_again);
        if !Arc::ptr_eq(&before, &self.primaries()) {
            self.colours_moved();
        }
        surface || profile
    }

    /// Hand the renderer the profile of the display the main window is on, if
    /// that may have changed. True when it did.
    fn follow_display_profile(&mut self, asked_again: bool) -> bool {
        let Some(window) = self.window.as_ref() else {
            return false;
        };
        let monitor = window.current_monitor();
        if !asked_again && monitor == self.on_display {
            return false;
        }
        let display = self.displays.of(monitor.as_ref().and_then(MonitorHandle::name).as_deref());
        self.on_display = monitor;
        self.renderer.as_mut().is_some_and(|renderer| renderer.set_display(Screen::Main, display))
    }

    /// What the main screen's light is converted into: its display's profile,
    /// or scRGB while Windows carries it onto the panel. The renderer's answer, so what is worked
    /// out here — the minimap, the eyedropper, the passport, the start
    /// screen's tiles — is in the colours the screen shows.
    fn primaries(&self) -> Arc<ColorProfile> {
        self.renderer
            .as_ref()
            .and_then(|renderer| renderer.primaries(Screen::Main))
            .unwrap_or_else(color::assumed_srgb)
    }

    /// What becomes of the main screen's light: standard range, high, or
    /// standard with Windows managing the colour.
    fn range(&self) -> Range {
        self.renderer.as_ref().map(|renderer| renderer.range(Screen::Main)).unwrap_or_default()
    }

    /// The main screen is converted into other primaries than a moment ago:
    /// the window crossed to another display, the display was given another
    /// profile, or HDR was switched. The picture follows on the next frame by
    /// itself; what was worked out here in display colours is worked out
    /// again.
    fn colours_moved(&mut self) {
        let primaries = self.primaries();
        startup::milestone(&format!("display colour: {}", color::name_of(&primaries)));

        // The status line's word for the colour: "matches the display" may
        // not, on this one.
        if let Some(shown) = self.shown.as_ref().filter(|shown| !shown.pasted)
            && let Request::Ready(image) = self.loader.request(&shown.path)
        {
            let colour = describe_colour(image.profile.as_ref(), &ColorTransform::for_image(image.profile.as_ref(), &primaries));
            if let Some(shown) = self.shown.as_mut() {
                shown.colour = colour;
            }
        }
        // The minimap is painted in display colours, and so is the reading.
        if let Some(shown) = self.shown.as_mut() {
            shown.thumbnail = None;
        }
        self.map_if_needed();
        self.take_reading();
        // And the start screen's tiles: made again, each replacing its old
        // picture as it arrives rather than leaving a hole in the meantime.
        self.pictured.clear();
        if let Some(start) = self.start.as_ref() {
            let paths: Vec<PathBuf> = start.tiles.iter().map(|tile| tile.path.clone()).collect();
            if !paths.is_empty() {
                self.pictures.make(paths, &primaries);
            }
            self.start_version += 1;
        }
        self.request_redraw();
    }

    /// Check on the display when the HDR surface is up and the check is due.
    ///
    /// Turning HDR *off* in Windows announces itself to nothing: measured with
    /// the viewer open, it produced no winit event and no `WM_DISPLAYCHANGE`,
    /// while turning it *on* arrives as `Focused(true)`. Asking is the only
    /// way to notice, and a viewer writing extended-range light into a surface
    /// the compositor has gone back to treating as standard range shows the
    /// wrong picture until something else wakes it.
    ///
    /// So the poll is narrow: only while nitid is itself on an HDR surface —
    /// the state that can go stale — and only once a second, for the 140 µs
    /// the query costs. On a standard-range surface, which is where an SDR
    /// display leaves it, nothing here runs and the loop sleeps as before.
    fn watch_the_display(&mut self) {
        let watching = self.renderer.as_ref().is_some_and(|renderer| renderer.is_extended(Screen::Main));
        let now = Instant::now();
        if !display_check_due(watching, self.display_checked_at, now) {
            return;
        }

        self.display_checked_at = Some(now);
        if self.follow_display(false) {
            self.request_redraw();
        }
    }

    /// The same watch, for the other display: it can be switched out of HDR
    /// as silently as this one.
    fn watch_the_other_display(&mut self) {
        let watching = self.renderer.as_ref().is_some_and(|renderer| renderer.is_extended(Screen::Second));
        let now = Instant::now();
        let Some(presentation) = self.presentation.as_mut() else {
            return;
        };
        if !display_check_due(watching, presentation.checked_at, now) {
            return;
        }
        presentation.checked_at = Some(now);
        if self.renderer.as_mut().is_some_and(|renderer| renderer.follow_display(Screen::Second)) {
            self.forget_presentation_frame();
        }
    }

    /// How long the loop may sleep with nothing else pending.
    ///
    /// `Wait` — indefinitely — unless the display is being watched, in which
    /// case the next check bounds it.
    fn idle_until(&self) -> ControlFlow {
        let watching = self.renderer.as_ref().is_some_and(|renderer| renderer.is_extended(Screen::Main));
        let display = display_watch_deadline(watching, self.display_checked_at, Instant::now());
        let other = self.presentation.as_ref().and_then(|presentation| {
            let watching = self.renderer.as_ref().is_some_and(|renderer| renderer.is_extended(Screen::Second));
            display_watch_deadline(watching, presentation.checked_at, Instant::now())
        });
        // A fading toast has to be drawn to be seen, so it is the one thing
        // the interface asks the loop to wake for — and only while one is up.
        // With no toast and no HDR watch this is still `Wait`, which is the
        // promise a still picture rests on.
        match soonest(soonest(display, other), self.toast_deadline) {
            Some(due) => ControlFlow::WaitUntil(due),
            None => ControlFlow::Wait,
        }
    }

    fn toggle_fullscreen(&self) {
        let Some(window) = &self.window else {
            return;
        };
        let next = match window.fullscreen() {
            Some(_) => None,
            None => Some(winit::window::Fullscreen::Borderless(None)),
        };
        window.set_fullscreen(next);
    }

    /// What the status line should say about what is on screen.
    fn status(&self) -> Status {
        let name = match self.shown.as_ref().is_some_and(|shown| shown.pasted) {
            true => "clipboard".to_string(),
            false => self
                .folder
                .as_ref()
                .and_then(Folder::current)
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string(),
        };

        let position = self
            .folder
            .as_ref()
            .filter(|folder| folder.len() > 1)
            .map(|folder| (folder.position() + 1, folder.len()));

        Status {
            name,
            position,
            order: self.folder.as_ref().and_then(Folder::order),
            filed: self.shown.as_ref().is_some_and(|shown| !shown.pasted),
            size: self.shown.as_ref().map(|shown| shown.size),
            format: self.shown.as_ref().and_then(|shown| shown.format),
            depth: self.shown.as_ref().map(|shown| shown.depth),
            colour: self.shown.as_ref().map(|shown| shown.colour.clone()),
            scale: self.shown.as_ref().map_or(1.0, |shown| shown.view.scale()),
            fit: self.shown.as_ref().map_or(FitMode::Fit, |shown| shown.view.mode()),
            frame: self.shown.as_ref().and_then(|shown| shown.player.as_ref()).map(|player| {
                let (frame, count) = player.position();
                (frame, count, player.paused())
            }),
            hdr: self.range() == Range::High,
            locked: self.zoom_locked,
            backdrop: self.renderer.as_ref().and_then(|renderer| renderer.backdrop().name()),
            metadata: self.shown.as_ref().map(|shown| shown.metadata.clone()).unwrap_or_default(),
            path: self.shown.as_ref().map(|shown| shown.path.clone()),
            file_size: self.shown.as_ref().and_then(|shown| shown.file_size),
            histogram: self.shown.as_ref().and_then(|shown| shown.histogram.clone()),
            clipping: self.renderer.as_ref().is_some_and(Renderer::zebra),
            picking: self.picking,
            reading: self.reading,
            passport: self.passport(),
            hovering: self.hovering,
            thumbnail: self.shown.as_ref().and_then(|shown| shown.thumbnail.clone()),
            // What the window is showing, for the frame drawn on the map. A
            // picture with nothing open is wholly visible, which is what stops
            // the minimap from appearing over an empty window.
            crop: self.crop_view(),
            visible: self.shown.as_ref().map_or((0.0, 0.0, 1.0, 1.0), |shown| shown.view.visible_fraction()),
            mark: self.shown.as_ref().map(|shown| shown.mark).unwrap_or_default(),
            marked: self.folder.as_ref().is_some_and(Folder::marked_only),
            pattern: self.folder.as_ref().and_then(Folder::pattern).map(|pattern| pattern.text().to_string()),
            following: self.following,
            compared: self.compared(),
            slideshow: self.slideshow.as_ref().map(|show| crate::interface::Showing {
                shuffled: show.order.shuffled(),
                paused: show.clock.paused(),
                interval: self.config.slideshow.interval,
            }),
            presenting: self.presentation.is_some(),
            recent: self.start.as_ref().map(|start| crate::interface::Recents {
                tiles: start.tiles.clone(),
                selected: start.selected,
                version: self.start_version,
                hotkey: self.hotkey.as_ref().and(self.config.behaviour.hotkey).map(|hotkey| hotkey.to_string()),
            }),
        }
    }

    /// What the interface says about a comparison: where the panes are, which
    /// picture a blink is showing, and how the two differ.
    fn compared(&self) -> Option<crate::interface::Compared> {
        let comparison = self.comparing.as_ref()?;
        let shown = self.shown.as_ref()?;
        let scale = self.scale_factor().max(0.01);
        let window = self.window_size();
        let to_points = |(left, top, width, height): (u32, u32, u32, u32)| {
            egui::Rect::from_min_size(
                egui::pos2(left as f32 / scale, top as f32 / scale),
                egui::vec2(width as f32 / scale, height as f32 / scale),
            )
        };
        let (split, panes) = match self.pane_rects() {
            Some((split, [pinned, current])) => (Some(split), [to_points(pinned), to_points(current)]),
            None => (None, [to_points(self.compared_area(window, comparison.layout)); 2]),
        };

        let pinned = &comparison.pinned;
        let table = compare::differences(
            &compare::Side {
                size: Some(pinned.size),
                format: pinned.format,
                file_size: pinned.file_size,
                shot: &pinned.metadata.shot,
            },
            &compare::Side {
                size: Some(shown.size),
                format: shown.format,
                file_size: shown.file_size,
                shot: &shown.metadata.shot,
            },
        );

        Some(crate::interface::Compared {
            layout: comparison.layout,
            panes,
            // Only a blink has one picture up; side by side the clock is not
            // read, or every half second would look like a change.
            showing: match comparison.layout {
                Layout::Blink => comparison.showing(Instant::now()),
                Layout::Side => Which::Current,
            },
            pinned_name: pinned.name.clone(),
            pinned_mark: pinned.mark,
            pinned_size: pinned.size,
            pinned_file_size: pinned.file_size,
            arrangement: self.config.behaviour.split,
            split: split.unwrap_or(compare::Split::Across),
            ratio: comparison.ratio,
            table,
        })
    }

    /// Lay out an interface frame, but only if it would look different.
    ///
    /// This is what keeps the interface from spending the idle promise: the
    /// loop already wakes for real input, and an unchanged status is not laid
    /// out at all, let alone drawn.
    fn lay_out_interface(&mut self) -> Option<Action> {
        // Everything read from `self` is gathered before the window and the
        // input state are borrowed, because both of those borrows outlive the
        // reads and the compiler is right to say so.
        // Nothing is laid out until a picture has been on screen once: the
        // first frame belongs to the photograph.
        // The start screen is the exception: it is the first frame when
        // there is no photograph to come before it.
        if !self.shown_once && self.start.is_none() {
            return None;
        }

        let status = self.status();
        let now = Instant::now();
        // A toast fades, so while one is up every frame differs from the last.
        self.toast_deadline = self.interface.tick(now);
        let fading = self.toast_deadline.is_some();
        if !worth_laying_out(self.interface.changed(&status), fading, self.wants_frame, self.painted.is_some()) {
            return None;
        }
        self.wants_frame = false;
        // Side by side the bar stays: the pictures are laid out under it, and
        // the choice of split is on it.
        let side = self.comparing.as_ref().is_some_and(|comparison| comparison.layout == Layout::Side);
        self.interface.hold_toolbar(side);

        let window = self.window.clone()?;
        let input = self.input.as_mut()?;

        let raw = input.take_egui_input(&window);
        let (output, action, edited) = self.interface.layout(raw, &status, &mut self.config, now);
        // egui says for itself when the frame it just laid out is not the
        // finished one — a window it has only measured asks to be laid out
        // again so it can be placed. Asked here rather than counted by the
        // caller: only egui knows how many frames a thing it is showing still
        // owes, and a fixed number guessed on this side is the defect this
        // replaces (one frame was granted where two were due).
        //
        // This does not spin. Measured on a still viewer: two immediate asks
        // and then silence for as long as nothing happens, with a toast up or
        // without one.
        let unfinished = output.viewport_output.values().any(|viewport| viewport.repaint_delay.is_zero());
        // And when a frame is due later: a hint comes up once the pointer has
        // rested for half a second, which is half a second in which nothing
        // happens and nothing would wake the loop. Up to v0.49 nobody asked,
        // and a hint appeared only when the hand trembled.
        let later = output.viewport_output.values().map(|viewport| viewport.repaint_delay).min();
        self.interface_due = later.filter(|delay| !delay.is_zero() && *delay < LONGEST_WAIT).map(|delay| now + delay);
        input.handle_platform_output(&window, output.platform_output);

        // Worth a milestone of its own: this is where the interface could
        // start costing the startup promise, and it is measured at about ten
        // milliseconds rather than left to be assumed.
        crate::startup::milestone("interface laid out");
        self.painted = Some(PaintedFrame {
            jobs: self.interface.context().tessellate(output.shapes, output.pixels_per_point),
            textures: output.textures_delta,
            pixels_per_point: output.pixels_per_point,
        });

        // After the frame is tessellated, because putting a setting into
        // effect touches the renderer and the interface, and both are
        // borrowed above.
        if edited {
            self.settings_changed();
        }
        if self.interface.take_wallpaper_stop() {
            self.ask_wallpaper(crate::wallpaper::Request::Stop);
        }
        // A name the box committed during that layout, for the same reason
        // and in the same place: renaming touches the folder and the
        // interface, both of which are borrowed above.
        if let Some((asking, typed)) = self.interface.take_typed() {
            match asking {
                crate::interface::Asking::Name => self.rename_current(typed),
                crate::interface::Asking::Pattern => self.apply_pattern(&typed),
            }
        }
        // A save the box committed during that layout, collected here for the
        // reason the rename is: writing the file touches the folder and the
        // interface, both borrowed above.
        if let Some(saved) = self.interface.take_save() {
            self.save_as(saved);
        }
        // What the crop bar asked for, collected here for the same reason:
        // taking a crop writes a file and touches the interface, both of
        // which are borrowed above.
        if let Some(action) = self.interface.take_crop() {
            self.act_on_crop(action);
        }
        // And what the clean-copy box committed, collected here for the same
        // reason: it writes a file beside the original.
        if let Some(crate::interface::Cleaned::Copy { keep, bake_turn }) = self.interface.take_clean() {
            self.write_clean_copy(keep, bake_turn);
        }
        // And what the start screen asked for: opening a tile shows a
        // picture, which touches everything borrowed above.
        if let Some(asked) = self.interface.take_recent() {
            self.act_on_start(asked);
        }
        // What a menu asked for, and the settings' button for updates.
        if let Some(request) = self.interface.take_request() {
            self.act_on_request(request);
        }
        if self.interface.take_check_updates() {
            self.check_updates();
        }
        // What the choice in the box would cost, refreshed while it is up: the
        // format can be changed in it, and a warning about the format chosen a
        // moment ago is worse than none.
        self.refresh_save_losses();
        // Something inside the layout changed what the next frame shows —
        // the dialog's close button, which is pressed in the frame that still
        // draws the dialog.
        if self.interface.take_owed_frame() || unfinished {
            self.wants_frame = true;
            self.request_redraw();
        }
        action
    }

    /// Do what a line of a menu asked for: what its key would have done.
    fn act_on_request(&mut self, request: MenuRequest) {
        match request {
            MenuRequest::Sort(order) => self.sort(order),
            MenuRequest::Edit => self.open_in_program(None),
            MenuRequest::Program(digit) => self.open_in_program(Some(digit)),
            MenuRequest::ChooseProgram => self.ask_the_shell(crate::editor::choose),
            MenuRequest::ShowInExplorer => self.ask_the_shell(crate::editor::reveal),
            MenuRequest::CopyPicture => self.copy_picture(),
            MenuRequest::CopyPath => self.copy_path(),
            MenuRequest::Wallpaper => self.wallpaper_picture(),
            MenuRequest::Delete => self.recycle_current(),
            MenuRequest::Arrange(arrangement) => {
                self.config.behaviour.split = arrangement;
                self.config.save();
                self.divide(0.5);
            }
            MenuRequest::Divide(ratio) => self.divide(ratio),
        }
    }

    /// A screen reader came, asked for something, or went.
    fn accessibility(&mut self, event: egui_winit::accesskit_winit::Event) {
        use egui_winit::accesskit_winit::WindowEvent as Asked;
        match event.window_event {
            Asked::InitialTreeRequested => self.interface.context().enable_accesskit(),
            Asked::ActionRequested(request) => {
                if let Some(input) = self.input.as_mut() {
                    input.on_accesskit_action_request(request);
                }
            }
            Asked::AccessibilityDeactivated => self.interface.context().disable_accesskit(),
        }
        self.wants_frame = true;
        self.request_redraw();
    }

    /// Put the line between two compared pictures somewhere, and frame both
    /// for the room they have now.
    fn divide(&mut self, ratio: f32) {
        if let Some(comparison) = self.comparing.as_mut() {
            comparison.ratio = ratio;
        }
        self.fit_to_area();
        self.refresh();
    }

    /// Hand the file on screen to something of Windows' that takes its time:
    /// on a thread of its own, so that the window is not frozen behind it.
    fn ask_the_shell(&mut self, ask: fn(&Path) -> anyhow::Result<()>) {
        let Some(path) = self.file_on_screen() else {
            return;
        };
        let proxy = self.proxy.clone();
        let asked = std::thread::Builder::new().name("shell".into()).spawn(move || {
            if let Err(error) = ask(&path) {
                let _ = proxy.send_event(Event::Unanswered(format!("{error:#}")));
            }
        });
        if let Err(error) = asked {
            self.report(anyhow::Error::new(error));
        }
    }

    /// Walk the folder in another order, and every folder opened after it. The
    /// picture on screen stays; what changes is what is next to it.
    fn sort(&mut self, order: Order) {
        self.config.behaviour.order = order;
        self.config.save();
        if let Some(folder) = self.folder.as_mut() {
            folder.reorder(order);
        }
        self.interface
            .toast(format!("sorted by {}, {}", order.key.label().to_lowercase(), order.first()), Instant::now());
        self.set_title();
        self.prefetch_neighbours();
        self.request_redraw();
    }

    /// `A`: the next order. `Shift+A`: the same one, the other way round.
    ///
    /// A selection goes the way it was handed over until it is asked to sort,
    /// so the first press of either gives it the order every folder has.
    fn step_order(&mut self, turn: bool) {
        let Some(folder) = self.folder.as_ref() else {
            return;
        };
        let order = match folder.order() {
            None => self.config.behaviour.order,
            Some(order) if turn => order.reversed(),
            Some(order) => order.next(),
        };
        self.sort(order);
    }

    /// Ask GitHub about a newer release now, because the button was pressed.
    fn check_updates(&mut self) {
        #[cfg(windows)]
        {
            self.interface.set_update_status(Some("Asking GitHub…".to_string()));
            let proxy = self.proxy.clone();
            crate::update::check(move |said| {
                let _ = proxy.send_event(Event::Updates(said));
            });
        }
        self.wants_frame = true;
        self.request_redraw();
    }

    /// Open the menu of the picture under the pointer.
    fn open_context_menu(&mut self) {
        if self.shown.is_none() || self.interface.waited_for() {
            return;
        }
        let scale = self.scale_factor();
        let (x, y) = self.cursor_position();
        self.interface.open_context_menu((x / scale, y / scale));
        self.wants_frame = true;
        self.request_redraw();
    }

    /// Do what a toolbar button asked for.
    ///
    /// The button does not do anything of its own: it names the key it stands
    /// for and the key handler does the rest. A second implementation here
    /// would be a place for the toolbar and the keyboard to drift apart, and
    /// the drift would be invisible — both would work, differently.
    fn act(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        let press = key_for(action);
        // Asked here, where a key stands for a button, and not in
        // `handle_key`, which the keyboard reaches with every key there is:
        // a bare Shift arrives as a key of its own on the way to `Shift+R`,
        // and asserting there ended a debug build on the first capital.
        debug_assert!(
            answered(&press),
            "the toolbar's {action:?} asks for {press:?}, which the viewer does not answer — the button would do nothing",
        );
        match &press {
            Press::Bare(key) => self.handle_key(key, event_loop),
            Press::Ctrl(key) => self.handle_chord(key),
        }
        // A button press changes what is on screen, and the frame it was
        // pressed in was laid out before it happened.
        //
        // **A window needs two frames, and this is the route that has to ask
        // for the second one.** egui has no size for a window it has just
        // been told to show: the frame that introduces it measures it, and
        // the next one places it. A keypress earns that second layout by
        // itself — the event is input, and input is what `worth_laying_out`
        // lets through — but a click on the toolbar is answered *inside* a
        // layout, so nothing follows it until something else wakes the loop.
        //
        // Reported from a hands-on run: open the viewer, click the gear, and
        // the settings never appear; move the pointer and they do, and behave
        // for the rest of the session, because egui knows the size by then.
        // The same for the key sheet, the histogram and the eyedropper —
        // every button that opens something, which is why this is here rather
        // than in the handlers that happened to remember it.
        //
        // This asks for the *next* frame only. A window needs two, and the
        // second is asked for by `lay_out_interface`, which can see egui's own
        // answer to "are you finished": granting a fixed number here is what
        // shipped broken in v0.27.1, where one was granted and two were due.
        self.wants_frame = true;
        self.request_redraw();
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(action) = self.lay_out_interface() {
            self.act(action, event_loop);
        }

        // Worked out before the renderer is borrowed, because both ask
        // `self` about the window.
        let now = Instant::now();
        // What a blink shows this frame, noted so a wake-up that finds the
        // same picture still due does not draw it again.
        if let Some(comparison) = self.comparing.as_mut() {
            comparison.drawn = Some(comparison.showing(now));
        }
        // What goes where. With no image open there are no panes and the pass
        // still clears to the background, so the window is never a hole
        // showing whatever was behind it. The orientation is what the file
        // asks for, then what the user asked for on top of it.
        // The start screen has the window: the picture behind it, if there
        // is one, is not drawn under it.
        let planned = match self.start {
            Some(_) => Vec::new(),
            None => self.plan(self.window_size(), self.scale_factor(), now, false),
        };
        let starting = self.start.as_ref().map(|start| start.tiles.len());

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let panes: Vec<Pane<'_>> = planned.iter().map(Planned::pane).collect();
        let carries_image = !panes.is_empty();

        // The interface's place on the GPU is built here, the first time
        // there is something to draw into it, and never on the path to a
        // photograph with no chrome over it.
        if self.painted.is_some() && self.overlay.is_none() {
            self.overlay = Some(renderer.interface());
            startup::milestone("interface ready");
        }

        let drew_interface = self.painted.is_some();
        let interface = match (self.overlay.as_mut(), self.painted.as_ref()) {
            (Some(layer), Some(frame)) => Some(Painted {
                layer,
                jobs: &frame.jobs,
                textures: &frame.textures,
                pixels_per_point: frame.pixels_per_point,
            }),
            _ => None,
        };

        if let Err(error) = renderer.render(Screen::Main, &panes, interface) {
            self.failure = Some(error);
            event_loop.exit();
            return;
        }

        // The deltas have been applied to the GPU; egui insists they are
        // acknowledged rather than dropped, and a frame that is drawn again
        // must not apply them twice.
        if let Some(frame) = self.painted.as_mut() {
            frame.textures.clear();
        }

        // A frame carrying both the picture and the chrome is what the gate
        // waits for when it is checking the order of the two.
        if drew_interface && let Some(tiles) = starting {
            startup::milestone(&format!("start screen drawn (tiles: {tiles})"));
        }
        if drew_interface && (carries_image || starting.is_some()) && startup::exit_after_interface() {
            startup::interface_drawn();
            event_loop.exit();
        }

        // The frame is on screen now, and it has a picture in it. An empty
        // window reaching the screen is not what the promise is about.
        if carries_image {
            startup::first_pixels();
            if startup::exit_after_first_frame() {
                event_loop.exit();
            } else {
                // There is a picture to look at; whatever this costs, it costs
                // nobody a wait.
                #[cfg(windows)]
                crate::resident::bring_back();
            }
            // The idle gate: sit with the picture up for a while and quit, so
            // the layouts made in that window can be counted. Armed once —
            // the deadline is what the loop checks from then on.
            if let Some(window) = startup::idle_for()
                && self.idle_deadline.is_none()
            {
                self.idle_deadline = Some(Instant::now() + window);
            }
            // The picture is up, so the interface may have its turn — on the
            // next frame, which this asks for.
            //
            // Removing the request measured as harmless: the window is handed
            // a frame by the system anyway, and the chrome still appeared. It
            // stays because that is the system's choice and not a guarantee —
            // on a still picture with nothing else asking, the viewer sleeps,
            // and a frame that never comes is a status line that never
            // appears. No test holds this down for the same reason: the thing
            // it guards against is a frame *not* arriving, which nothing here
            // can make happen on demand.
            if !self.shown_once {
                self.shown_once = true;
                self.request_redraw();
            }
        }

        // The first frame of either kind — a picture or the start screen — is
        // on screen, so the shell's work on the Jump List is behind it.
        #[cfg(windows)]
        if !self.jump_list_offered && (carries_image || starting.is_some()) {
            self.jump_list_offered = true;
            self.jump_list.show(self.recent.entries().to_vec());
            // A pin that flashes a console is worse than none, but a viewer
            // whose window could not say so is still a viewer: the failure is
            // said and passed over.
            if let Some(window) = self.window.as_deref() {
                match crate::taskbar::Relaunch::set(window) {
                    Ok(relaunch) => self.relaunch = relaunch,
                    Err(error) => eprintln!("nitid: the taskbar: {error:#}"),
                }
            }
        }
    }
}

/// The longest the interface is waited for. egui says "never" as a very long
/// time, and an instant that far off does not exist.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// Whose a key is while a menu is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum InMenu {
    /// The menu's: it moves along it, or chooses.
    Walks,
    /// The viewer's, and the menu stays: `A` steps through the orders the menu
    /// shows, and a modifier is only on its way to another key.
    Leaves,
    /// The viewer's, and the menu goes.
    Acts,
}

fn in_a_menu(key: &Key) -> InMenu {
    match key {
        Key::Named(
            NamedKey::ArrowUp
            | NamedKey::ArrowDown
            | NamedKey::ArrowLeft
            | NamedKey::ArrowRight
            | NamedKey::Home
            | NamedKey::End
            | NamedKey::Enter
            | NamedKey::Space
            | NamedKey::Tab,
        ) => InMenu::Walks,
        Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::AltGraph | NamedKey::Super | NamedKey::CapsLock) => InMenu::Leaves,
        Key::Character(character) if character.eq_ignore_ascii_case("a") => InMenu::Leaves,
        _ => InMenu::Acts,
    }
}

/// The keys that close the settings: `Esc`, and the one that opened them.
fn puts_settings_away(key: &Key) -> bool {
    match key {
        Key::Named(NamedKey::Escape) => true,
        Key::Character(character) => character == ",",
        _ => false,
    }
}

/// Where a key moves the keyboard on the start screen, or `None` for a key that
/// does not move it.
///
/// The grid is walked the way a folder of files is in Explorer: left and right
/// along the reading order, up and down by a row of the width actually drawn.
/// Down from a row with a shorter row below lands on that row's last tile
/// rather than nowhere; from the last row, and up from the first, it stays.
fn step_in_grid(key: &Key, selected: usize, count: usize, columns: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let last = count - 1;
    let columns = columns.max(1);
    let moved = match key {
        Key::Named(NamedKey::ArrowRight) => (selected + 1).min(last),
        Key::Named(NamedKey::ArrowLeft) => selected.saturating_sub(1),
        Key::Named(NamedKey::ArrowDown) if selected / columns == last / columns => selected,
        Key::Named(NamedKey::ArrowDown) => (selected + columns).min(last),
        Key::Named(NamedKey::ArrowUp) => selected.checked_sub(columns).unwrap_or(selected),
        Key::Named(NamedKey::Home) => 0,
        Key::Named(NamedKey::End) => last,
        _ => return None,
    };
    Some(moved.min(last))
}

/// Which tile the keyboard starts on.
///
/// Over a picture, the second: the first is the folder already on screen, and
/// the one before it is where a person opening this screen wants to go — the
/// way switching windows starts on the window before this one. Started with no
/// picture, the first.
fn first_tile(over_picture: bool, count: usize) -> usize {
    if over_picture && count > 1 { 1 } else { 0 }
}

/// How to describe the colour of what is on screen, in a few words.
///
/// The distinction that matters to a person is not the matrix but whether the
/// file said anything at all: an untagged image is shown exactly as it is
/// (ADR 0005), and that is worth saying rather than leaving it to look like a
/// conversion that happened to be the identity.
fn describe_colour(profile: Option<&ColorProfile>, transform: &ColorTransform) -> String {
    match profile {
        None => "untagged".into(),
        Some(_) if transform.is_identity => "matches the display".into(),
        Some(_) => "converted".into(),
    }
}

/// Whether the key handler answers this key at all.
///
/// Written from the same arms as `handle_key`, and the only reason it exists
/// is that a toolbar button asking for a key nobody answers is a dead button
/// that still looks live — the failure mutation testing found here, where the
/// button was wired but the action went nowhere.
fn handled(key: &Key) -> bool {
    match key {
        Key::Named(
            NamedKey::Escape
            | NamedKey::Enter
            | NamedKey::Space
            | NamedKey::ArrowRight
            | NamedKey::PageDown
            | NamedKey::ArrowLeft
            | NamedKey::PageUp
            | NamedKey::Backspace
            | NamedKey::Home
            | NamedKey::End
            | NamedKey::F11
            | NamedKey::ArrowUp
            | NamedKey::ArrowDown,
        ) => true,
        Key::Character(character) => matches!(
            character.as_str(),
            "a" | "A"
                | "x"
                | "X"
                | "e"
                | "E"
                | "f"
                | "F"
                | "+"
                | "="
                | "-"
                | "_"
                | "0"
                | "1"
                | "?"
                | ","
                | "l"
                | "L"
                | "r"
                | "R"
                | "b"
                | "B"
                | "i"
                | "I"
                | "z"
                | "Z"
                | "h"
                | "H"
                | "c"
                | "C"
                | "p"
                | "P"
                | "k"
                | "K"
                | "u"
                | "U"
                | "g"
                | "G"
                | "m"
                | "M"
                | "v"
                | "V"
                | "s"
                | "S"
                | "d"
                | "D"
                | "n"
                | "N"
                | "w"
                | "W"
                | "o"
                | "O"
        ),
        _ => false,
    }
}

/// What a key pressed with Ctrl asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Chord {
    CopyPicture,
    CopyPath,
    Paste,
    SaveTurn,
    SaveAs,
    /// Save a copy with the metadata taken out.
    CleanCopy,
    /// Frame a crop.
    ///
    /// On `Ctrl+X` since v0.33, when the bare `X` became the reject mark.
    /// The modifier rather than another letter: `X` is the letter the crop
    /// has been on since it shipped, and moving it to an unrelated free
    /// letter would leave a key nobody can guess. Nothing is cut to the
    /// clipboard anywhere in this viewer, so the usual meaning of `Ctrl+X` is
    /// not being taken from anyone.
    Crop,
    /// Walk only the names that match a pattern.
    ///
    /// `Ctrl+F` because it is the key every program finds with; the bare `F`
    /// has mirrored the picture since v0.27.
    Pattern,
    /// Print the picture, through the system's dialog.
    Print,
    /// Choose a picture with Windows' own open dialog.
    Open,
}

/// Which way a key press goes, given the modifiers held.
///
/// Its own function because the order of these tests is the whole of what
/// keeps `Ctrl+Alt+C` from also being `Ctrl+C`: both modifiers are asked about
/// before either alone. Written as a branch inside the event handler, that
/// order could only be checked by a test that repeated it — and a test that
/// repeats the thing it checks passes when the thing is deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    /// Ctrl and Alt together.
    DoubleChord,
    /// Alt alone: a program slot.
    Program,
    /// Ctrl alone: a chord or a sorting digit.
    Chord,
    /// No modifier that matters here.
    Bare,
}

fn route_for(modifiers: winit::keyboard::ModifiersState) -> Route {
    if modifiers.control_key() && modifiers.alt_key() {
        Route::DoubleChord
    } else if modifiers.alt_key() {
        Route::Program
    } else if modifiers.control_key() {
        Route::Chord
    } else {
        Route::Bare
    }
}

/// A chord that needs both modifiers.
///
/// Its own enum rather than a variant of `Chord`, so the dispatch above cannot
/// answer `Ctrl+Alt+C` with something meant for `Ctrl+C`: the two are reached
/// by different branches and the types keep them apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DoubleChord {
    CopyForSending,
}

/// Which chord a key is, with Ctrl and Alt both known to be down.
fn double_chord_for(key: &Key) -> Option<DoubleChord> {
    let Key::Character(character) = key else {
        return None;
    };
    match character.as_str() {
        "c" | "C" => Some(DoubleChord::CopyForSending),
        _ => None,
    }
}

/// Which chord a key is, with Ctrl already known to be down.
///
/// Its own function so the one thing that is easy to get wrong here can be
/// tested: `Ctrl+C` and `C` are different keys to a person, and a viewer that
/// confused them would toggle the clipping zebra when asked to copy.
fn chord_for(key: &Key) -> Option<Chord> {
    let Key::Character(character) = key else {
        return None;
    };
    match character.as_str() {
        // Ctrl+Shift+C arrives as the capital letter, the same way the
        // anticlockwise turn does.
        "C" => Some(Chord::CopyPath),
        "c" => Some(Chord::CopyPicture),
        "v" | "V" => Some(Chord::Paste),
        // Ctrl+Shift+S arrives as the capital, like Ctrl+Shift+C. It used to
        // be a silent synonym for Ctrl+S, which meant the viewer had two keys
        // doing one thing and no key for the other.
        "S" => Some(Chord::SaveAs),
        "s" => Some(Chord::SaveTurn),
        "m" => Some(Chord::CleanCopy),
        "x" | "X" => Some(Chord::Crop),
        "f" | "F" => Some(Chord::Pattern),
        // The bare letter only: Ctrl+Shift+P is left for something that is
        // not printing, as Ctrl+Shift+S was left for saving as.
        "p" => Some(Chord::Print),
        // The bare letter, as for printing: every program opens with it.
        "o" => Some(Chord::Open),
        _ => None,
    }
}

/// A path beside `folder` that nothing is using yet, built from `stem`.
///
/// A crop is a new picture, not a replacement, so it must never land on a name
/// that is already taken — the save box answers a collision by refusing,
/// because the name came from a person who typed it, but nobody typed this one
/// and refusing would only leave them to work out why.
///
/// So a number is added until one is free: `photo-crop.jpg`, then
/// `photo-crop-2.jpg`. The search is bounded because an unbounded one on a
/// folder that cannot be written to would spin rather than report.
fn free_name(folder: &Path, stem: &str, extension: &str) -> Option<PathBuf> {
    free_name_tagged(folder, stem, "crop", extension)
}

/// A path beside `folder` that nothing is using yet, built from `stem` and the
/// word that says what made it.
///
/// The general form of [`free_name`]. `tag` is what distinguishes the new file
/// from the one it came from — `photo-crop.jpg`, `photo-clean.jpg` — and it is
/// part of the name rather than a suffix on the stem so that a folder full of
/// them reads as what it is.
fn free_name_tagged(folder: &Path, stem: &str, tag: &str, extension: &str) -> Option<PathBuf> {
    let first = folder.join(format!("{stem}-{tag}.{extension}"));
    if !first.exists() {
        return Some(first);
    }
    (2..1000)
        .map(|number| folder.join(format!("{stem}-{tag}-{number}.{extension}")))
        .find(|candidate| !candidate.exists())
}

/// Write a picture that stands beside the one it came from, whole or not at all.
fn save_new(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(crate::whole::create(path, bytes)?, "{} is already there", name_of(path));
    Ok(())
}

/// Put an orientation tag back into a file a scrub has just emptied.
///
/// The one exception to "a clean copy states nothing about itself", and it earns
/// it: a photograph taken sideways whose orientation is removed without its
/// pixels being turned is shown sideways by everything, for ever. Losing the
/// camera's name makes a file anonymous; losing this makes it wrong.
///
/// Written after the scrub rather than excluded from it so that there is one
/// rule about what a scrub removes — everything — and one exception, applied
/// where a reader can see it.
fn restore_orientation(bytes: &[u8], orientation: Orientation) -> anyhow::Result<Vec<u8>> {
    crate::rotate::turned(bytes, orientation).context("the turn could not be kept in the clean copy")
}

/// A file's name on its own, for a message. Falls back to the whole path,
/// which is better than an empty message.
fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// What to call a destination folder in a message: its own name, not the whole
/// path — the message is a confirmation, and a full path turns a glance into
/// reading.
fn folder_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.display().to_string())
}

/// What a program key should start.
#[derive(Debug, PartialEq, Eq)]
enum Chosen {
    /// A program the settings name.
    Named(PathBuf),
    /// Nothing named, and nothing needs to be: Windows knows what edits this.
    AskWindows,
    /// A digit key with nothing assigned to it, which is most of them.
    Unset(usize),
}

/// Which program a key hands the picture to.
///
/// A free function because the alternative is not testable: the decision lives
/// inside a method that needs a window, a renderer and an image on screen, and
/// the difference that matters most here — an unset **digit** says so, while an
/// unset **editor** means "ask Windows" — is exactly the kind of inversion that
/// compiles either way and would never be noticed.
fn program_for(programs: &crate::config::Programs, digit: Option<usize>) -> Chosen {
    match digit {
        Some(digit) => match programs.command(digit) {
            Some(program) => Chosen::Named(program.to_path_buf()),
            None => Chosen::Unset(digit),
        },
        None => match programs.editor() {
            Some(editor) => Chosen::Named(editor.to_path_buf()),
            None => Chosen::AskWindows,
        },
    }
}

/// Which digit a key is: 1 through 9, or `None` for anything else.
///
/// Both the sorting folders under `Ctrl` and the programs under `Alt` are
/// named by these, which is why this answers a digit rather than a folder.
///
/// Read from the **physical** key rather than the character it produces.
/// `Ctrl+Shift+1` does not deliver "1" — it delivers whatever that key makes
/// with Shift held, which is "!" on a US layout, a different symbol on others,
/// and something else again on a Cyrillic one. `Alt` is the same story. The
/// digit row is the digit row on every layout, so that is what is asked.
fn digit_key(key: &winit::keyboard::PhysicalKey) -> Option<usize> {
    use winit::keyboard::{KeyCode, PhysicalKey};

    let PhysicalKey::Code(code) = key else {
        return None;
    };
    // The number pad answers too: someone sorting with one hand is using it.
    // `0` is not here — it belongs to the view, and no folder is bound to it.
    match code {
        KeyCode::Digit1 | KeyCode::Numpad1 => Some(1),
        KeyCode::Digit2 | KeyCode::Numpad2 => Some(2),
        KeyCode::Digit3 | KeyCode::Numpad3 => Some(3),
        KeyCode::Digit4 | KeyCode::Numpad4 => Some(4),
        KeyCode::Digit5 | KeyCode::Numpad5 => Some(5),
        KeyCode::Digit6 | KeyCode::Numpad6 => Some(6),
        KeyCode::Digit7 | KeyCode::Numpad7 => Some(7),
        KeyCode::Digit8 | KeyCode::Numpad8 => Some(8),
        KeyCode::Digit9 | KeyCode::Numpad9 => Some(9),
        _ => None,
    }
}

/// One drop of files, gathered while it arrives.
///
/// winit reports a drop of five files as five events, one per file, delivered
/// back to back before the loop goes idle. Opening each as it arrives would
/// rescan the folder five times and leave the window on the last file alone —
/// the opposite of what selecting five files and dropping them means. So they
/// are gathered here and answered once, when the loop is about to wait.
///
/// Its own type rather than a bare `Vec` so the gathering can be tested at
/// all: opening needs a window, and the thing worth holding — that a drop of
/// five files stays five — is decided before any window is touched.
#[derive(Default)]
struct Dropped(Vec<PathBuf>);

impl Dropped {
    /// Take in one file of a drop.
    fn take(&mut self, path: PathBuf) {
        self.0.push(path);
    }

    /// The whole batch, leaving nothing behind for the next drop.
    fn finish(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.0)
    }
}

/// Whether a left press begins a pan rather than a drag out of the window.
///
/// Its own function because the two gestures start on the same button and
/// must never both begin: panning while the shell drags the picture away
/// would move the view out from under the pointer that is aiming the drop.
/// Inline in the press handler this could not be tested — the press needs a
/// window — and a viewer that panned on Ctrl would be a viewer that scrolled
/// the photograph every time somebody reached for another application.
fn pans(modifiers: winit::keyboard::ModifiersState) -> bool {
    !modifiers.control_key()
}

/// The key a press means, whatever the keyboard layout.
///
/// A letter is what a Latin layout prints, and otherwise where the key is:
/// switched to a Russian layout, `N` arrives as `т`, and a session with no
/// layout at all — a test driving the window by messages — sends it with no
/// character whatever. Both still come with the key's place, `KeyN`, which is
/// what this reads them by. The rule the line keeps (dowel's shortcuts, kilna's
/// chords): a Latin letter is taken as typed, any other press of a letter key
/// as the letter on the key, capital when Shift is held — which is how every
/// arm of `handle_key` tells `r` from `R`. The comma goes by the same rule: a
/// Russian layout has `б` on it. Everything else — arrows, digits, `?` typed
/// with Shift — is taken as it arrives.
fn latin_key(logical: &Key, physical: &winit::keyboard::PhysicalKey, shift: bool) -> Key {
    use winit::keyboard::{KeyCode, PhysicalKey};

    if let Key::Character(typed) = logical
        && typed.is_ascii()
    {
        return logical.clone();
    }
    let letter = match physical {
        PhysicalKey::Code(code) => match code {
            KeyCode::KeyA => 'a',
            KeyCode::KeyB => 'b',
            KeyCode::KeyC => 'c',
            KeyCode::KeyD => 'd',
            KeyCode::KeyE => 'e',
            KeyCode::KeyF => 'f',
            KeyCode::KeyG => 'g',
            KeyCode::KeyH => 'h',
            KeyCode::KeyI => 'i',
            KeyCode::KeyJ => 'j',
            KeyCode::KeyK => 'k',
            KeyCode::KeyL => 'l',
            KeyCode::KeyM => 'm',
            KeyCode::KeyN => 'n',
            KeyCode::KeyO => 'o',
            KeyCode::KeyP => 'p',
            KeyCode::KeyQ => 'q',
            KeyCode::KeyR => 'r',
            KeyCode::KeyS => 's',
            KeyCode::KeyT => 't',
            KeyCode::KeyU => 'u',
            KeyCode::KeyV => 'v',
            KeyCode::KeyW => 'w',
            KeyCode::KeyX => 'x',
            KeyCode::KeyY => 'y',
            KeyCode::KeyZ => 'z',
            // The one mark among the viewer's keys that a Russian layout puts
            // a letter on: the settings' own.
            KeyCode::Comma if !shift => ',',
            _ => return logical.clone(),
        },
        PhysicalKey::Unidentified(_) => return logical.clone(),
    };
    let letter = if shift { letter.to_ascii_uppercase() } else { letter };
    Key::Character(letter.to_string().into())
}

/// Whether this is the loupe's key.
///
/// Its own function because the loupe is answered twice — on the press and on
/// the release — and the two must name the same key or it would stick down.
fn is_loupe(key: &Key) -> bool {
    matches!(key, Key::Character(character) if matches!(character.as_str(), "z" | "Z"))
}

/// A key as a toolbar button presses it: bare, or with Ctrl held.
///
/// Its own type rather than a bare `Key`, because printing is `Ctrl+P` and a
/// `Key` cannot say Ctrl — a button standing for it would otherwise have had
/// to call the printing itself, which is the second implementation `act`
/// exists to prevent.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Press {
    Bare(Key),
    Ctrl(Key),
}

/// Whether the viewer answers this press at all.
fn answered(press: &Press) -> bool {
    match press {
        Press::Bare(key) => handled(key),
        Press::Ctrl(key) => chord_for(key).is_some(),
    }
}

/// The key a toolbar button stands for.
///
/// The toolbar carries nothing the keyboard does not, which is what lets the
/// button reuse the key handler rather than repeat it. It is also what the
/// tooltips promise, and a test holds this against the key sheet so the three
/// cannot come apart.
fn key_for(action: Action) -> Press {
    let key = match action {
        Action::Previous => Key::Named(NamedKey::ArrowLeft),
        Action::Next => Key::Named(NamedKey::ArrowRight),
        Action::ZoomOut => Key::Character("-".into()),
        Action::ZoomIn => Key::Character("+".into()),
        Action::Fit => Key::Character("0".into()),
        Action::Actual => Key::Character("1".into()),
        Action::TurnRight => Key::Character("r".into()),
        Action::TurnLeft => Key::Character("R".into()),
        Action::Backdrop => Key::Character("b".into()),
        Action::Info => Key::Character("i".into()),
        Action::Histogram => Key::Character("h".into()),
        Action::Clipping => Key::Character("g".into()),
        Action::Pick => Key::Character("c".into()),
        Action::Passport => Key::Character("k".into()),
        Action::Lock => Key::Character("l".into()),
        Action::FullScreen => Key::Named(NamedKey::F11),
        Action::Keys => Key::Character("?".into()),
        Action::Settings => Key::Character(",".into()),
        Action::Keep => Key::Character("p".into()),
        Action::Reject => Key::Character("x".into()),
        Action::Filter => Key::Character("m".into()),
        Action::Compare => Key::Character("v".into()),
        Action::Blink => Key::Character("V".into()),
        Action::CopyPassport => Key::Character("K".into()),
        Action::Recent => Key::Character("o".into()),
        Action::Slideshow => Key::Character("s".into()),
        Action::Shuffle => Key::Character("S".into()),
        Action::Display => Key::Character("d".into()),
        Action::Print => return Press::Ctrl(Key::Character("p".into())),
    };
    Press::Bare(key)
}

/// Whether an event egui asked to repaint for should also earn a new layout.
///
/// `RedrawRequested` is excluded, and the reason was measured rather than
/// reasoned: egui answers every redraw by asking for another, so treating that
/// as a reason to lay out again is a loop. It ran at 573 layouts in three
/// seconds on a still picture — the idle promise spent entirely on chrome.
///
/// Real input is what earns a frame; a redraw *is* the frame.
fn earns_a_layout(repaint: bool, event: &WindowEvent) -> bool {
    repaint && !matches!(event, WindowEvent::RedrawRequested)
}

/// Whether the interface should be laid out this frame.
///
/// Laying out costs about ten milliseconds, so a frame that would look
/// identical is skipped — that is what keeps a still picture free. But
/// "identical" is about what the *status* says, and the status is not the only
/// reason egui needs a frame.
///
/// `input_pending` is that other reason, and it is the one that shipped
/// broken in v0.17.0: a press on a toolbar button changes no status at all —
/// the file, the zoom, the mode are all what they were — so the frame carrying
/// the press was never laid out and the button did nothing. A hands-on run
/// found it; 316 tests did not.
fn worth_laying_out(status_changed: bool, toast_fading: bool, input_pending: bool, has_frame: bool) -> bool {
    // With nothing drawn yet there is nothing to keep showing, so the first
    // frame is always laid out.
    !has_frame || status_changed || toast_fading || input_pending
}

/// The size a picture presents after a turn, when the turn changed it.
///
/// `None` when the shape is unchanged and the framing should be left where the
/// user put it. A quarter turn exchanges the axes — a landscape photograph
/// fitted to the window becomes a portrait one that no longer fits — while a
/// half turn presents exactly the same rectangle.
///
/// A free function because the alternative is not testable: the condition
/// lives inside a method that needs a renderer and an image on screen, and
/// mutation testing showed it inverted there without a single test noticing.
fn size_after_turn(size: (u32, u32), before: Orientation, after: Orientation) -> Option<(u32, u32)> {
    (before.swaps_axes() != after.swaps_axes()).then_some((size.1, size.0))
}

/// When to read a folder that is changing: a moment after the latest change,
/// but never later than a while after the first one of the run.
///
/// The first half is what makes a picture written in a hundred pieces one
/// reading rather than a hundred. The second is what keeps a folder that never
/// goes quiet — a long copy into it — from never being read at all.
fn rescan_at(first: Instant, latest: Instant) -> Instant {
    (latest + FOLDER_QUIET).min(first + FOLDER_PATIENCE)
}

/// What a toast says about pictures that arrived and were not put up.
///
/// Not following, it names the key that would have put them up: the feature
/// is a key nobody would guess, and the moment a picture arrives is the moment
/// a person would want it. Following, they were held back by a box or a crop,
/// and go up when it closes.
fn arrivals_message(arrived: &[PathBuf], following: bool) -> String {
    let what = match arrived {
        [one] => format!("new: {}", name_of(one)),
        many => format!("{} new pictures", many.len()),
    };
    match following {
        true => format!("{what} — up once this is closed"),
        false => format!("{what} (N follows the folder)"),
    }
}

/// What was on screen when a new image arrived.
struct Previous {
    view: View,
    fidelity: Fidelity,
    /// Whether it is the same file, rather than a neighbour.
    same_file: bool,
}

/// How to frame an image that has just arrived.
///
/// A free function rather than three arms inside `upload`, because the choice
/// is the feature: mutation testing showed that deleting the zoom lock's arm
/// there passed every test and the whole gate — the lock's own unit tests
/// prove what `carry_onto` computes, not that anything calls it. This is a
/// decision made of plain values, so it can be asked directly.
fn frame_arriving(previous: Option<Previous>, image: (u32, u32), window: (u32, u32), scale_factor: f32, locked: bool, opening: Opening) -> View {
    // A picture with no framing to inherit opens the way the settings say.
    let fresh = || {
        let mut view = View::new(image, window, scale_factor);
        if opening == Opening::Actual {
            view.set_actual();
        }
        view
    };
    let Some(previous) = previous else {
        return fresh();
    };

    // The same file arriving at its full resolution: the framing is kept and
    // rebased, so the swap reads as the picture sharpening rather than as
    // anything moving. `same_file` is what makes this the same file — the
    // fidelity alone would also match the thumbnail of the *next* file, which
    // is a different picture entirely.
    if previous.fidelity == Fidelity::Thumbnail && previous.same_file {
        let mut view = previous.view;
        view.rebase(image);
        return view;
    }

    // The same file arriving again whole — written again on disk by an editor
    // or a generator, or opened again — is the picture already on screen in a
    // newer state. It is looked at where it was being looked at: a person who
    // zoomed in to check an edit wants to see the edit there, not a fresh fit.
    if previous.same_file {
        return previous.view.carry_onto(image, window, scale_factor);
    }

    // With the lock on, the framing carries from the picture before — the same
    // magnification over the same part of the frame, which is what makes a
    // series comparable by stepping through it.
    if locked {
        return previous.view.carry_onto(image, window, scale_factor);
    }

    fresh()
}

/// Whether the other display may be this one: a plain window beside the main
/// one rather than the whole of another display.
///
/// Only ever set by `NITID_SECOND_SCREEN_HERE=1`, which is how the second
/// swapchain is exercised on a machine with one display — what a test runner
/// has, and a laptop on its own. Nothing in normal use sets it.
fn second_screen_here() -> bool {
    std::env::var_os("NITID_SECOND_SCREEN_HERE").is_some_and(|value| value != "0")
}

/// A profile file the other display is converted for instead of the one
/// Windows assigned to it.
///
/// Only ever set by `NITID_SECOND_SCREEN_PROFILE=<file>`, beside
/// `NITID_SECOND_SCREEN_HERE`: one display has one profile, and this is how
/// its stand-in second screen gets a display of another colour, so that each
/// screen converting for its own can be seen on a machine with one. Nothing
/// in normal use sets it.
fn second_screen_profile() -> Option<PathBuf> {
    std::env::var_os("NITID_SECOND_SCREEN_PROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Where `D` puts the picture, given the displays other than the window's
/// and the one it is showing on now, if any.
///
/// The first other display, then each after it in turn, then none — off. With
/// two displays that is a plain toggle, and with three every one of them is a
/// press away without a menu. `None` with nothing showing means there is no
/// other display at all. A display the picture is on that is no longer among
/// the others — the main window was dragged onto it — starts the walk again.
fn next_display<T: PartialEq + Clone>(others: &[T], showing_on: Option<&T>) -> Option<T> {
    match showing_on.and_then(|on| others.iter().position(|other| other == on)) {
        Some(index) => others.get(index + 1).cloned(),
        None => others.first().cloned(),
    }
}

/// The earlier of two deadlines, when there is one.
fn soonest(left: Option<Instant>, right: Option<Instant>) -> Option<Instant> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (deadline, None) | (None, deadline) => deadline,
    }
}

/// Whether the display should be asked about its dynamic range now.
///
/// Only while the viewer is on an HDR surface — a standard-range one cannot go
/// stale unannounced, because turning HDR *on* does reach the window as
/// `Focused(true)` — and only once the interval has passed since the last ask.
fn display_check_due(watching_hdr: bool, last_checked: Option<Instant>, now: Instant) -> bool {
    if !watching_hdr {
        return false;
    }
    match last_checked {
        // Never asked while on this surface: ask now, so the first tick after
        // switching to HDR establishes the baseline.
        None => true,
        Some(last) => now.duration_since(last) >= DISPLAY_WATCH_INTERVAL,
    }
}

/// When the loop must wake to ask again, if it must.
fn display_watch_deadline(watching_hdr: bool, last_checked: Option<Instant>, now: Instant) -> Option<Instant> {
    if !watching_hdr {
        return None;
    }
    Some(last_checked.unwrap_or(now) + DISPLAY_WATCH_INTERVAL)
}

enum Step {
    Next,
    Previous,
    First,
    Last,
}

enum Reframe {
    Fit,
    Actual,
    Toggle,
}

/// The raster a vector image shown `on_screen` pixels large wants, if the one
/// it was last drawn into, `drawn`, is too far from that.
fn raster_for(on_screen: (f32, f32), orientation: Orientation, drawn: (u32, u32)) -> Option<(u32, u32)> {
    // The document is drawn upright and turned on the way to the screen.
    let upright = if orientation.swaps_axes() { (on_screen.1, on_screen.0) } else { on_screen };
    // Compared after the cap: a picture zoomed past it is as sharp as it will
    // get, and is not drawn over again at every notch.
    let wanted = crate::vector::raster_size(upright);
    worth_redrawing(drawn.0, wanted.0).then_some(wanted)
}

/// Whether a vector image shown at `wanted` pixels wide is far enough from the
/// `drawn` rasterisation to be worth drawing again.
///
/// Rasterising is not free, and a smooth zoom passes through every size on the
/// way; redrawing at each one would spend the whole gesture in the rasteriser.
/// A quarter either way is under one notch of the wheel, so a deliberate zoom
/// redraws promptly while a nudge or a rounding wobble does not.
fn worth_redrawing(drawn: u32, wanted: u32) -> bool {
    const TOLERANCE: f32 = 1.25;

    let (drawn, wanted) = (drawn.max(1) as f32, wanted as f32);
    wanted > drawn * TOLERANCE || wanted < drawn / TOLERANCE
}

impl ApplicationHandler<Event> for App {
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: Event) {
        match event {
            Event::Decoded(decoded) => self.decoded(*decoded),
            Event::Counted(path, histogram) => self.counted(path, *histogram),
            #[cfg(windows)]
            Event::Open(handover) => self.handed_over(handover),
            Event::FolderChanged(dir) => self.folder_changed(&dir),
            Event::Wallpaper(outcome) => self.wallpaper_done(outcome),
            Event::Scheduled(status) => {
                self.interface.set_wallpaper_status(status);
                self.request_redraw();
            }
            Event::Printed(outcome) => {
                let said = match outcome {
                    crate::print::Outcome::Sent => "sent to the printer",
                    crate::print::Outcome::Failed => "the printer could not take the page",
                };
                self.interface.toast(said, Instant::now());
                self.request_redraw();
            }
            Event::Pictured(made) => self.pictured(made),
            Event::Unanswered(why) => {
                self.interface.toast(why, Instant::now());
                self.request_redraw();
            }
            #[cfg(windows)]
            Event::Updates(said) => {
                let status = match said.words() {
                    Some((title, text)) => format!("{title}. {text}"),
                    None => "A newer release is installing itself. The next window you open is the new nitid.".to_string(),
                };
                self.interface.set_update_status(Some(status));
                self.wants_frame = true;
                self.request_redraw();
            }
            Event::Accessibility(event) => self.accessibility(event),
            Event::Hotkey => self.hotkey_pressed(),
            Event::Newest(found) => self.newest_found(found),
            Event::Chosen(chosen) => self.chosen(chosen),
            #[cfg(windows)]
            Event::Unlisted => {
                let removed = self.jump_list.take_removed();
                if !removed.is_empty() {
                    self.forget_folders(&removed);
                }
            }
        }
    }

    /// The animation tick. Runs after every batch of events, which is where
    /// the wake this handler itself scheduled comes back in.
    ///
    /// A still image asks for `Wait` and the loop sleeps until real input —
    /// the event-driven redraw promise at the top of this file stands. Only a
    /// playing animation asks to be woken, and only for its next frame.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // A drop is answered here rather than as it arrives: by now the whole
        // batch has been delivered, so five dropped files are five, not the
        // last of five.
        self.open_dropped();
        self.place_pointer(event_loop);
        self.watch_the_display();
        self.watch_the_other_display();
        self.keep_watch();
        self.keep_hotkey();
        if self.rescan_due.is_some_and(|due| Instant::now() >= due) {
            self.rescan_folder();
        }
        self.put_up_owed_arrival();
        if self.interface_due.is_some_and(|due| Instant::now() >= due) {
            self.interface_due = None;
            self.wants_frame = true;
            self.request_redraw();
        }

        // A toast has a step of its fade to draw, or is over and has to go.
        // Up to v0.52 the loop woke for this and asked for nothing, and the
        // message stayed up until something else had the window drawn.
        if self.toast_deadline.is_some_and(|due| Instant::now() >= due) {
            self.toast_deadline = None;
            self.wants_frame = true;
            self.request_redraw();
        }

        // The idle gate's window has run out: quit so it can read what the
        // still picture cost. Checked here because this is where the loop
        // passes each time it settles, whether or not anything happened.
        if let Some(deadline) = self.idle_deadline
            && Instant::now() >= deadline
        {
            event_loop.exit();
            return;
        }

        let advanced = self
            .shown
            .as_mut()
            .and_then(|shown| shown.player.as_mut())
            .is_some_and(|player| player.advance_to(Instant::now()));
        if advanced {
            if let (Some(renderer), Some(shown)) = (self.renderer.as_mut(), self.shown.as_ref())
                && let Some(player) = shown.player.as_ref()
            {
                renderer.update_pixels(player.frame());
            }
            self.set_title();
            self.request_redraw();
        }

        // A blink is the other clock a picture can run on, and it is bounded
        // the same way: the loop wakes for its next flip and for nothing else,
        // and leaving the blink restores the silence.
        let now = Instant::now();
        let blink = self.comparing.as_ref().filter(|comparison| comparison.layout == Layout::Blink);
        if blink.is_some_and(|comparison| comparison.drawn != Some(comparison.showing(now))) {
            self.request_redraw();
        }
        let blink_due = blink.map(|comparison| comparison.blink.next_flip(now));

        // The slideshow is the third clock, bounded the same way: one wake
        // for the next slide, none while it is paused or waiting for a
        // picture to arrive.
        self.advance_slideshow(now);

        // Last, after everything above has had its chance to change the
        // picture: the other display draws only if what it shows moved.
        self.offer_presentation_frame(now);

        // Whichever comes first: the animation's next frame, the blink's next
        // flip, the next slide, or the check on the display. The gate's
        // deadline is among them too, or a viewer that is genuinely idle —
        // which is what it is measuring — would sleep straight past it and
        // never quit.
        let wakes = [
            self.shown.as_ref().and_then(|shown| shown.player.as_ref()).and_then(Player::wake_at),
            blink_due,
            self.slideshow.as_ref().and_then(|show| show.clock.due()),
            self.idle_deadline,
            // Only after the folder changed: a quiet folder adds no wake.
            self.rescan_due,
            // Only while the interface has something of its own coming up.
            self.interface_due,
        ];
        let flow = wakes.into_iter().flatten().fold(self.idle_until(), |flow, due| match flow {
            ControlFlow::WaitUntil(other) => ControlFlow::WaitUntil(other.min(due)),
            _ => ControlFlow::WaitUntil(due),
        });
        event_loop.set_control_flow(flow);
    }

    /// The loop is finishing: write down where the window ended up.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.remember_placement();
        self.config.save();
        // The picture last looked at in the folder that was open: a step
        // inside a folder is not written as it happens.
        self.recent.save();
        // The Jump List learns it too, which may take the shell a moment:
        // the window goes first, so closing does not wait on it.
        #[cfg(windows)]
        {
            // The shell asks for this before the window is destroyed, which
            // happens once the loop has let it go.
            self.relaunch = None;
            if let Some(window) = self.window.as_ref() {
                window.set_visible(false);
            }
            let removed = self.jump_list.finish(self.recent.entries().to_vec(), JUMP_LIST_PATIENCE);
            if !removed.is_empty() {
                for picture in &removed {
                    self.recent.forget(picture);
                }
                self.recent.save();
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let mut attributes = Window::default_attributes()
            .with_title("nitid")
            // The window stays hidden until the first frame is ready: showing
            // it earlier is the white flash every other viewer opens with.
            .with_visible(false)
            // The mark is in the executable's resources, which is what
            // Explorer reads — but a window is not given it. Without this the
            // titlebar and the taskbar draw the system's grey placeholder.
            .with_window_icon(crate::icon::small());

        // The taskbar button asks for a bigger image than the titlebar, and
        // Windows is the only platform that keeps them apart.
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes = attributes.with_taskbar_icon(crate::icon::large());
        }

        // Reopen where the viewer was last closed. Without an explicit
        // position Windows cascades each new window a little further down and
        // right, so opening a folder file by file walks the window across the
        // screen — every image lands somewhere new.
        let stored = self.config.placement;
        attributes = match stored.size {
            Some((width, height)) => attributes.with_inner_size(PhysicalSize::new(width, height)),
            None => attributes.with_inner_size(LogicalSize::new(DEFAULT_WINDOW.0, DEFAULT_WINDOW.1)),
        };
        if let Some((x, y)) = stored.position {
            attributes = attributes.with_position(PhysicalPosition::new(x, y));
        }
        if stored.maximised {
            attributes = attributes.with_maximized(true);
        }

        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.failure = Some(anyhow::Error::new(error).context("creating the window"));
                event_loop.exit();
                return;
            }
        };

        startup::milestone("window created");

        // The profile of the display the window opened on — not the primary
        // display's, which is another screen whenever the window was last
        // closed on the other one.
        let monitor = window.current_monitor();
        let display = self.displays.of(monitor.as_ref().and_then(MonitorHandle::name).as_deref());
        self.on_display = monitor;
        startup::milestone(&format!("display profile: {}", color::name_of(&display)));

        let size = window.inner_size();
        let mut renderer = match Renderer::new(window.clone(), (size.width, size.height), display) {
            Ok(renderer) => renderer,
            Err(error) => {
                self.failure = Some(error);
                event_loop.exit();
                return;
            }
        };
        // The backdrop the settings ask to start from. The `B` key still
        // walks the four from here for the rest of the session.
        renderer.set_backdrop(self.config.appearance.backdrop);
        // The zebra's thresholds are the settings' too, and they have to be
        // in place before the first picture rather than on the first edit.
        renderer.set_thresholds(crate::gpu::Thresholds {
            high: self.config.tools.clip_high,
            low: self.config.tools.clip_low,
        });

        startup::milestone("gpu ready");

        self.window = Some(window.clone());
        // egui's view of the window, and its place on the GPU. Both are built
        // here because both need something that does not exist until now: the
        // window for one, the device and the surface format for the other.
        self.input = Some(egui_winit::State::new(
            self.interface.context().clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            // The system's theme from the first frame, so the chrome does not
            // open dark and turn light a moment later. Changes after this
            // arrive as `ThemeChanged`, which egui-winit already answers.
            window.theme(),
            None,
        ));
        // Said to Windows while the window is still hidden, which is the only
        // time it can be: a screen reader asks a window what is in it, and
        // this is who answers. Nothing is built until one does (ADR 0058).
        if let Some(input) = self.input.as_mut() {
            input.init_accesskit(event_loop, &window, self.proxy.clone());
        }
        self.renderer = Some(renderer);

        let initial = std::mem::take(&mut self.initial);
        if initial.is_empty() {
            // Started with nothing to show — from the icon, the Start menu, a
            // pinned taskbar button. Where the viewer has been is what there is.
            self.open_start();
        } else {
            self.open(&initial);
        }

        window.set_visible(true);
        window.request_redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.presentation.as_ref().is_some_and(|presentation| presentation.window.id() == id) {
            return self.presentation_event(event_loop, event);
        }

        match &event {
            WindowEvent::CursorEntered { device_id } => self.entered = Some(*device_id),
            WindowEvent::CursorMoved { .. } => self.entered = None,
            _ => self.place_pointer(event_loop),
        }

        // The interface sees every event first, and says whether it wants one.
        // A click on the status line is the interface's; a click on the
        // photograph is the viewer's.
        let claimed = match (self.window.clone(), self.input.as_mut()) {
            (Some(window), Some(input)) => {
                let response = input.on_window_event(&window, &event);
                // `RedrawRequested` is excluded deliberately, and the reason
                // was measured: egui answers every redraw by asking for
                // another, so treating that as a reason to lay out again is a
                // loop — 573 layouts in three seconds on a still picture,
                // which is the idle promise spent entirely on chrome. Real
                // input is what earns a frame; a redraw is the frame.
                if earns_a_layout(response.repaint, &event) {
                    // Both halves matter: the window has to be asked for a
                    // frame, and the interface has to be allowed to lay one
                    // out when it comes. Asking without allowing is a redraw
                    // that skips straight past egui, which is how the toolbar
                    // shipped drawing and not answering.
                    self.wants_frame = true;
                    window.request_redraw();
                }
                response.consumed
            }
            _ => false,
        };

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(Screen::Main, (size.width, size.height));
                }
                // After the surface, because the area is worked out from it:
                // a pane is half of the window as it is now.
                self.fit_to_area();
                if let (Some(overlay), Some(renderer)) = (self.overlay.as_mut(), self.renderer.as_ref()) {
                    overlay.resize(renderer.size(Screen::Main).unwrap_or((1, 1)));
                }
                self.follow_display(false);
                self.refresh();
            }

            // Turning HDR on in Windows re-sets the display mode, and dragging
            // the window to another monitor lands it on a display with its own
            // answers — HDR and profile both. Neither arrives as an event of
            // its own, but both move the window; coming back to the viewer
            // after changing a setting is the third way it is noticed, and the
            // one that asks the profile again of the display it is already
            // on. See `Renderer::follow_display` and ADR 0051.
            WindowEvent::Moved(_) | WindowEvent::Focused(true) => {
                let asked_again = matches!(event, WindowEvent::Focused(true));
                if self.follow_display(asked_again) {
                    self.request_redraw();
                }
                self.check_presentation_display();
                // A contrast theme turned on or off in Settings is noticed
                // the same way: on coming back. Its palettes are the chrome's
                // own, so the chrome is laid out again to wear them.
                if asked_again && self.interface.follow_contrast() {
                    self.wants_frame = true;
                    self.request_redraw();
                }
            }

            // A key let go while another window is in front sends its release
            // there, so the loupe would stay down with nothing holding it.
            WindowEvent::Focused(false) => {
                self.held.forget();
                self.release_loupe();
            }

            // Dragged onto a monitor with different scaling: the surface size
            // follows in a `Resized` event, but the framing must be redone
            // against the new scale factor either way.
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let area = self.picture_area();
                if let Some(shown) = self.shown.as_mut() {
                    shown.view.resize(area, scale_factor as f32);
                }
                self.refresh();
            }

            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),

            // A press egui claimed is still a press that began here, so it is
            // counted before it is left to egui.
            WindowEvent::KeyboardInput { event, is_synthetic, .. } if event.state.is_pressed() => {
                if self.held.press(event.physical_key, is_synthetic, event.repeat) && !claimed {
                    self.key_pressed(&event, event_loop);
                }
            }

            // The loupe is the one key that does something on the way up: it
            // is held rather than toggled, so the release is what gives the
            // framing back. It is answered even when egui claimed the press —
            // a release swallowed by a panel that opened mid-press would leave
            // the picture stuck at 100% with nothing holding it there.
            WindowEvent::KeyboardInput { event, .. } => {
                self.held.release(event.physical_key);
                if is_loupe(&latin_key(&event.logical_key, &event.physical_key, self.modifiers.shift_key())) {
                    self.release_loupe();
                }
            }

            // The start screen scrolls itself, and a click on it is a choice
            // of tile: egui has both, and the picture behind it gets neither.
            WindowEvent::MouseWheel { .. } | WindowEvent::MouseInput { .. } if self.start.is_some() => {}

            // Over a menu, a panel or a dialog both are the interface's. The
            // photograph under a button used to be taken hold of along with
            // the button, and the wheel over the Info panel scrolled it and
            // zoomed the picture at once.
            WindowEvent::MouseWheel { .. }
            | WindowEvent::MouseInput {
                state: ElementState::Pressed, ..
            } if claimed => {}

            WindowEvent::MouseWheel { delta, .. } => {
                let mut notches = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => lines,
                    MouseScrollDelta::PixelDelta(position) => position.y as f32 / PIXELS_PER_NOTCH,
                };
                if self.config.gestures.invert_wheel {
                    notches = -notches;
                }
                // Which gesture the wheel is depends on the setting, and Ctrl
                // always asks for the other one — so both are reachable
                // whichever way round the setting is.
                let gesture = match self.modifiers.control_key() {
                    true => self.config.gestures.wheel.modified(),
                    false => self.config.gestures.wheel,
                };
                match gesture {
                    Wheel::Zoom => {
                        // Anchored inside the pane the pointer is over: both
                        // pictures show the same part of the scene, so the
                        // point under the pointer stays put in both.
                        let (_, cursor) = self.under_pointer();
                        if let Some(shown) = self.shown.as_mut() {
                            shown.view.zoom_at_step(notches, cursor, self.config.gestures.zoom_step);
                            self.refresh();
                        }
                    }
                    // A notch is one image, whichever way the wheel reports
                    // its distance: a trackpad's fractional scroll should not
                    // fly through a folder.
                    Wheel::Step => match notches.partial_cmp(&0.0) {
                        Some(std::cmp::Ordering::Greater) => self.navigate(Step::Previous),
                        Some(std::cmp::Ordering::Less) => self.navigate(Step::Next),
                        _ => {}
                    },
                }
            }

            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => {
                    if self.begin_crop_drag() {
                        // A crop in progress owns the left button, the way the
                        // eyedropper does: the box is dragged with it, and
                        // panning the picture out from under a half-drawn
                        // frame would move the crop off what it was aimed at.
                    } else if self.picking {
                        // The eyedropper owns the left button while it is up:
                        // a click is what takes the colour, and panning the
                        // picture out from under the pointer mid-read would
                        // make the reading name a pixel nobody aimed at.
                        self.copy_reading();
                    } else {
                        // Which gesture this is depends on the modifier and on
                        // how far the pointer then goes, so the press only
                        // records where it happened. Panning still begins on
                        // the press itself: a pan that waited for a threshold
                        // would jump when it finally started.
                        self.pressed_at = Some(self.cursor);
                        self.dragging = pans(self.modifiers);
                    }
                }
                (MouseButton::Left, ElementState::Released) => {
                    if let Some(crop) = self.cropping.as_mut()
                        && crop.dragging()
                    {
                        crop.finish();
                        self.request_redraw();
                    }
                    self.dragging = false;
                    self.pressed_at = None;
                }
                (MouseButton::Right, ElementState::Pressed) => self.open_context_menu(),
                (MouseButton::Middle, ElementState::Pressed) if self.config.gestures.middle_toggles => {
                    self.reframe(Reframe::Toggle);
                }
                _ => {}
            },

            WindowEvent::CursorMoved { position, .. } => {
                let delta = ((position.x - self.cursor.x) as f32, (position.y - self.cursor.y) as f32);
                self.cursor = position;
                // Hidden for a slideshow, and back the moment it is reached for.
                self.show_cursor();
                // The toolbar comes back when the pointer reaches for it. egui
                // lays out in logical points, so the reveal band is measured
                // there too — on a scaled display the physical pixel count
                // would name a different strip of the window than the one the
                // toolbar occupies.
                if self.follow_pointer(Some(position)) {
                    self.request_redraw();
                }
                if self.picking && self.start.is_none() {
                    self.take_reading();
                    self.request_redraw();
                }
                if self.carry_crop_drag() {
                    self.request_redraw();
                }
                if self.dragging
                    && let Some(shown) = self.shown.as_mut()
                {
                    shown.view.pan(delta);
                    self.request_redraw();
                }

                // Ctrl and a left drag hands the picture to another window.
                // Checked after panning so the two can never both happen: the
                // press decided which this is, and `dragging` is false for a
                // drag out.
                if !self.dragging
                    && let Some(from) = self.pressed_at
                    && self.modifiers.control_key()
                    && crate::drag::far_enough((from.x, from.y), (position.x, position.y))
                {
                    self.pressed_at = None;
                    self.drag_out(from);
                }
            }

            WindowEvent::CursorLeft { .. } => {
                // A drag whose pointer has gone is a drag that is over. Left
                // holding, the box would jump to wherever the pointer came
                // back in.
                if let Some(crop) = self.cropping.as_mut()
                    && crop.dragging()
                {
                    crop.finish();
                }
                self.dragging = false;
                self.pressed_at = None;
                // A pointer that has left the window is not reaching for
                // anything, so the chrome goes away with it.
                if self.follow_pointer(None) {
                    self.request_redraw();
                }
            }

            // Collected rather than opened: the batch arrives as one event per
            // file and is answered once, in `about_to_wait`.
            WindowEvent::DroppedFile(path) => {
                self.hovering = false;
                self.dropped.take(path);
            }

            WindowEvent::HoveredFile(_) => {
                if !self.hovering {
                    self.hovering = true;
                    self.request_redraw();
                }
            }

            WindowEvent::HoveredFileCancelled => {
                if self.hovering {
                    self.hovering = false;
                    self.request_redraw();
                }
            }

            WindowEvent::RedrawRequested => self.redraw(event_loop),

            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The start screen is walked the way Explorer walks a grid of files, by
    /// the width the grid was actually drawn at.
    #[test]
    fn the_arrows_walk_the_grid_by_its_rows() {
        let step = |key: NamedKey, selected: usize| step_in_grid(&Key::Named(key), selected, 7, 3);
        // Seven tiles in rows of three: 0 1 2 / 3 4 5 / 6.
        assert_eq!(step(NamedKey::ArrowRight, 1), Some(2));
        assert_eq!(step(NamedKey::ArrowRight, 6), Some(6), "right past the last tile went somewhere");
        assert_eq!(step(NamedKey::ArrowLeft, 0), Some(0));
        assert_eq!(step(NamedKey::ArrowDown, 1), Some(4), "down did not move by a row");
        assert_eq!(step(NamedKey::ArrowDown, 5), Some(6), "down onto a short row did not land on its last tile");
        assert_eq!(step(NamedKey::ArrowDown, 6), Some(6), "down from the last row moved");
        assert_eq!(step(NamedKey::ArrowUp, 4), Some(1), "up did not move by a row");
        assert_eq!(step(NamedKey::ArrowUp, 2), Some(2), "up from the first row moved");
        assert_eq!(step(NamedKey::Home, 5), Some(0));
        assert_eq!(step(NamedKey::End, 0), Some(6));
        // A key that is not a direction is not a step.
        assert_eq!(step_in_grid(&Key::Named(NamedKey::Enter), 3, 7, 3), None);
        // And an empty screen has nowhere to go.
        assert_eq!(step_in_grid(&Key::Named(NamedKey::ArrowRight), 0, 0, 3), None);
    }

    #[test]
    fn over_a_picture_the_keyboard_starts_on_the_folder_before() {
        assert_eq!(first_tile(true, 5), 1);
        assert_eq!(first_tile(false, 5), 0, "a bare start skipped the newest folder");
        assert_eq!(first_tile(true, 1), 0, "a single tile was skipped");
        assert_eq!(first_tile(true, 0), 0);
    }

    /// A step to another picture closes the crop.
    ///
    /// The box is held in the *picture's* pixels, so one framed on a
    /// 6000-pixel photograph would land somewhere meaningless on the
    /// 800-pixel screenshot beside it — and `Enter` would crop that.
    ///
    /// Asserted on the source rather than by driving `show`, which needs a
    /// window, a renderer and a loader. That is a weaker test than running the
    /// code, and it is written that way on purpose: the alternative was no
    /// test at all for a defect that destroys a file. It fails if the reset is
    /// moved out of `show` or renamed.
    #[test]
    fn stepping_to_another_picture_closes_the_crop() {
        let source = include_str!("app.rs");
        let show = source.split("fn show(").nth(1).expect("app.rs has a `show`");
        // Up to the line that closes the method: four spaces and a brace,
        // which is where a method at this indentation ends.
        let body = show
            .split(
                "
    }
",
            )
            .next()
            .expect("a body");
        assert!(
            body.contains("self.cropping = None;"),
            "`show` no longer closes the crop, so a box framed on one picture would survive onto the next",
        );
    }

    /// Every key a toolbar hint names is the key that button actually asks
    /// for.
    ///
    /// Not merely "a key the viewer answers" — that was this gate's first
    /// shape and it was useless, which mutation showed straight away: putting
    /// the eyedropper's hint back to `(P)` left it green, because `P` is a key
    /// the viewer answers perfectly well. It just belongs to something else
    /// now. The property worth holding is that a button's text and a button's
    /// behaviour name the same key.
    ///
    /// That is what went wrong in v0.33: the eyedropper moved from `P` to `C`
    /// and the clipping zebra from `C` to `G`, both buttons went on printing
    /// the old letter, and all 616 tests stayed green. The action-to-key tests
    /// hold the wiring and never read the words.
    ///
    /// Read from the bar's own list since the buttons became data (v0.50).
    /// Before that the source was taken apart for its string literals, which
    /// is a gate that goes blind when the code is written another way.
    #[test]
    fn every_toolbar_hint_names_the_key_its_own_button_asks_for() {
        let hints = crate::interface::tests::hints();
        assert!(hints.len() >= 20, "only {} hints were read from the toolbar", hints.len());
        for (hint, action) in hints {
            let named = key_named_in(hint).unwrap_or_else(|| panic!("the hint {hint:?} names no key"));
            assert_eq!(named, plain(key_for(action)), "{hint:?} tells the user one key and its button presses another");
        }
    }

    /// The key in the brackets a hint ends with, and whether Ctrl is held.
    ///
    /// Shift arrives as the capital letter, which is how the viewer reads it
    /// and how `key_for` states it; without it a letter is answered in both
    /// cases, and the hints write `(R)` for a key `key_for` states as "r".
    fn key_named_in(hint: &str) -> Option<(bool, Key)> {
        let named = hint.trim_end().strip_suffix(')')?.rsplit_once('(')?.1;
        let (ctrl, named) = match named.strip_prefix("Ctrl+") {
            Some(rest) => (true, rest),
            None => (false, named),
        };
        let key = match named {
            "←" => Key::Named(NamedKey::ArrowLeft),
            "→" => Key::Named(NamedKey::ArrowRight),
            "F11" => Key::Named(NamedKey::F11),
            _ => match named.strip_prefix("Shift+") {
                Some(letter) => Key::Character(letter.to_uppercase().into()),
                None => Key::Character(named.to_lowercase().into()),
            },
        };
        Some((ctrl, key))
    }

    fn plain(press: Press) -> (bool, Key) {
        match press {
            Press::Bare(key) => (false, key),
            Press::Ctrl(key) => (true, key),
        }
    }

    /// A crop never lands on a file that is already there.
    ///
    /// This is the one thing in the crop that can destroy something: a name
    /// that already exists, written over without asking. The save box answers
    /// a collision by refusing, because a person typed that name; nobody typed
    /// this one, so it steps aside instead — and the stepping aside is what
    /// this holds down.
    #[test]
    fn a_crop_never_takes_a_name_that_is_already_used() {
        let folder = std::env::temp_dir().join("nitid-free-name-tests");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a sandbox to write into");

        // Nothing there yet: the plain name.
        let first = free_name(&folder, "photo", "jpg").expect("a free name");
        assert_eq!(first.file_name().unwrap(), "photo-crop.jpg");

        // Occupy it, and the next one, and the one after.
        for name in ["photo-crop.jpg", "photo-crop-2.jpg", "photo-crop-3.jpg"] {
            std::fs::write(folder.join(name), b"taken").expect("a file to write");
        }

        let next = free_name(&folder, "photo", "jpg").expect("a free name");
        assert_eq!(next.file_name().unwrap(), "photo-crop-4.jpg", "the crop would have overwritten a file");
        assert!(!next.exists(), "the name handed back is already in use");

        // Every name it can hand back is one nothing is using — the property
        // itself, rather than the particular numbering above.
        for stem in ["photo", "other"] {
            if let Some(candidate) = free_name(&folder, stem, "jpg") {
                assert!(!candidate.exists(), "{} is already in use", candidate.display());
            }
        }

        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A picture arriving with nothing before it is framed for itself.
    #[test]
    fn the_first_image_is_framed_for_itself() {
        let view = frame_arriving(None, (4000, 3000), (1000, 800), 1.0, false, Opening::Fit);
        assert_eq!(view.mode(), FitMode::Fit);
    }

    /// The zoom lock has to actually be consulted.
    ///
    /// Found by mutation: with the decision inline in `upload`, replacing the
    /// lock's condition with `false` passed all 316 tests and the whole gate.
    /// `carry_onto` had tests of its own, which proved what it computes and
    /// not that anything calls it.
    #[test]
    fn the_lock_decides_how_a_neighbour_is_framed() {
        let mut zoomed = View::new((4000, 3000), (1000, 800), 1.0);
        zoomed.zoom_to_at(3.0, (500.0, 400.0));

        let previous = || {
            Some(Previous {
                view: zoomed,
                fidelity: Fidelity::Full,
                same_file: false,
            })
        };

        // Locked: the neighbour arrives at the zoom the user set.
        let locked = frame_arriving(previous(), (4000, 3000), (1000, 800), 1.0, true, Opening::Fit);
        assert_eq!(locked.mode(), FitMode::Free, "the lock did not carry the framing");
        assert!((locked.scale() - 3.0).abs() < 0.01, "the neighbour came out at {}", locked.scale());

        // Unlocked: it is fitted, as a folder of unrelated pictures wants.
        let unlocked = frame_arriving(previous(), (4000, 3000), (1000, 800), 1.0, false, Opening::Fit);
        assert_eq!(unlocked.mode(), FitMode::Fit, "an unlocked neighbour kept the previous framing");
    }

    /// A thumbnail being replaced by its own full image keeps its framing —
    /// and the *next* file's thumbnail must not, which is what the path
    /// comparison is for. Without it a zoomed-in view would jump onto a
    /// different picture as though it were the same one.
    #[test]
    fn a_thumbnail_is_only_rebased_onto_the_file_it_stood_in_for() {
        let mut zoomed = View::new((400, 300), (1000, 800), 1.0);
        zoomed.zoom_to_at(4.0, (500.0, 400.0));

        let same = frame_arriving(
            Some(Previous {
                view: zoomed,
                fidelity: Fidelity::Thumbnail,
                same_file: true,
            }),
            (4000, 3000),
            (1000, 800),
            1.0,
            false,
            Opening::Fit,
        );
        assert_eq!(same.mode(), FitMode::Free, "the framing was thrown away when the full image arrived");

        let other = frame_arriving(
            Some(Previous {
                view: zoomed,
                fidelity: Fidelity::Thumbnail,
                same_file: false,
            }),
            (4000, 3000),
            (1000, 800),
            1.0,
            false,
            Opening::Fit,
        );
        assert_eq!(other.mode(), FitMode::Fit, "another file's thumbnail inherited this one's framing");
    }

    /// The opening setting decides how a picture with nothing to inherit is
    /// framed. Only that case: a framing carried by the lock, or rebased from
    /// a thumbnail, is a framing someone already chose.
    #[test]
    fn the_opening_setting_frames_a_fresh_picture() {
        let fitted = frame_arriving(None, (4000, 3000), (1000, 800), 1.0, false, Opening::Fit);
        assert_eq!(fitted.mode(), FitMode::Fit);

        let actual = frame_arriving(None, (4000, 3000), (1000, 800), 1.0, false, Opening::Actual);
        assert_eq!(actual.mode(), FitMode::Actual, "the setting asked for 100% and did not get it");
        assert!((actual.scale() - 1.0).abs() < 0.001, "100% came out at {}", actual.scale());

        // The lock still wins: it carries a framing that was chosen, and the
        // opening setting is only about a picture with none.
        let carried = frame_arriving(
            Some(Previous {
                view: {
                    let mut view = View::new((400, 300), (1000, 800), 1.0);
                    view.zoom_to_at(2.0, (500.0, 400.0));
                    view
                },
                fidelity: Fidelity::Full,
                same_file: false,
            }),
            (4000, 3000),
            (1000, 800),
            1.0,
            true,
            Opening::Actual,
        );
        assert_eq!(carried.mode(), FitMode::Free, "the opening setting overrode the zoom lock");
    }

    /// The picture on screen written again on disk arrives as the same file,
    /// whole, and is looked at where it was being looked at — a person who
    /// zoomed in to check an edit wants to see the edit there. A neighbour
    /// arriving the same way, without the lock, is still fitted.
    #[test]
    fn the_same_file_written_again_keeps_its_framing() {
        let mut zoomed = View::new((4000, 3000), (1000, 800), 1.0);
        zoomed.zoom_to_at(3.0, (500.0, 400.0));
        let previous = |same_file| {
            Some(Previous {
                view: zoomed,
                fidelity: Fidelity::Full,
                same_file,
            })
        };

        let again = frame_arriving(previous(true), (4000, 3000), (1000, 800), 1.0, false, Opening::Fit);
        assert_eq!(again.mode(), FitMode::Free, "the picture written again was fitted afresh");
        assert!((again.scale() - 3.0).abs() < 0.01, "the zoom moved to {}", again.scale());

        let neighbour = frame_arriving(previous(false), (4000, 3000), (1000, 800), 1.0, false, Opening::Fit);
        assert_eq!(neighbour.mode(), FitMode::Fit);
    }

    /// A folder being written to is read once it goes quiet, and a folder
    /// that never goes quiet is read anyway, every so often.
    #[test]
    fn a_changing_folder_is_read_once_quiet_but_not_never() {
        let start = Instant::now();
        // One change: read a quarter-second after it.
        assert_eq!(rescan_at(start, start), start + FOLDER_QUIET);
        // A run of changes pushes the reading on...
        let later = start + Duration::from_millis(900);
        assert_eq!(rescan_at(start, later), later + FOLDER_QUIET);
        // ...but not past the patience: a long copy is read while it goes on.
        let much_later = start + Duration::from_secs(10);
        assert_eq!(rescan_at(start, much_later), start + FOLDER_PATIENCE);
    }

    /// Not following, an arrival is named with the key that would have put it
    /// up; following, it is said to wait for the box in front of it.
    #[test]
    fn an_arrival_not_put_up_is_named() {
        let one = [PathBuf::from("out").join("cat.png")];
        assert_eq!(arrivals_message(&one, false), "new: cat.png (N follows the folder)");
        assert_eq!(arrivals_message(&one, true), "new: cat.png — up once this is closed");
        let three = [PathBuf::from("a.png"), PathBuf::from("b.png"), PathBuf::from("c.png")];
        assert_eq!(arrivals_message(&three, false), "3 new pictures (N follows the folder)");
    }

    /// Even under the lock, a file's own full image replaces its thumbnail by
    /// rebasing rather than by carrying: the two are the same picture, and
    /// carrying would re-derive the framing from a fraction instead of
    /// keeping it exactly.
    #[test]
    fn the_lock_does_not_disturb_a_thumbnail_becoming_its_own_image() {
        let mut zoomed = View::new((400, 300), (1000, 800), 1.0);
        zoomed.zoom_to_at(4.0, (500.0, 400.0));
        zoomed.pan((80.0, 0.0));

        let framed = frame_arriving(
            Some(Previous {
                view: zoomed,
                fidelity: Fidelity::Thumbnail,
                same_file: true,
            }),
            (4000, 3000),
            (1000, 800),
            1.0,
            true,
            Opening::Fit,
        );
        // Rebasing keeps the picture the same size on screen: a thumbnail at
        // 4x becomes the full image at 0.4x, ten times smaller in pixels.
        assert!((framed.scale() - 0.4).abs() < 0.01, "the swap moved the picture: {}", framed.scale());
    }

    /// A redraw must not earn another layout, or the viewer never sleeps.
    ///
    /// Measured, not reasoned: letting it through ran at 573 layouts in three
    /// seconds on a still picture. The fix for the dead toolbar buttons
    /// introduced exactly this, and a hands-on run caught it — a still image
    /// costing nothing is a promise from v0.12.0.
    #[test]
    fn a_redraw_does_not_earn_another_layout() {
        // Real input, which is what should earn one. `Focused` stands for it
        // here because a pointer event needs a `DeviceId`, which only the
        // event loop can make.
        assert!(
            earns_a_layout(true, &WindowEvent::Focused(true)),
            "real input earned no layout, so the toolbar would not answer",
        );

        // The redraw egui asks for in answer to the last one.
        assert!(
            !earns_a_layout(true, &WindowEvent::RedrawRequested),
            "a redraw earned another layout, which is the loop that spent the idle promise",
        );

        // And an event egui does not want a frame for earns nothing either.
        assert!(!earns_a_layout(false, &WindowEvent::RedrawRequested));
        assert!(!earns_a_layout(false, &WindowEvent::Focused(true)));
    }

    /// A press on a toolbar button changes no status, and must still get a
    /// frame laid out for it.
    ///
    /// This is the defect that shipped in v0.17.0: the interface was laid out
    /// only when its own digest moved, and a click moves nothing in it. The
    /// button drew and did nothing. Found by hand, not by 316 tests, and the
    /// reason the condition lives in a function that can be asked.
    #[test]
    fn pending_input_earns_a_frame_even_when_nothing_else_changed() {
        // The settled case: a picture up, nothing moving, nobody touching it.
        assert!(!worth_laying_out(false, false, false, true), "an idle viewer laid out a frame for nothing");

        // Each reason on its own earns one.
        assert!(worth_laying_out(true, false, false, true), "a changed status did not earn a frame");
        assert!(worth_laying_out(false, true, false, true), "a fading toast did not earn a frame");
        assert!(
            worth_laying_out(false, false, true, true),
            "a press earned no frame, so a toolbar button would draw and do nothing",
        );

        // And with nothing drawn yet, there is always a first frame.
        assert!(worth_laying_out(false, false, false, false), "the first frame was skipped");
    }

    /// A click on the toolbar leaves a frame owed, and the frame that answers
    /// it must not be the last one.
    ///
    /// The defect, reported from a hands-on run of v0.27.0: click the gear on
    /// a freshly opened viewer and the settings never appear — until the
    /// pointer moves, after which they behave for the rest of the session.
    ///
    /// The sequence is what makes it happen, and it is what this walks:
    ///
    /// 1. the click arrives as input, so a frame is pending;
    /// 2. that frame is laid out — and laying out **consumes** the pending
    ///    flag — and the button is answered inside it;
    /// 3. answering it opens a window, which moves the digest, so a frame is
    ///    laid out for it: the one egui uses to *measure* the window;
    /// 4. placing the window needs one more, and by now the digest has settled
    ///    and nothing is pending — so unless step 3 asked, none comes.
    ///
    /// A keypress never showed this, because the key event is itself input and
    /// raises the flag again at step 3.
    #[test]
    fn the_frame_that_answers_a_click_is_not_the_last_one() {
        // 1-2: a click is pending, and the frame it earns is laid out.
        let mut pending = true;
        assert!(worth_laying_out(false, false, pending, true), "the click earned no frame");
        pending = false; // `lay_out_interface` clears it before laying out.

        // 3: the action opened something, which moved the digest.
        assert!(worth_laying_out(true, false, pending, true), "the opening was not drawn");

        // 4: this is the frame that has to exist, and the only thing that can
        // ask for it is the handler that acted. With the digest settled and
        // nothing pending, the answer is no — which is the defect.
        assert!(
            !worth_laying_out(false, false, false, true),
            "this test no longer describes the viewer: an idle frame is being laid out",
        );

        // So a frame has to be asked for. **How many** is not settled here,
        // and that is the limit of this test: it says the gate lets an asked
        // frame through, not that the right number was asked for. v0.27.1
        // asked for one where two were due and this stayed green while the
        // panel was invisible on a real screen.
        //
        // What holds that shut is
        // `interface::tests::a_panel_opened_by_a_button_finishes_without_further_input`,
        // which drives real layouts and lets egui say when it has finished.
        assert!(
            worth_laying_out(false, false, true, true),
            "a frame asked for after acting was refused, so a window would never be placed",
        );
    }

    /// A quarter turn exchanges what the picture presents; a half turn does
    /// not, and must leave the framing where the user put it.
    ///
    /// Found by mutation: inverting this condition inside `turn` passed every
    /// test and the whole gate, because the method needs a renderer and an
    /// image on screen and nothing can call it.
    #[test]
    fn only_a_quarter_turn_changes_the_shape_a_picture_presents() {
        let size = (4000, 3000);

        // Upright to a quarter turn: the axes exchange.
        assert_eq!(
            size_after_turn(size, Orientation::Normal, Orientation::Rotate90),
            Some((3000, 4000)),
            "a quarter turn did not exchange the axes",
        );
        // A quarter turn onward from there: they exchange back.
        assert_eq!(size_after_turn((3000, 4000), Orientation::Rotate90, Orientation::Rotate180), Some((4000, 3000)));

        // A half turn presents the same rectangle, so the framing stands.
        assert_eq!(
            size_after_turn(size, Orientation::Normal, Orientation::Rotate180),
            None,
            "a half turn reframed a picture whose shape did not change",
        );
        assert_eq!(size_after_turn(size, Orientation::Rotate90, Orientation::Rotate270), None);

        // And no turn at all changes nothing.
        assert_eq!(size_after_turn(size, Orientation::Normal, Orientation::Normal), None);
    }

    /// Four quarter turns bring the picture back to the shape it started as,
    /// which is what stops a series of turns from drifting.
    #[test]
    fn four_turns_return_the_shape_it_started_with() {
        let mut size = (4000, 3000);
        let mut orientation = Orientation::Normal;
        for _ in 0..4 {
            let next = orientation.turned(true);
            if let Some(turned) = size_after_turn(size, orientation, next) {
                size = turned;
            }
            orientation = next;
        }
        assert_eq!(size, (4000, 3000), "the shape drifted over four turns");
        assert_eq!(orientation, Orientation::Normal);
    }

    /// Every action there is.
    ///
    /// Held against the enum by a match below rather than written out and
    /// trusted: a hand-kept list is one an added action is forgotten from, and
    /// the two tests over it would then pass while saying nothing about the
    /// new button. Adding a variant now fails to compile until it is listed.
    const EVERY_ACTION: [Action; 29] = [
        Action::Previous,
        Action::Next,
        Action::ZoomOut,
        Action::ZoomIn,
        Action::Fit,
        Action::Actual,
        Action::TurnLeft,
        Action::TurnRight,
        Action::Backdrop,
        Action::Lock,
        Action::Info,
        Action::Histogram,
        Action::Clipping,
        Action::Pick,
        Action::Passport,
        Action::FullScreen,
        Action::Keys,
        Action::Settings,
        Action::Keep,
        Action::Reject,
        Action::Filter,
        Action::Compare,
        Action::Blink,
        Action::CopyPassport,
        Action::Recent,
        Action::Slideshow,
        Action::Shuffle,
        Action::Display,
        Action::Print,
    ];

    /// What makes `EVERY_ACTION` exhaustive: this match has no catch-all, so a
    /// new variant stops the build here, and the assertion catches one that
    /// was added to the enum and to this match but not to the list.
    #[test]
    fn every_action_is_in_the_list_the_tests_walk() {
        for action in EVERY_ACTION {
            // The arms exist to be exhaustive; what they map to is unused.
            let _ = match action {
                Action::Previous => 0,
                Action::Next => 1,
                Action::ZoomOut => 2,
                Action::ZoomIn => 3,
                Action::Fit => 4,
                Action::Actual => 5,
                Action::TurnLeft => 6,
                Action::TurnRight => 7,
                Action::Backdrop => 8,
                Action::Lock => 9,
                Action::Info => 10,
                Action::Histogram => 11,
                Action::Clipping => 12,
                Action::Pick => 13,
                Action::Passport => 14,
                Action::FullScreen => 15,
                Action::Keys => 16,
                Action::Settings => 17,
                Action::Keep => 18,
                Action::Reject => 19,
                Action::Filter => 20,
                Action::Compare => 21,
                Action::Blink => 22,
                Action::CopyPassport => 23,
                Action::Recent => 24,
                Action::Slideshow => 25,
                Action::Shuffle => 26,
                Action::Display => 27,
                Action::Print => 28,
            };
        }

        // Every variant appears once: a list with a duplicate would be the
        // right length while leaving an action unwalked.
        let mut seen: Vec<String> = EVERY_ACTION.iter().map(|action| format!("{action:?}")).collect();
        seen.sort();
        let before = seen.len();
        seen.dedup();
        assert_eq!(seen.len(), before, "an action is listed twice, so another one is missing");
    }

    /// Every action the toolbar offers has to resolve to a key the viewer
    /// actually answers.
    ///
    /// Found by mutation: with the button wired straight to its own `match`,
    /// swapping two arms — the back button stepping forward — passed every
    /// test and the whole gate. The button now names a key instead, and this
    /// is what stops it naming one that does nothing.
    #[test]
    fn every_toolbar_action_names_a_key_the_viewer_answers() {
        for action in EVERY_ACTION {
            let press = key_for(action);
            assert!(answered(&press), "the toolbar's {action:?} asks for {press:?}, which the viewer ignores");
        }
    }

    /// Two buttons meaning the same key would be two buttons doing the same
    /// thing, and one of them would be wrong.
    #[test]
    fn no_two_toolbar_actions_mean_the_same_key() {
        let actions = EVERY_ACTION;
        for (index, action) in actions.iter().enumerate() {
            for other in &actions[index + 1..] {
                assert_ne!(
                    format!("{:?}", key_for(*action)),
                    format!("{:?}", key_for(*other)),
                    "{action:?} and {other:?} both press the same key",
                );
            }
        }
    }

    /// The difference the whole feature turns on: an unset **digit** key says
    /// so, while an unset **editor** asks Windows.
    ///
    /// Both are "nothing in the settings", and treating them alike is the
    /// mistake that compiles: swap them and `E` starts saying "no program set"
    /// on a fresh installation — where it is the one key that must work — while
    /// `Alt+7` silently opens the picture in whatever edits it.
    #[test]
    fn an_unset_editor_asks_windows_but_an_unset_digit_says_so() {
        let programs = crate::config::Programs::default();

        assert_eq!(
            program_for(&programs, None),
            Chosen::AskWindows,
            "the editor key with nothing set did not fall back to the program Windows registered",
        );
        assert_eq!(
            program_for(&programs, Some(7)),
            Chosen::Unset(7),
            "a digit key with nothing set did not report itself as unset",
        );
    }

    /// A program that is set is the one that starts, for either kind of key.
    #[test]
    fn a_program_that_is_set_is_the_one_chosen() {
        let mut commands: [PathBuf; crate::config::PROGRAMS] = Default::default();
        commands[2] = PathBuf::from("C:/tools/third.exe");
        let programs = crate::config::Programs {
            commands,
            editor: PathBuf::from("C:/tools/editor.exe"),
        };

        assert_eq!(program_for(&programs, None), Chosen::Named(PathBuf::from("C:/tools/editor.exe")));
        assert_eq!(program_for(&programs, Some(3)), Chosen::Named(PathBuf::from("C:/tools/third.exe")));
        // And the keys either side of it are still unset: an off-by-one here
        // would open the wrong program, which is worse than opening none.
        assert_eq!(program_for(&programs, Some(2)), Chosen::Unset(2));
        assert_eq!(program_for(&programs, Some(4)), Chosen::Unset(4));
    }

    /// Alt and Ctrl name the same digits but must not mean the same thing:
    /// the programs took a modifier of their own precisely so that sorting
    /// keeps the gesture it has had since v0.27.0.
    #[test]
    fn the_programs_and_the_sorting_folders_are_separate_settings() {
        let mut config = Config::default();
        config.sorting.folders[0] = PathBuf::from("C:/keep");
        // Clippy is right about the pattern in general; here the point is
        // that one field of a default config is set and the rest is not.

        assert_eq!(config.sorting.folder(1), Some(Path::new("C:/keep")));
        assert_eq!(
            program_for(&config.programs, Some(1)),
            Chosen::Unset(1),
            "a sorting folder set for Ctrl+1 also bound Alt+1 to a program",
        );
    }

    /// `handled` is written from the same arms as `handle_key` and would drift
    /// if nothing held it down: every key the sheet advertises must be one.
    ///
    /// The single-character keys are read **from the sheet** rather than
    /// listed here. A hand-written list is a list that a key added to the
    /// sheet quietly escapes: `E` was added in v0.28.0 and this test passed
    /// without ever asking about it, which is the whole failure this now
    /// prevents. Named keys stay written out below, because a sheet entry
    /// like "Del" or "F11" has no mechanical route to a `NamedKey`.
    #[test]
    fn the_keys_the_sheet_advertises_are_all_answered() {
        // Every entry that is one bare character: no modifier, no range, no
        // word. Those are exactly the ones `handled` must answer.
        let bare: Vec<&str> = crate::interface::KEYS
            .iter()
            .map(|(key, _)| *key)
            .filter(|key| key.chars().count() == 1 && !key.contains('+'))
            .collect();
        assert!(
            bare.len() >= 12,
            "only {} bare keys were read from the sheet ({bare:?}), so this stopped reading it",
            bare.len(),
        );
        for key in bare {
            assert!(handled(&Key::Character(key.into())), "the key sheet lists {key}, which the viewer ignores",);
        }

        for key in [
            Key::Named(NamedKey::ArrowLeft),
            Key::Named(NamedKey::ArrowRight),
            Key::Named(NamedKey::Home),
            Key::Named(NamedKey::End),
            Key::Named(NamedKey::Space),
            Key::Named(NamedKey::F11),
            Key::Named(NamedKey::Escape),
            Key::Named(NamedKey::ArrowUp),
            Key::Named(NamedKey::ArrowDown),
            Key::Character("0".into()),
            Key::Character("1".into()),
            Key::Character("+".into()),
            Key::Character("-".into()),
            Key::Character("?".into()),
            Key::Character("l".into()),
            Key::Character("r".into()),
            Key::Character("R".into()),
            Key::Character("b".into()),
            Key::Character("i".into()),
            Key::Character("z".into()),
            Key::Character("h".into()),
            Key::Character("c".into()),
            Key::Character("p".into()),
            Key::Character("k".into()),
        ] {
            assert!(handled(&key), "the key sheet lists {key:?}, which the viewer ignores");
        }

        // And a key nobody claims is not answered, or this would pass on a
        // `handled` that always says yes.
        assert!(!handled(&Key::Character("q".into())), "an unclaimed key was reported as answered");
        assert!(!handled(&Key::Named(NamedKey::Tab)));
    }

    /// The thing this stage could most easily get wrong: `Ctrl+C` and `C` are
    /// different keys to a person, and a viewer that confused them would
    /// toggle the clipping zebra when asked to copy the picture.
    #[test]
    fn a_chord_is_not_the_bare_key() {
        assert_eq!(chord_for(&Key::Character("c".into())), Some(Chord::CopyPicture));
        // The same key without Ctrl is the zebra, which `handled` answers and
        // `chord_for` is never asked about — the two paths are separate, and
        // this is what says so.
        assert!(handled(&Key::Character("c".into())), "the bare key lost its own meaning");

        assert_eq!(chord_for(&Key::Character("v".into())), Some(Chord::Paste));
        // Shift arrives as the capital letter.
        assert_eq!(chord_for(&Key::Character("C".into())), Some(Chord::CopyPath));
    }

    /// A chord nobody claims does nothing, rather than falling through to the
    /// key handler and doing something unrelated.
    #[test]
    fn an_unclaimed_chord_does_nothing() {
        for key in [
            Key::Character("z".into()),
            Key::Character("h".into()),
            Key::Character("1".into()),
            Key::Named(NamedKey::ArrowRight),
        ] {
            assert_eq!(chord_for(&key), None, "{key:?} was taken for a chord");
        }
    }

    /// Copying the picture and copying the path are different things, and the
    /// only difference in the key is Shift. Getting them the wrong way round
    /// would put a path where a picture was wanted.
    #[test]
    fn shift_is_what_separates_the_two_copies() {
        assert_eq!(chord_for(&Key::Character("c".into())), Some(Chord::CopyPicture));
        assert_eq!(chord_for(&Key::Character("C".into())), Some(Chord::CopyPath));
        assert_ne!(
            chord_for(&Key::Character("c".into())),
            chord_for(&Key::Character("C".into())),
            "Shift made no difference",
        );
    }

    /// A letter key means its letter on any layout: `N` pressed on a Russian
    /// layout arrives as `т`, and in a session with no layout as no character
    /// at all — both are read by the key's place. Shift makes the capital,
    /// which is what tells `w` from `W`.
    #[test]
    fn a_letter_key_means_its_letter_on_any_layout() {
        use winit::keyboard::{KeyCode, NativeKey, PhysicalKey};

        let n = PhysicalKey::Code(KeyCode::KeyN);
        assert_eq!(latin_key(&Key::Character("т".into()), &n, false), Key::Character("n".into()));
        assert_eq!(latin_key(&Key::Character("Т".into()), &n, true), Key::Character("N".into()));
        assert_eq!(latin_key(&Key::Unidentified(NativeKey::Windows(0x4E)), &n, false), Key::Character("n".into()));
        // What a Latin layout types is taken as typed — on AZERTY the key in
        // the place of Q types `a`, and `a` is what the person meant.
        assert_eq!(
            latin_key(&Key::Character("a".into()), &PhysicalKey::Code(KeyCode::KeyQ), false),
            Key::Character("a".into())
        );
        // A non-letter key is left as it came: `?` is typed with Shift on one
        // layout and on another key on the next.
        assert_eq!(
            latin_key(&Key::Character("?".into()), &PhysicalKey::Code(KeyCode::Digit7), true),
            Key::Character("?".into())
        );
        assert_eq!(
            latin_key(&Key::Named(NamedKey::ArrowLeft), &PhysicalKey::Code(KeyCode::ArrowLeft), false),
            Key::Named(NamedKey::ArrowLeft)
        );
        // The settings' key is a comma, and on a Russian layout a letter is on
        // it; with Shift it is another key altogether.
        let comma = PhysicalKey::Code(KeyCode::Comma);
        assert_eq!(latin_key(&Key::Character("б".into()), &comma, false), Key::Character(",".into()));
        assert_eq!(latin_key(&Key::Character("Б".into()), &comma, true), Key::Character("Б".into()));
        // And the Russian layout's letters reach the arms that answer them.
        assert!(handled(&latin_key(&Key::Character("м".into()), &PhysicalKey::Code(KeyCode::KeyV), false)));
    }

    /// The key sheet advertises the chords, so they have to be ones the viewer
    /// answers — the same rule the plain keys are held to, which is what stops
    /// the sheet promising something that does nothing.
    ///
    /// Two kinds of chord are answered by two different routes, and both are
    /// checked here: the letters go through `chord_for` on the character, and
    /// the digits through `digit_key` on the physical key. A gate that
    /// knew only the first would have gone green while `Ctrl+1` did nothing.
    ///
    /// `Ctrl+Drag` and `Ctrl+Wheel` are deliberately excluded: they are
    /// gestures of the mouse, not chords of the keyboard, and there is no key
    /// to answer. The sheet lists them because a function nobody can see is a
    /// function nobody finds, which is the rule the whole sheet exists for.
    #[test]
    fn every_chord_the_sheet_advertises_is_answered() {
        use winit::keyboard::{KeyCode, PhysicalKey};

        // Alt as well as Ctrl. Filtering on "Ctrl+" alone is what let
        // `Alt+1-9` onto the sheet in v0.28.0 without this gate asking a
        // single question about it.
        let advertised: Vec<&str> = crate::interface::KEYS
            .iter()
            .map(|(key, _)| *key)
            .filter(|key| (key.starts_with("Ctrl+") || key.starts_with("Alt+")) && !key.contains("Drag") && !key.contains("Wheel"))
            .collect();
        assert_eq!(advertised.len(), 14, "the sheet lists {advertised:?}, which is not the fourteen chords");

        // What each letter chord answers with, so two rows of the sheet
        // cannot quietly be the same key. Until v0.30.0 `chord_for` matched
        // `"s" | "S"`, which made Ctrl+Shift+S a silent synonym for Ctrl+S:
        // the sheet could have advertised both, and asking only whether each
        // is answered would have said yes to both.
        let mut answers: Vec<(&str, Chord)> = Vec::new();

        for key in advertised {
            let named = key.rsplit('+').next().expect("a chord names a key");

            // A range of digits — "1-9" — is answered by the physical key,
            // and every digit in it has to be, not just the ends.
            if named == "1-9" {
                for (digit, code) in [
                    (1, KeyCode::Digit1),
                    (2, KeyCode::Digit2),
                    (3, KeyCode::Digit3),
                    (4, KeyCode::Digit4),
                    (5, KeyCode::Digit5),
                    (6, KeyCode::Digit6),
                    (7, KeyCode::Digit7),
                    (8, KeyCode::Digit8),
                    (9, KeyCode::Digit9),
                ] {
                    assert_eq!(
                        digit_key(&PhysicalKey::Code(code)),
                        Some(digit),
                        "the key sheet lists {key}, and {digit} is not answered",
                    );
                }
                // And the keys the sheet does not promise stay unclaimed: `0`
                // fits the picture to the window, and taking it here would be
                // the very thing the modifier was chosen to avoid.
                assert_eq!(digit_key(&PhysicalKey::Code(KeyCode::Digit0)), None, "{key} took the 0 that fits the picture");
                continue;
            }

            // The letter at the end of the chord, and whether Shift is in it.
            let shifted = key.contains("Shift");
            let character = if shifted { named.to_uppercase() } else { named.to_lowercase() };

            // A chord with both modifiers is reached by a different branch of
            // the dispatch and answered by a different function, so it is
            // asked of that one. Asking `chord_for` would be asking the wrong
            // question and getting a wrong yes: it answers on the letter
            // alone and knows nothing about Alt.
            if key.starts_with("Ctrl+") && key.contains("Alt+") {
                assert!(
                    double_chord_for(&Key::Character(character.as_str().into())).is_some(),
                    "the key sheet lists {key}, which the viewer ignores",
                );
                continue;
            }

            let answer = chord_for(&Key::Character(character.as_str().into()));
            let answer = answer.unwrap_or_else(|| panic!("the key sheet lists {key}, which the viewer ignores"));

            if let Some((first, _)) = answers.iter().find(|(_, seen)| *seen == answer) {
                panic!("the key sheet lists {first} and {key} separately, and the viewer answers both with {answer:?}");
            }
            answers.push((key, answer));
        }
    }

    /// `Ctrl+Alt+C` must not also be `Ctrl+C`.
    ///
    /// The dispatch, not the lookup, is where this can go wrong: `chord_for`
    /// is asked about a letter and would happily answer `CopyPicture` for a
    /// "c" that arrived with Alt held too. What keeps them apart is the order
    /// of the branches — both modifiers are tested before either alone — and
    /// that is what this holds down.
    #[test]
    fn holding_both_modifiers_does_not_also_copy_the_plain_way() {
        use winit::keyboard::ModifiersState;

        // `route_for` is the function the dispatch itself calls, not a copy of
        // its condition: deleting the two-modifier branch changes this answer.
        assert_eq!(route_for(ModifiersState::CONTROL | ModifiersState::ALT), Route::DoubleChord);
        assert_eq!(double_chord_for(&Key::Character("c".into())), Some(DoubleChord::CopyForSending));

        // And every other combination still goes where it went before, so the
        // new branch did not take an old key with it.
        assert_eq!(route_for(ModifiersState::CONTROL), Route::Chord);
        assert_eq!(chord_for(&Key::Character("c".into())), Some(Chord::CopyPicture));
        assert_eq!(route_for(ModifiersState::ALT), Route::Program);
        assert_eq!(route_for(ModifiersState::empty()), Route::Bare);
        // Shift is not a route of its own: Ctrl+Shift is still a chord.
        assert_eq!(route_for(ModifiersState::CONTROL | ModifiersState::SHIFT), Route::Chord);
    }

    /// The number pad answers too — someone sorting with one hand is using it
    /// — and it names the same folders as the digit row.
    #[test]
    fn the_number_pad_names_the_same_folders() {
        use winit::keyboard::{KeyCode, PhysicalKey};

        assert_eq!(digit_key(&PhysicalKey::Code(KeyCode::Numpad1)), Some(1));
        assert_eq!(digit_key(&PhysicalKey::Code(KeyCode::Numpad9)), Some(9));
        assert_eq!(digit_key(&PhysicalKey::Code(KeyCode::Numpad0)), None);
    }

    /// A key that is not a digit is not a folder, whatever character it makes.
    ///
    /// This is what the physical key buys: `Ctrl+Shift+1` delivers "!" on a US
    /// layout and something else again on others, and none of those characters
    /// may be mistaken for a digit — nor a real "!" for a sorting key.
    #[test]
    fn only_the_digit_keys_sort() {
        use winit::keyboard::{KeyCode, PhysicalKey};

        for code in [KeyCode::KeyA, KeyCode::F1, KeyCode::Minus, KeyCode::Backquote] {
            assert_eq!(digit_key(&PhysicalKey::Code(code)), None, "{code:?} named a folder");
        }
    }

    /// A drop of several files is several files.
    ///
    /// This is the whole reason the batch exists. winit delivers one event per
    /// dropped file, so a handler that opened each as it arrived would rescan
    /// the folder once per file and end up showing the last one alone — which
    /// is what selecting five files and dropping them is meant not to do.
    #[test]
    fn a_drop_of_several_files_is_answered_as_one() {
        let mut dropped = Dropped::default();
        for name in ["a.jpg", "b.png", "c.webp"] {
            dropped.take(PathBuf::from(name));
        }

        let batch = dropped.finish();
        assert_eq!(batch.len(), 3, "the drop came apart into {} openings", batch.len());
        assert_eq!(batch[0], PathBuf::from("a.jpg"), "the batch is not in the order the files arrived");
    }

    /// The batch is emptied by being answered, so the next drop is its own.
    ///
    /// Without this a second drop would open the first drop's files again
    /// alongside its own, and the folder would grow with every drop.
    #[test]
    fn a_finished_drop_leaves_nothing_for_the_next_one() {
        let mut dropped = Dropped::default();
        dropped.take(PathBuf::from("a.jpg"));
        assert_eq!(dropped.finish().len(), 1);

        assert!(dropped.finish().is_empty(), "the files of one drop were left waiting for the next");

        dropped.take(PathBuf::from("b.png"));
        assert_eq!(dropped.finish(), vec![PathBuf::from("b.png")], "a later drop carried the earlier one's files");
    }

    /// The sheet's mouse gestures are the ones the viewer actually answers.
    ///
    /// The chord test above cannot cover these — there is no key to feed
    /// `chord_for` — so the promise is held here instead: the sheet says a
    /// bare drag pans and Ctrl and a drag hands the picture over, and the
    /// press handler has to agree about which is which. Without this the
    /// sheet could advertise a gesture nothing implements, which is exactly
    /// what it exists to prevent.
    #[test]
    fn the_sheets_mouse_gestures_are_the_ones_the_viewer_answers() {
        let gestures: Vec<&str> = crate::interface::KEYS.iter().map(|(key, _)| *key).filter(|key| key.contains("Drag")).collect();
        assert_eq!(gestures, ["Drag", "Ctrl+Drag"], "the sheet's drag gestures changed");

        // Which one a press begins is decided by the modifier, and the two are
        // exclusive: panning and handing the picture over at once would drag
        // the picture out from under the pointer that is aiming it.
        assert!(pans(winit::keyboard::ModifiersState::empty()), "a bare drag does not pan");
        assert!(
            !pans(winit::keyboard::ModifiersState::CONTROL),
            "Ctrl and a drag panned as well as handing the picture over"
        );
    }

    /// The loupe is the one key answered on the way up as well as on the way
    /// down, and the two have to name the same key or it would stick down:
    /// pressed with one spelling, released with another, and nothing left to
    /// let go of.
    #[test]
    fn the_loupe_is_recognised_on_the_press_and_on_the_release() {
        for key in [Key::Character("z".into()), Key::Character("Z".into())] {
            assert!(handled(&key), "the loupe's {key:?} is not answered on the press");
            assert!(is_loupe(&key), "the loupe's {key:?} is not recognised on the release");
        }

        // And nothing else is taken for it, or an unrelated key coming up
        // would drop a loupe somebody was holding.
        for key in [
            Key::Character("i".into()),
            Key::Character("h".into()),
            Key::Character("1".into()),
            Key::Named(NamedKey::Space),
        ] {
            assert!(!is_loupe(&key), "{key:?} was taken for the loupe");
        }
    }

    /// The redraw has to be worth its cost: a wheel gesture passes through
    /// many sizes, and rasterising at each one would spend the whole zoom in
    /// the rasteriser rather than showing the picture.
    #[test]
    fn a_small_change_in_size_does_not_redraw_a_vector_image() {
        assert!(!worth_redrawing(400, 400), "the same size asked for a redraw");
        assert!(!worth_redrawing(400, 420), "a nudge asked for a redraw");
        assert!(!worth_redrawing(400, 380), "a nudge asked for a redraw");
    }

    /// A deliberate zoom must redraw, or the format's whole advantage is lost:
    /// the picture would blur exactly where it promises a clean edge.
    #[test]
    fn a_real_zoom_redraws_a_vector_image() {
        assert!(worth_redrawing(400, 800), "doubling the size did not redraw");
        assert!(worth_redrawing(400, 200), "halving the size did not redraw");
    }

    /// The first rasterisation may be tiny, and dividing by it must not blow
    /// up on a degenerate size.
    #[test]
    fn a_degenerate_size_is_handled_rather_than_dividing_by_zero() {
        assert!(worth_redrawing(0, 100));
        assert!(!worth_redrawing(1, 1));
    }

    /// A vector picture turned on its side is drawn upright, for the size it
    /// takes on its side, and one past the raster's cap is drawn once.
    #[test]
    fn a_vector_is_drawn_for_the_way_it_is_turned_and_once_past_the_cap() {
        assert_eq!(raster_for((400.0, 200.0), Orientation::Normal, (100, 50)), Some((400, 200)));
        assert_eq!(raster_for((200.0, 400.0), Orientation::Rotate90, (100, 50)), Some((400, 200)));
        assert_eq!(raster_for((200.0, 400.0), Orientation::Rotate90, (400, 200)), None);

        let capped = raster_for((40_000.0, 20_000.0), Orientation::Normal, (400, 200)).expect("it is worth drawing larger");
        assert_eq!(raster_for((80_000.0, 40_000.0), Orientation::Normal, capped), None);
    }

    /// A standard-range surface is never polled.
    ///
    /// This is what keeps the idle promise: on an SDR display — where the
    /// viewer spends most of its life — the loop sleeps until the user acts,
    /// exactly as it did before HDR existed. The other direction needs no
    /// poll because turning HDR *on* reaches the window as `Focused(true)`.
    #[test]
    fn a_standard_range_surface_is_left_alone() {
        let now = Instant::now();

        assert!(!display_check_due(false, None, now));
        assert!(!display_check_due(false, Some(now - Duration::from_secs(60)), now));
        assert_eq!(display_watch_deadline(false, None, now), None);
    }

    /// The first tick on an HDR surface asks, so the interval has a baseline.
    #[test]
    fn the_first_check_on_an_hdr_surface_happens_at_once() {
        assert!(display_check_due(true, None, Instant::now()));
    }

    /// Asking is bounded to once an interval: `about_to_wait` runs after every
    /// batch of events, and a poll on each of them would turn 140 microseconds
    /// into a cost paid per mouse move.
    #[test]
    fn an_hdr_surface_is_asked_no_more_than_once_an_interval() {
        let now = Instant::now();
        let checked = now - DISPLAY_WATCH_INTERVAL / 2;

        assert!(!display_check_due(true, Some(checked), now), "asked again inside the interval");
        assert!(
            display_check_due(true, Some(now - DISPLAY_WATCH_INTERVAL), now),
            "the interval passed and the display was not asked"
        );
    }

    /// The loop must be woken for the next check, or the poll never happens on
    /// a still image — which is the only case it exists for.
    #[test]
    fn watching_the_display_bounds_how_long_the_loop_sleeps() {
        let now = Instant::now();
        let checked = now - Duration::from_millis(200);

        let due = display_watch_deadline(true, Some(checked), now).expect("an HDR surface should be watched");
        assert_eq!(due, checked + DISPLAY_WATCH_INTERVAL);
        assert!(due > now, "the deadline is in the past, so the loop would spin");
    }

    /// `D` walks the other displays one by one and then turns the picture
    /// off; with two displays that is a toggle.
    #[test]
    fn the_display_key_walks_the_other_displays_then_turns_off() {
        // Two displays: the window's, and one other.
        let one = ["tv"];
        assert_eq!(next_display(&one, None), Some("tv"));
        assert_eq!(next_display(&one, Some(&"tv")), None, "a second press did not turn it off");

        // Three: each in turn, then off.
        let two = ["tv", "projector"];
        assert_eq!(next_display(&two, None), Some("tv"));
        assert_eq!(next_display(&two, Some(&"tv")), Some("projector"));
        assert_eq!(next_display(&two, Some(&"projector")), None);

        // One display: nothing to show it on.
        let none: [&str; 0] = [];
        assert_eq!(next_display(&none, None), None);

        // Showing on a display that is not among the others any more — the
        // window was dragged onto it — starts again from the first.
        assert_eq!(next_display(&two, Some(&"laptop")), Some("tv"));
        assert_eq!(next_display(&none, Some(&"laptop")), None);
    }

    /// The other display draws only when what it shows changed: the same
    /// shot twice asks for nothing, and each part of it is noticed.
    #[test]
    fn the_other_display_notices_every_part_of_what_it_shows() {
        let view = View::new((4000, 3000), (1920, 1080), 1.0);
        let pane = Planned {
            slot: Slot::Main,
            rect: (0, 0, 1920, 1080),
            view,
            orientation: Orientation::Normal,
        };
        let shot = |generation, size, pane| Shot {
            generation,
            size,
            panes: vec![pane],
        };
        let base = shot(1, (1920, 1080), pane);
        assert!(base == shot(1, (1920, 1080), pane), "an unchanged shot asked for a frame");

        let mut zoomed = view;
        zoomed.zoom_at(1.0, (100.0, 100.0));
        let mut panned = view;
        panned.zoom_at(10.0, (960.0, 540.0));
        let mut panned_too = panned;
        panned_too.pan((40.0, 40.0));
        assert!(base != shot(2, (1920, 1080), pane), "a new picture went unnoticed");
        assert!(base != shot(1, (3840, 2160), pane), "a new size went unnoticed");
        assert!(base != shot(1, (1920, 1080), Planned { view: zoomed, ..pane }), "a zoom went unnoticed");
        assert!(
            shot(1, (1920, 1080), Planned { view: panned, ..pane }) != shot(1, (1920, 1080), Planned { view: panned_too, ..pane }),
            "a pan went unnoticed"
        );
        assert!(
            base != shot(
                1,
                (1920, 1080),
                Planned {
                    orientation: Orientation::Rotate90,
                    ..pane
                }
            ),
            "a turn went unnoticed"
        );
        assert!(
            base != shot(1, (1920, 1080), Planned { slot: Slot::Pinned, ..pane }),
            "a blink flipping went unnoticed"
        );
    }
}
