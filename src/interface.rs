//! What the viewer shows besides the picture: a toolbar, a status line and a
//! key sheet.
//!
//! The chrome disappears by design — a viewer is for looking at photographs,
//! not at its own toolbar — which leaves a problem the reference layout named:
//! a function nobody can see is a function nobody finds. So the status line
//! states what is on screen, `?` lists every key there is, and the toolbar
//! comes back when the pointer reaches for it and leaves again when it does
//! not: reachable with a mouse, absent while looking.
//!
//! Nothing here polls. egui is asked to lay out a frame only when something it
//! shows has changed, and it is drawn only when the viewer was going to draw
//! anyway. The promise from v0.12.0 — a still image costs no wakeups — is not
//! this module's to spend.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use std::path::PathBuf;

use crate::color::Passport;
use crate::compare::{Layout, Split, Table, Which};
use crate::config::{
    Appearance, Arrangement, Behaviour, Chrome, Config, Copies, Gestures, MAX_ZOOM_STEP, MIN_ZOOM_STEP, Minimap, Opening, Order, Programs, SortKey, Sorting,
    Tools, Units, Updates, Wheel,
};
use crate::controls::{self, Face, Item, Mark, Over};
use crate::eyedropper::{NEIGHBOURHOOD_RADIUS, NEIGHBOURHOOD_SIDE, Neighbourhood, Reading};
use crate::format::Format;
use crate::gpu::Backdrop;
use crate::histogram::{BUCKETS, Histogram};
use crate::icons::Icon;
use crate::image_source::Depth;
use crate::metadata::Metadata;
use crate::minimap::Thumbnail;
use crate::view::FitMode;

/// How long a toast stays up before it fades.
///
/// Long enough to read six words after looking back at the screen, short
/// enough that it is gone before it becomes furniture.
const TOAST_LIFETIME: Duration = Duration::from_millis(2600);

/// How long the fade at the end of that takes.
const TOAST_FADE: Duration = Duration::from_millis(400);

/// How often the fade is drawn.
const FADE_STEP: Duration = Duration::from_millis(16);

/// How near the top of the window the pointer has to come for the toolbar to
/// appear, in logical points.
///
/// Wide enough that reaching for it is not a game of precision, narrow enough
/// that the toolbar does not appear over a photograph the pointer is merely
/// crossing on its way somewhere.
const TOOLBAR_REVEAL: f32 = 64.0;

/// How tall the toolbar itself is, so it can stay visible once shown: the
/// pointer moving onto a button must not be the thing that hides it.
const TOOLBAR_HEIGHT: f32 = 40.0;

/// How tall the status line is, and the strip over it that names two pictures
/// being compared.
pub const STATUS_HEIGHT: f32 = 32.0;
pub const STRIP_HEIGHT: f32 = 52.0;

/// What the button holding the rest of the toolbar is called.
pub(crate) const MORE: &str = "The rest of the toolbar";

/// The menu behind that button, by a name of its own rather than one egui
/// derives from the button: the toolbar asks whether it is open to decide
/// whether to stay, and the button's own id moves with the groups beside it.
fn overflow_id() -> egui::Id {
    egui::Id::unique("toolbar overflow")
}

/// The box the order of the pictures is chosen in, opened from the count in
/// the status line. Named for the same reason: `Esc` has to find it.
fn sort_id() -> egui::Id {
    egui::Id::unique("sort order")
}

/// The menu of the picture, opened where the right button was pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ContextMenu {
    /// A name of its own for every opening. Opened again under the same one,
    /// the menu would be a menu that was there already, and egui closes those
    /// on the release of the very press that moved it.
    id: egui::Id,
    at: egui::Pos2,
}

/// The heavier face for a word that has to stand out. egui's own `strong` is a
/// colour, and the words are already in the strongest one there is.
trait Semibold {
    fn semibold(self) -> Self;
}

impl Semibold for egui::RichText {
    fn semibold(self) -> Self {
        self.family(crate::theme::strong_family())
    }
}

/// What the status line says about the picture on screen.
///
/// Gathered by the application rather than read from the renderer: everything
/// here is a fact about the file or the framing, and the renderer knows about
/// neither.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub name: String,
    /// Position in the folder, one-based, and how many there are. `None` when
    /// there is only one image to look at.
    pub position: Option<(usize, usize)>,
    /// The order the pictures are walked in. `None` for a selection nobody has
    /// asked to sort, which goes the way it was handed over.
    pub order: Option<Order>,
    /// Whether what is on screen is a file, which a picture off the clipboard
    /// is not: there is nothing to show in Explorer and nothing to delete.
    pub filed: bool,
    /// The image's own size in pixels, after orientation.
    pub size: Option<(u32, u32)>,
    pub format: Option<Format>,
    pub depth: Option<Depth>,
    /// What the colour transform is doing, in the words a person would use.
    pub colour: Option<String>,
    /// Zoom as the user reads it: 1.0 is 100%.
    pub scale: f32,
    pub fit: FitMode,
    /// Frame and count for an animation, plus whether it is paused.
    pub frame: Option<(usize, usize, bool)>,
    /// Whether the surface is carrying high dynamic range.
    pub hdr: bool,
    /// Whether the framing is held across a step to the next image.
    pub locked: bool,
    /// What shows through a transparent pixel, when it is not the viewer's
    /// own scene. `None` for the default, which needs no announcing.
    pub backdrop: Option<&'static str>,
    /// What the file says about itself, for the Info panel.
    pub metadata: Metadata,
    /// What the viewer knows without asking the file: the path and the bytes
    /// on disk. Shown in the panel beside the camera's own account.
    pub path: Option<PathBuf>,
    pub file_size: Option<u64>,
    /// What tones the picture is made of, once it has been counted.
    ///
    /// `None` while the count is still running, which is what the panel shows
    /// as "counting" rather than as an empty pair of axes.
    pub histogram: Option<Histogram>,
    /// Whether the clipping zebra is showing.
    pub clipping: bool,
    /// Whether the eyedropper is up.
    pub picking: bool,
    /// What the eyedropper reads under the cursor. `None` when it is off, or
    /// when the pointer is not over the picture.
    pub reading: Option<Reading>,
    /// What is happening to this image's colour. `Some` only while the
    /// passport is showing.
    pub passport: Option<Passport>,
    /// Whether files are being held over the window, waiting to be let go.
    ///
    /// A drag that gets no answer looks like a window that will not take it,
    /// so the viewer says it will before the button comes up.
    pub hovering: bool,
    /// A small copy of the whole picture, for the minimap.
    ///
    /// `None` until it has been made, and for a thumbnail standing in for a
    /// picture that is still decoding: a map of the stand-in is a map of the
    /// right scene at the wrong detail, and it would be replaced a moment
    /// later by one that looks the same.
    pub thumbnail: Option<Thumbnail>,
    /// Which part of the picture the window is showing: `(left, top, width,
    /// height)` as fractions of the whole. The rectangle drawn on the map.
    pub visible: (f32, f32, f32, f32),
    /// The crop being framed, while the crop mode is up.
    pub crop: Option<CropView>,
    /// What this picture was judged to be worth. `Unmarked` is the ordinary
    /// state and says nothing in the status line: a viewer that announced
    /// "unmarked" on every photograph would be announcing nothing, loudly.
    pub mark: crate::cull::Mark,
    /// Whether the arrow keys are walking only the marked pictures.
    ///
    /// Shown, and not optional to show: a filter is a mode that changes what
    /// the arrow keys do, and the count beside it already reads differently
    /// while it is up. A mode with no sign of itself is a mode the user
    /// fights rather than uses — the same rule the locked framing follows.
    pub marked: bool,
    /// The name pattern the walk is narrowed to, as typed. Shown beside the
    /// count for the same reason the marks filter is.
    pub pattern: Option<String>,
    /// Whether the newest picture is put up as it arrives in the folder.
    pub following: bool,
    /// The comparison, while two pictures are up.
    pub compared: Option<Compared>,
    /// The slideshow, while one runs.
    pub slideshow: Option<Showing>,
    /// Whether the picture is on another display as well.
    ///
    /// Said at the laptop because nothing else there says it: the television
    /// is behind the person reading the status line.
    pub presenting: bool,
    /// The start screen, while it is up. Everything about the picture above
    /// is left off the screen while it is: the grid has the window.
    pub recent: Option<Recents>,
}

/// What the start screen shows, worked out by the application.
#[derive(Clone, Debug)]
pub struct Recents {
    /// Newest first: the folders that can be gone back to now.
    pub tiles: Vec<Tile>,
    /// The tile the keyboard is on.
    pub selected: usize,
    /// Moved by the application whenever anything on the screen changes — a
    /// tile's picture arriving, the selection, the list itself — so the
    /// digest sees one number move rather than comparing every tile.
    pub version: u64,
    /// The key that brings the newest picture up from anywhere, if one is
    /// listening, so the screen can say it is there.
    pub hotkey: Option<String>,
}

/// One remembered folder on the start screen.
#[derive(Clone, Debug)]
pub struct Tile {
    /// The picture last looked at there, which opening the tile goes back to.
    pub path: PathBuf,
    pub folder: String,
    pub name: String,
    /// How long ago, in the words a person would use.
    pub ago: String,
    /// The tile's picture, in display colours, once it has been made.
    pub picture: Option<Arc<crate::minimap::Thumbnail>>,
    /// Whether a picture is still on its way. False with no picture means
    /// there will not be one: the file is gone or will not open.
    pub waiting: bool,
}

/// What the start screen asks for.
///
/// Its own type for the reason the crop bar's is: every `Action` is a key the
/// viewer answers, and a click on a tile is not one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecentAction {
    /// Go back to this picture, in its folder.
    Open(PathBuf),
    /// Take this folder off the list.
    Forget(PathBuf),
    /// Choose a picture with Windows' own dialog.
    Browse,
}

/// What the status line says about a slideshow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Showing {
    pub shuffled: bool,
    pub paused: bool,
    /// Seconds a picture.
    pub interval: u32,
}

/// What the interface says about a comparison, worked out by the application.
///
/// The panes arrive already in the window's points, for the reason the crop
/// box does: where a picture is drawn is the application's business, and a
/// second copy of that rule here would be a place for the tags to drift off
/// the pictures they name.
#[derive(Clone, Debug)]
pub struct Compared {
    pub layout: Layout,
    /// The pinned picture's pane and the current one's, in logical points.
    /// A blink gives both the whole window.
    pub panes: [egui::Rect; 2],
    /// Which picture a blink has up. Always `Current` side by side, where
    /// both are.
    pub showing: Which,
    pub pinned_name: String,
    pub pinned_mark: crate::cull::Mark,
    pub pinned_size: (u32, u32),
    pub pinned_file_size: Option<u64>,
    /// How the panes are to be arranged, as it was chosen.
    pub arrangement: Arrangement,
    /// How they are arranged: what was chosen, or what suits the two pictures.
    pub split: Split,
    /// Where the line between them is, as a fraction of the way across or down.
    pub ratio: f32,
    /// How the two differ, field by field.
    pub table: Table,
}

/// What the crop overlay draws, worked out by the application.
///
/// The corners arrive already in screen coordinates: mapping image pixels to
/// the window is the view's job (`view::point_on_screen`), and an interface
/// that did its own mapping would be a second copy of the rule that decides
/// where the picture is drawn.
#[derive(Clone, Debug)]
pub struct CropView {
    /// The box on screen, in logical points.
    pub rect: egui::Rect,
    /// The size the crop would come out, in image pixels.
    pub size: (u32, u32),
    /// The ratio the box is held to.
    pub ratio: crate::crop::Ratio,
    /// What a lossless crop of this file would give, if one is possible at
    /// all: the size it would snap to, and whether the box is already there.
    ///
    /// `None` when the file cannot be cropped losslessly — a PNG, or a
    /// progressive JPEG — which the bar says rather than leaving the person to
    /// wonder why the option never appears.
    pub lossless: Option<Lossless>,
    /// Whether the crop would drop the source's extra precision.
    ///
    /// A sixteen-bit picture — a HEIC, in practice — goes through the
    /// re-encoding path as eight bits per channel. The save box already names
    /// that loss on its own path; the crop has to name it on this one, or the
    /// promise that a viewer says what a save costs holds everywhere but here.
    pub narrows: bool,
}

/// What the lossless path would do with the box as it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lossless {
    /// The rectangle the crop would snap to, in image pixels.
    pub snapped: (u32, u32, u32, u32),
    /// Whether the box is already on the grid, so nothing would move.
    pub exact: bool,
}

/// What a toolbar button asks the viewer to do.
///
/// The interface names the intent and stops there: it has no way to move
/// through a folder or to reframe a picture, and giving it one would put the
/// viewer's behaviour in two places. The application does the doing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Previous,
    Next,
    ZoomOut,
    ZoomIn,
    Fit,
    Actual,
    TurnLeft,
    TurnRight,
    Backdrop,
    Lock,
    Info,
    Histogram,
    Clipping,
    Pick,
    Passport,
    FullScreen,
    Keys,
    Settings,
    /// Keep this picture, or take the mark back off it.
    Keep,
    /// Reject it, or take the mark back off it.
    Reject,
    /// Walk only the marked pictures, or the whole folder again.
    Filter,
    /// Compare this picture with the next, side by side, or stop.
    Compare,
    /// Compare them by blinking one over the other, or stop.
    Blink,
    /// Put the colour passport on the clipboard, as Markdown.
    CopyPassport,
    /// Open the start screen over the picture, or put it away.
    Recent,
    /// A slideshow in the folder's order, or stop the one that runs.
    Slideshow,
    /// A shuffled slideshow, or stop the one that runs.
    Shuffle,
    /// The picture on another display, the next one, or off.
    Display,
    /// Print the picture through the dialog Windows prints with.
    Print,
}

/// What a menu asks for that is not a button on the bar: a line of the menu
/// the right button opens, a choice of order, the split of a comparison.
///
/// Its own type rather than more variants of [`Action`], for the reason the
/// crop bar's is: every `Action` is one key and no two are the same key, and
/// "sort by size" and "open in the third program" are neither.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// Walk the folder in this order.
    Sort(Order),
    /// Open the file in the program that edits it.
    Edit,
    /// Open it in the program set for this digit.
    Program(usize),
    /// Let Windows ask which program to open it in.
    ChooseProgram,
    /// Show the file in its folder, in Explorer.
    ShowInExplorer,
    /// Copy the picture, as `Ctrl+C` does.
    CopyPicture,
    /// Copy the path, quoted, as `Ctrl+Shift+C` does.
    CopyPath,
    /// Put the picture on the desktop.
    Wallpaper,
    /// Send the file to the recycle bin.
    Delete,
    /// Arrange the two pictures of a comparison this way.
    Arrange(Arrangement),
    /// Put the line between them here.
    Divide(f32),
}

/// What the crop bar asks for.
///
/// Its own type rather than more variants of [`Action`], and the reason is a
/// rule the toolbar keeps: every `Action` is a key the viewer answers, and no
/// two name the same one — two tests hold it. The crop bar is a mode with
/// buttons that have no key of their own, so folding it into `Action` would
/// mean excepting those tests, and an invariant with exceptions stops catching
/// the thing it was written for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CropAction {
    /// Take the crop that is framed.
    Take,
    /// Put the box back over the whole picture.
    Reset,
    /// Leave the crop without taking it.
    Cancel,
    /// Hold the box to these proportions.
    Ratio(crate::crop::Ratio),
}

/// A short-lived message: "path copied", "moved to the recycle bin".
struct Toast {
    text: String,
    /// What was done it to, when the words say something was done: the path
    /// that is on the clipboard now. A message that carries one is told as good
    /// news, with a tick.
    about: Option<String>,
    raised: Instant,
}

/// A message as one frame draws it.
struct Message {
    text: String,
    about: Option<String>,
    opacity: f32,
}

impl Toast {
    /// How long it is up: longer when there is more to read, as in a refusal
    /// that says why.
    fn lifetime(&self) -> Duration {
        /// What is read in the time every message has.
        const AT_A_GLANCE: usize = 40;
        const A_CHARACTER: Duration = Duration::from_millis(50);
        let more = self.text.chars().count().saturating_sub(AT_A_GLANCE);
        TOAST_LIFETIME + A_CHARACTER * u32::try_from(more.min(200)).unwrap_or(0)
    }

    /// When it will look different from how it looks now: as the fade begins,
    /// at every step of it, and when it is over.
    fn next_change(&self, now: Instant) -> Instant {
        let over = self.raised + self.lifetime();
        (over - TOAST_FADE).max(now + FADE_STEP).min(over)
    }

    /// How opaque this toast is now, or `None` once it is finished.
    fn opacity(&self, now: Instant) -> Option<f32> {
        let remaining = (self.raised + self.lifetime()).saturating_duration_since(now);
        if remaining.is_zero() {
            return None;
        }
        Some(if remaining >= TOAST_FADE {
            1.0
        } else {
            remaining.as_secs_f32() / TOAST_FADE.as_secs_f32()
        })
    }
}

/// The interface's own state: what is shown, and what is asked for.
pub struct Interface {
    context: egui::Context,
    /// The line's faces, read from Windows while the window comes up and
    /// handed to egui at the first layout (ADR 0053).
    typefaces: crate::typeface::Loading,
    keys_shown: bool,
    /// Whether the Info panel is showing.
    info_shown: bool,
    /// Whether the histogram is showing.
    histogram_shown: bool,
    /// What a one-line box committed this frame, waiting to be collected.
    ///
    /// Cleared by [`take_typed`](Self::take_typed), so it is acted on once:
    /// laying out again before it is collected would otherwise rename the
    /// file a second time.
    typed: Option<(Asking, String)>,
    /// A save the box committed this frame, waiting to be collected.
    ///
    /// Cleared by [`take_save`](Self::take_save), for the reason the rename is:
    /// laying out again before it is collected would write the file twice.
    saved: Option<Saved>,
    /// What the crop bar asked for this frame, waiting to be collected.
    ///
    /// Held for the same reason the other two are: laying out again before it
    /// is collected would take the crop twice.
    cropped: Option<CropAction>,
    /// What is being typed, while a one-line box is up: a new name for the
    /// file, or a pattern for the names to walk.
    ///
    /// `None` means no box is showing. The text lives here rather than in the
    /// application because it is interface state — half-typed text that
    /// exists only while the box is open, and that the application must never
    /// see until it is committed.
    typing: Option<Typing>,
    /// Whether the box has been given the keyboard yet.
    ///
    /// egui gives focus to a widget by id, and the widget does not exist until
    /// it is laid out — so the request has to happen on the frame after the
    /// box appears, not on the one that opens it.
    typing_focused: bool,
    /// The save box, when it is up. Interface state for the same reason the
    /// rename box is: a half-made choice the application must not see until it
    /// is committed.
    saving: Option<Saving>,
    /// Whether the save box has been given the keyboard yet.
    save_focused: bool,
    /// The clean-copy box, when it is up.
    cleaning: Option<Cleaning>,
    /// What the clean-copy box committed this frame, waiting to be collected.
    ///
    /// Held for the reason the others are: laying out again before it is
    /// collected would write the file twice.
    cleaned: Option<Cleaned>,
    /// The minimap's picture, uploaded once per image rather than per frame.
    ///
    /// Keyed by the copy it was made from, so a step to another picture
    /// replaces it and a redraw of the same one does not.
    minimap_texture: Option<(egui::TextureHandle, usize)>,
    /// The mark at the left of the toolbar, uploaded the first time the bar
    /// is shown. Not before: the bar starts hidden, and nothing that is not
    /// on the first frame is allowed to cost the first frame anything.
    mark_texture: Option<egui::TextureHandle>,
    /// Whether the colour passport is showing.
    passport_shown: bool,
    /// Whether the toolbar is showing, decided by where the pointer is.
    ///
    /// Kept here rather than asked of egui each frame because it is also what
    /// decides whether a frame is laid out at all: the digest has to be able
    /// to see it change.
    toolbar_shown: bool,
    /// Where the pointer was last seen, in logical points, or `None` once it
    /// left the window.
    ///
    /// Kept for the one moment the toolbar has to decide without a pointer
    /// move: its menu closing on a click well below the bar, where the bar
    /// would otherwise stay down until the hand moved again.
    pointer: Option<(f32, f32)>,
    /// Whether the settings dialog is up, and which of its sections is open.
    settings_shown: bool,
    section: Section,
    /// When each strip of chrome is on screen, as the settings say.
    chrome: Appearance,
    /// Whether a frame is owed for something that happened during a layout.
    ///
    /// The dialog's close button is pressed inside the layout it appears in,
    /// so the frame carrying the press still shows the dialog; the frame
    /// without it has to be asked for, or the window lingers until something
    /// else wakes the loop.
    owed_frame: bool,
    /// The units the eyedropper last read in.
    ///
    /// Kept so the digest can see them change: the reading is the same pixel
    /// whichever units it is written in, so nothing else in the digest moves
    /// when the setting does.
    units: Units,
    /// Whether the eyedropper last drew the pixels around its reading, kept
    /// in the digest for the same reason as the units.
    magnifier: bool,
    toasts: Vec<Toast>,
    /// What the Desktop section says the schedule is doing, as last asked of
    /// the Task Scheduler. `None` when nothing changes the picture on its own.
    wallpaper_status: Option<String>,
    /// Whether the Desktop section's stop button was pressed this frame,
    /// waiting to be collected.
    wallpaper_stop: bool,
    /// The start screen's pictures, uploaded once per picture rather than per
    /// frame: keyed by the tile's path, and by which picture of it — the
    /// embedded thumbnail is replaced by the sharp one, and that has to reach
    /// the GPU, where a redraw of the same one must not.
    recent_textures: HashMap<PathBuf, (egui::TextureHandle, usize)>,
    /// How many tiles the last layout put in a row, so the arrow keys move up
    /// and down the grid the way it is drawn rather than the way a guess at
    /// the window's width would draw it.
    recent_columns: usize,
    /// What the start screen asked for this frame, waiting to be collected.
    recent_action: Option<RecentAction>,
    /// What a menu asked for this frame, waiting to be collected.
    request: Option<Request>,
    /// Whether the settings' button for asking about updates was pressed.
    check_updates: bool,
    /// The menu of the picture, while it is up, and how many there have been.
    context_menu: Option<ContextMenu>,
    context_menus: u64,
    /// Whether the toolbar stays whatever the pointer does: a comparison side
    /// by side is laid out under it, and its button for the split is on it.
    toolbar_held: bool,
    /// The tile the screen last scrolled into view. A step of the keyboard
    /// that leaves the rows on screen brings the new tile into view once,
    /// rather than pinning the scroll to the selection and fighting the wheel.
    recent_revealed: Option<usize>,
    /// The hotkey as it is being typed in the settings. `None` while nothing
    /// is being typed, when the box shows the setting itself.
    hotkey_text: Option<String>,
    /// What the viewer says about the hotkey it is listening for — or why it
    /// is not — for the settings to show under the box.
    hotkey_status: Option<String>,
    /// How keeping up to date stands, read when the settings open.
    update_status: Option<String>,
    /// Whether nitid is in the background, read when the settings open.
    resident_status: Option<String>,
    /// The last thing laid out, kept so an unchanged frame can be skipped.
    last: Option<String>,
}

/// A page of the settings dialog.
///
/// Sections by meaning rather than one long sheet: a person looking for what
/// the wheel does should not have to read past the zebra's thresholds to
/// find it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Section {
    #[default]
    Gestures,
    Appearance,
    Opening,
    Slideshow,
    Tools,
    Sending,
    Files,
    Programs,
    Desktop,
    Updates,
}

impl Section {
    /// The sections down the left of the dialog, in the order they are shown.
    const ALL: [Self; 10] = [
        Self::Gestures,
        Self::Appearance,
        Self::Opening,
        Self::Slideshow,
        Self::Tools,
        Self::Sending,
        Self::Files,
        Self::Programs,
        Self::Desktop,
        Self::Updates,
    ];

    /// What the section is called in its list.
    fn name(self) -> &'static str {
        match self {
            Self::Gestures => "Gestures",
            Self::Appearance => "View",
            Self::Opening => "Opening",
            Self::Slideshow => "Slideshow",
            Self::Tools => "Colour",
            Self::Sending => "Sending",
            Self::Files => "Files",
            Self::Programs => "Programs",
            Self::Desktop => "Desktop",
            Self::Updates => "Updates",
        }
    }
}

impl Interface {
    /// The interface, drawn by the chrome rules the settings hold.
    ///
    /// The rules are taken here rather than set afterwards: an interface built
    /// on the default rules and told the real ones later drew its first frames
    /// by the wrong ones — a status line turned off came back with every start,
    /// and a toolbar pinned open waited for the pointer to move (v0.43).
    pub fn new(chrome: Appearance) -> Self {
        let context = egui::Context::default();
        // egui's own faces until the line's arrive. They are only a stand-in
        // on paper: nothing is laid out before the first layout collects the
        // line's, so egui never builds anything from these.
        context.set_fonts(crate::typeface::bundled());
        // The chrome is the line's, in whichever theme the system is in and
        // at the contrast it asks for. The scene behind the photograph is not
        // chrome and does not follow: it is the renderer's near-black in
        // both, see `theme`.
        crate::theme::apply(&context, crate::theme::Contrast::of_system());
        Self {
            context,
            typefaces: crate::typeface::Loading::start(),
            keys_shown: false,
            info_shown: false,
            histogram_shown: false,
            typed: None,
            saved: None,
            cropped: None,
            typing: None,
            typing_focused: false,
            saving: None,
            cleaning: None,
            cleaned: None,
            save_focused: false,
            minimap_texture: None,
            mark_texture: None,
            passport_shown: false,
            // Pinned open is shown from the first frame; the other two rules
            // wait for the pointer, which has not moved yet.
            toolbar_shown: chrome.toolbar == Chrome::Always,
            pointer: None,
            settings_shown: false,
            section: Section::default(),
            chrome,
            owed_frame: false,
            units: Units::default(),
            magnifier: true,
            toasts: Vec::new(),
            wallpaper_status: None,
            wallpaper_stop: false,
            recent_textures: HashMap::new(),
            recent_columns: 1,
            recent_action: None,
            request: None,
            check_updates: false,
            context_menu: None,
            context_menus: 0,
            toolbar_held: false,
            recent_revealed: None,
            hotkey_text: None,
            hotkey_status: None,
            update_status: None,
            resident_status: None,
            last: None,
        }
    }

    /// The interface as it is on every machine alike: in egui's own faces
    /// rather than the ones this Windows has, and in the palettes as dowel
    /// draws them whatever this Windows asks for.
    #[cfg(all(test, windows))]
    pub(crate) fn alike_everywhere(chrome: Appearance) -> Self {
        let mut interface = Self::new(chrome);
        interface.typefaces = crate::typeface::Loading::nothing();
        crate::theme::apply(&interface.context, crate::theme::Contrast::Standard);
        interface
    }

    pub fn context(&self) -> &egui::Context {
        &self.context
    }

    /// Draw the chrome at the contrast the system asks for now, and say
    /// whether that changed anything on screen.
    ///
    /// Asked by the viewer when its window comes back to the front: a
    /// contrast theme is switched on in Settings, so that is when a change is
    /// there to be noticed.
    pub fn follow_contrast(&mut self) -> bool {
        let asked = crate::theme::Contrast::of_system();
        if crate::theme::contrast(&self.context) == asked {
            return false;
        }
        crate::theme::apply(&self.context, asked);
        true
    }

    /// Show or hide the key sheet.
    pub fn toggle_keys(&mut self) {
        self.keys_shown = !self.keys_shown;
    }

    /// Show or hide the Info panel.
    pub fn toggle_info(&mut self) {
        self.info_shown = !self.info_shown;
    }

    /// Open the rename box on `name`, with the stem selected.
    ///
    /// The whole name goes in — extension included — because renaming
    /// "DSC00431.jpg" to "gull.jpg" and renaming it to "gull.png" are both
    /// things people mean, and a box that hides the extension makes the second
    /// one impossible. The selection covers the stem only, so typing replaces
    /// the name and leaves the extension: that is the common case, and the
    /// rarer one is one keystroke away.
    pub fn begin_rename(&mut self, name: &str) {
        self.typing = Some(Typing {
            asking: Asking::Name,
            text: name.to_string(),
        });
        self.typing_focused = false;
    }

    /// Open the pattern box, with the pattern that is up already in it —
    /// selected whole, so typing replaces it and a key or two edits it.
    pub fn begin_pattern(&mut self, pattern: &str) {
        self.typing = Some(Typing {
            asking: Asking::Pattern,
            text: pattern.to_string(),
        });
        self.typing_focused = false;
    }

    /// Open the save box for the file on screen.
    ///
    /// `name` is the file's own name, whose stem becomes the suggestion: a
    /// picture saved as something else is nearly always the same picture, so
    /// "DSC00431.jpg" offers "DSC00431" and the chosen format supplies the
    /// extension. `hdr` and `wide` decide what the box says before anything is
    /// written — the losses are stated where the choice is made, not reported
    /// after the file exists.
    pub fn begin_save(&mut self, name: &str, hdr: bool, wide: bool) {
        let stem = std::path::Path::new(name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.saving = Some(Saving {
            stem,
            target: crate::export::Target::Jpeg,
            // A wide-gamut or HDR picture is the case the bake exists for, so
            // it starts on; an ordinary sRGB one has nothing to bake and
            // starts off, where it changes nothing either way.
            bake: hdr || wide,
            quality: crate::export::QUALITY,
            losses: Vec::new(),
        });
        self.save_focused = false;
    }

    /// Whether the save box is up.
    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// What the save box is currently asking for, so the application can work
    /// out what it would cost.
    pub fn saving_request(&self) -> Option<(crate::export::Target, bool, u8)> {
        self.saving.as_ref().map(|saving| (saving.target, saving.bake, saving.quality))
    }

    /// Hand the losses back for the box to show.
    ///
    /// Worked out by the code that writes the file rather than by the box, so
    /// the warning and the behaviour cannot disagree.
    pub fn set_save_losses(&mut self, losses: Vec<String>) {
        if let Some(saving) = self.saving.as_mut() {
            saving.losses = losses;
        }
    }

    /// Put the clean-copy box up.
    ///
    /// `found` is what the file turns out to be carrying, and `turn` is the turn
    /// that would be baked into the pixels — both worked out by the code that
    /// does the work, so the box cannot promise something different from what
    /// happens. `bakeable` says whether this file's pixels can take the turn
    /// without an encoder; when they cannot, the box offers to drop the tag
    /// instead and says what that costs.
    pub fn begin_clean(&mut self, name: &str, found: crate::scrub::Found, turn: Option<String>, bakeable: bool) {
        self.cleaning = Some(Cleaning {
            name: name.to_string(),
            found,
            turn,
            bakeable,
            keep: crate::scrub::Keep::Profile,
            // Baking the turn starts on when it can be done losslessly: a
            // picture whose orientation is stripped without it becomes a
            // picture shown sideways, which is a worse surprise than a file
            // whose bytes moved.
            bake_turn: bakeable,
        });
    }

    /// Whether the clean-copy box is up.
    pub fn cleaning(&self) -> bool {
        self.cleaning.is_some()
    }

    /// Take what the clean-copy box committed, if it did this frame.
    pub fn take_clean(&mut self) -> Option<Cleaned> {
        self.cleaned.take()
    }

    /// Whether a one-line box is up, which is what tells the application that
    /// the keyboard belongs to it.
    pub fn typing(&self) -> bool {
        self.typing.is_some()
    }

    /// Take what a one-line box committed, if one did this frame, and what it
    /// was asking for.
    pub fn take_typed(&mut self) -> Option<(Asking, String)> {
        self.typed.take()
    }

    /// Take the save the box committed, if it did this frame.
    pub fn take_save(&mut self) -> Option<Saved> {
        self.saved.take()
    }

    /// Take what the crop bar asked for, if it asked this frame.
    pub fn take_crop(&mut self) -> Option<CropAction> {
        self.cropped.take()
    }

    /// Put the rename box away without renaming anything.
    ///
    /// The name box only: a name belongs to the file whose name is in it, and
    /// a pattern is about the folder, which a new picture does not change.
    pub fn cancel_rename(&mut self) {
        if self.typing.as_ref().is_some_and(|typing| typing.asking == Asking::Name) {
            self.typing = None;
        }
    }

    /// Show or hide the histogram.
    pub fn toggle_histogram(&mut self) {
        self.histogram_shown = !self.histogram_shown;
    }

    /// Show or hide the colour passport.
    pub fn toggle_passport(&mut self) {
        self.passport_shown = !self.passport_shown;
    }

    /// Take the chrome rules from the settings.
    ///
    /// The toolbar's visibility is recomputed at once rather than waiting for
    /// the next pointer move: a person who has just pinned it open is looking
    /// straight at the place it should have appeared.
    pub fn set_chrome(&mut self, chrome: Appearance) {
        self.chrome = chrome;
        self.toolbar_shown = match chrome.toolbar {
            Chrome::Always => true,
            Chrome::Never => false,
            // Left as it is: the pointer has not moved, and the next move
            // will answer for it.
            Chrome::Hover => self.toolbar_shown,
        };
    }

    /// Whether a frame is owed, clearing the debt.
    pub fn take_owed_frame(&mut self) -> bool {
        std::mem::take(&mut self.owed_frame)
    }

    /// Show or hide the settings dialog.
    pub fn toggle_settings(&mut self) {
        self.settings_shown = !self.settings_shown;
    }

    /// Whether the settings dialog is up.
    ///
    /// Asked by the application before Esc quits: with the dialog open, Esc
    /// closes it instead. A key that both closes a dialog and ends the
    /// program is a key nobody presses with confidence.
    pub fn settings_shown(&self) -> bool {
        self.settings_shown
    }

    /// Put the settings dialog away.
    pub fn close_settings(&mut self) {
        self.settings_shown = false;
    }

    /// What the Desktop section should say the schedule is doing.
    pub fn set_wallpaper_status(&mut self, status: Option<String>) {
        if self.wallpaper_status != status {
            self.wallpaper_status = status;
            // Arrives from a worker, between frames: the section has to be
            // drawn again to say it.
            self.owed_frame = true;
        }
    }

    /// Whether the Desktop section's stop button was pressed.
    pub fn take_wallpaper_stop(&mut self) -> bool {
        std::mem::take(&mut self.wallpaper_stop)
    }

    /// What a menu asked for, if one did this frame.
    pub fn take_request(&mut self) -> Option<Request> {
        self.request.take()
    }

    /// Whether the button that asks about updates was pressed.
    pub fn take_check_updates(&mut self) -> bool {
        std::mem::take(&mut self.check_updates)
    }

    /// Put away the sheet in front — the keys, or the passport — and say whether
    /// there was one. `Esc` asks: a sheet with a cross on it is a thing the key
    /// closes, and to the viewer a bare `Esc` ends the program.
    pub fn close_sheet(&mut self) -> bool {
        if self.keys_shown {
            self.keys_shown = false;
        } else if self.passport_shown {
            self.passport_shown = false;
        } else {
            return false;
        }
        true
    }

    /// Open the menu of the picture where the pointer is, or put it away.
    ///
    /// `at` is in logical points. Pressed again elsewhere the menu moves
    /// there, which is what every menu of this kind does.
    pub fn open_context_menu(&mut self, at: (f32, f32)) {
        self.context_menus += 1;
        let menu = ContextMenu {
            id: egui::Id::unique("picture menu").with(self.context_menus),
            at: egui::pos2(at.0, at.1),
        };
        egui::Popup::close_all(&self.context);
        egui::Popup::open_id(&self.context, menu.id);
        self.context_menu = Some(menu);
        self.owed_frame = true;
    }

    /// Whether a dialog is up that the window behind it waits for.
    ///
    /// Asked by the viewer before it answers a press or the wheel: over the
    /// dimmed picture neither is meant for the picture.
    pub fn waited_for(&self) -> bool {
        self.settings_shown || self.typing() || self.saving() || self.cleaning()
    }

    /// Hold the toolbar up, or leave it to the pointer again.
    pub fn hold_toolbar(&mut self, held: bool) {
        if self.toolbar_held != held {
            self.toolbar_held = held;
            self.follow_pointer(self.pointer);
        }
    }

    /// What the chrome takes of the window from the top and from the bottom
    /// while two pictures are compared, in logical points: the toolbar, then
    /// the status line and the strip over it.
    pub fn taken_by_comparison(&self) -> (f32, f32) {
        let top = if self.chrome.toolbar == Chrome::Never { 0.0 } else { TOOLBAR_HEIGHT };
        let status = if self.chrome.status_line == Chrome::Never { 0.0 } else { STATUS_HEIGHT };
        (top, STRIP_HEIGHT + status)
    }

    /// What the bars that stay up whatever the pointer does take of the window
    /// from the top and from the bottom, in logical points.
    ///
    /// A bar pinned open has room of its own: laid over the picture it would
    /// hide the same strip of every one. A bar that comes and goes is drawn
    /// over the picture instead, which would otherwise move each time.
    pub fn taken_by_pinned(&self) -> (f32, f32) {
        let room = |bar: Chrome, height: f32| if bar == Chrome::Always { height } else { 0.0 };
        (room(self.chrome.toolbar, TOOLBAR_HEIGHT), room(self.chrome.status_line, STATUS_HEIGHT))
    }

    /// What the start screen asked for, if it asked this frame.
    pub fn take_recent(&mut self) -> Option<RecentAction> {
        self.recent_action.take()
    }

    /// How many tiles a row of the start screen holds, as last laid out.
    pub fn recent_columns(&self) -> usize {
        self.recent_columns.max(1)
    }

    /// What the settings should say about the hotkey.
    pub fn set_hotkey_status(&mut self, status: Option<String>) {
        if self.hotkey_status != status {
            self.hotkey_status = status;
            self.owed_frame = true;
        }
    }

    /// What the settings should say about keeping up to date.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set_update_status(&mut self, status: Option<String>) {
        if self.update_status != status {
            self.update_status = status;
            self.owed_frame = true;
        }
    }

    /// What the settings should say about nitid in the background.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set_resident_status(&mut self, status: Option<String>) {
        if self.resident_status != status {
            self.resident_status = status;
            self.owed_frame = true;
        }
    }

    /// Whether the colour passport is showing.
    ///
    /// Asked by the application before it builds one: the profiles are only
    /// looked up while something is there to read them.
    pub fn passport_shown(&self) -> bool {
        self.passport_shown
    }

    /// Whether the histogram is showing.
    ///
    /// Asked by the application before it starts a count: the tones are
    /// measured only while something is there to read them.
    pub fn histogram_shown(&self) -> bool {
        self.histogram_shown
    }

    /// Follow the pointer, and say whether the toolbar's visibility changed.
    ///
    /// The toolbar appears when the pointer comes near the top of the window
    /// and stays while it is over the toolbar itself — otherwise moving onto a
    /// button would take the button away. A pointer that has left the window
    /// altogether is `None`, which hides it.
    ///
    /// The band it hides at is deeper than the one it appears at, so a pointer
    /// resting exactly on the boundary does not flicker the toolbar on and off
    /// with every pixel of movement.
    ///
    /// While its menu is open the toolbar stays wherever the pointer goes: the
    /// menu hangs from a button on the bar, so the hand reaching down into it
    /// would otherwise take the bar away, and the menu with it.
    pub fn follow_pointer(&mut self, pointer: Option<(f32, f32)>) -> bool {
        self.pointer = pointer;
        let shown = match self.chrome.toolbar {
            Chrome::Always => true,
            Chrome::Never => false,
            Chrome::Hover if self.toolbar_held => true,
            Chrome::Hover if self.toolbar_shown && egui::Popup::is_id_open(&self.context, overflow_id()) => true,
            Chrome::Hover => match pointer {
                Some((_, y)) if self.toolbar_shown => y <= TOOLBAR_REVEAL.max(TOOLBAR_HEIGHT),
                Some((_, y)) => y <= TOOLBAR_REVEAL,
                None => false,
            },
        };
        let changed = shown != self.toolbar_shown;
        self.toolbar_shown = shown;
        changed
    }

    /// Whether a menu is open: the rest of the toolbar, the order of the
    /// pictures, or the menu of the picture.
    pub fn menu_open(&self) -> bool {
        [Some(overflow_id()), Some(sort_id()), self.context_menu.map(|menu| menu.id)]
            .into_iter()
            .flatten()
            .any(|id| egui::Popup::is_id_open(&self.context, id))
    }

    /// Close the menu that is open, and say whether there was one.
    ///
    /// Asked by the viewer before `Esc` does anything else. egui closes the
    /// menu on the key by itself, but the viewer hears the key as well, and
    /// to the viewer a bare `Esc` ends the program: a key meant to put a menu
    /// away must not close the window behind it.
    ///
    /// The bar is let go from where the pointer was last seen, the way a menu
    /// closed by a click lets it go: put away with the hand still down over
    /// the picture, it would otherwise stay until the hand moved.
    pub fn close_menu(&mut self) -> bool {
        let open = self.menu_open();
        if open {
            egui::Popup::close_all(&self.context);
            self.context_menu = None;
            self.follow_pointer(self.pointer);
            self.owed_frame = true;
        }
        open
    }

    /// Raise a message.
    ///
    /// The caller redraws: a toast is always raised in answer to something
    /// that was going to ask for a frame anyway.
    pub fn toast(&mut self, text: impl Into<String>, now: Instant) {
        self.toasts.push(Toast {
            text: text.into(),
            about: None,
            raised: now,
        });
    }

    /// Say that something was done, and what it was done with.
    pub fn done(&mut self, text: impl Into<String>, about: impl Into<String>, now: Instant) {
        self.toasts.push(Toast {
            text: text.into(),
            about: Some(about.into()),
            raised: now,
        });
    }

    /// Drop toasts that have finished, and say when the next one will need a
    /// frame.
    ///
    /// This is the only thing here that asks to be woken, and only while a
    /// toast is actually up: the fade has to be drawn to be seen.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        self.toasts.retain(|toast| toast.opacity(now).is_some());
        self.toasts.iter().map(|toast| toast.next_change(now)).min()
    }

    /// Lay out one frame, and report what was asked of it.
    ///
    /// `raw` comes from `egui-winit` and carries the pointer, the keys and the
    /// screen rectangle. The `Action` is whatever button was pressed this
    /// frame, and it is the interface's whole say in what the viewer does.
    pub fn layout(&mut self, raw: egui::RawInput, status: &Status, config: &mut Config, now: Instant) -> (egui::FullOutput, Option<Action>, bool) {
        // The line's faces, the first time: the read began when the interface
        // was made and has had the whole startup to finish, so this is where
        // it is collected rather than waited for. egui builds its fonts from
        // them in the pass below, the first it runs.
        if let Some(fonts) = self.typefaces.take() {
            self.context.set_fonts(fonts);
        }
        let menu_was_open = self.menu_open();
        let keys_shown = self.keys_shown;
        let info_shown = self.info_shown;
        let histogram_shown = self.histogram_shown;
        let toolbar_shown = self.toolbar_shown;
        let settings_shown = self.settings_shown;
        let mut section = self.section;
        let status_shown = self.chrome.status_line != Chrome::Never;
        let units = config.tools.units;
        self.units = units;
        let magnifier = config.tools.magnifier;
        self.magnifier = magnifier;
        let minimap = self.chrome.minimap;
        let wallpaper_status = self.wallpaper_status.clone();
        let mut wallpaper_stop = false;
        let mut recent_textures = std::mem::take(&mut self.recent_textures);
        let mut recent_columns = self.recent_columns;
        let mut recent_revealed = self.recent_revealed;
        let mut recent_action = None;
        let mut hotkey_text = self.hotkey_text.take();
        let hotkey_status = self.hotkey_status.clone();
        let update_status = self.update_status.clone();
        let resident_status = self.resident_status.clone();
        // The texture the minimap draws, kept across frames: uploading a copy
        // of the picture on every frame would put a texture upload inside a
        // drag, which is exactly where the viewer must not spend anything.
        let mut minimap_texture = self.minimap_texture.take();
        let mut mark_texture = self.mark_texture.take();
        // Taken out for the frame and put back after, the way the texture is:
        // the closure cannot hold a borrow of `self`.
        let mut typing = self.typing.take();
        let mut typing_focused = self.typing_focused;
        let mut typing_outcome = None;
        let mut crop_action = None;
        let mut saving = self.saving.take();
        let mut cleaning = self.cleaning.take();
        let mut clean_outcome = None;
        let mut save_focused = self.save_focused;
        let mut save_outcome = None;
        // Whether any sorting folder is set, for the sheet's note.
        let sorting_set = config.sorting.any();
        let programs_set = config.programs.any();
        let hotkey_in_use = config.behaviour.hotkey.map(|hotkey| hotkey.to_string());
        // The crosses of the two sheets, pressed this frame.
        let mut keys_closed = false;
        let mut passport_closed = false;
        let mut check_updates = false;
        let toasts: Vec<Message> = self
            .toasts
            .iter()
            .filter_map(|toast| {
                toast.opacity(now).map(|opacity| Message {
                    text: toast.text.clone(),
                    about: toast.about.clone(),
                    opacity,
                })
            })
            .collect();
        let menu = self.context_menu;
        let mut request = None;

        let mut action = None;
        // Whether the settings dialog changed anything this frame. The caller
        // acts on it: a setting that only took effect on the next restart
        // would be a setting the user cannot judge while choosing it.
        let mut edited = false;
        // Whether the dialog's own close button was pressed this frame.
        let mut closed = false;
        // `run_ui` hands over the root `Ui` rather than the context: in egui
        // 0.36 panels are shown inside a `Ui`, and this is the one they sit in.
        let output = self.context.clone().run_ui(raw, |ui| {
            // The start screen has the window: nothing that describes a
            // picture is drawn over it, because there is no picture on it.
            // What stays is what does not belong to a picture — the keys,
            // the settings, a drop, the toasts.
            if let Some(recents) = &status.recent {
                recent_action = recent_screen(ui, recents, &mut recent_textures, &mut recent_columns, &mut recent_revealed);
            } else {
                if toolbar_shown {
                    let (pressed, asked) = toolbar(ui, status, info_shown, histogram_shown, &mut mark_texture);
                    action = pressed;
                    request = asked;
                }
                if status_shown {
                    let (pressed, asked) = status_line(ui, status);
                    action = action.or(pressed);
                    request = request.or(asked);
                }
                if let Some(compared) = &status.compared {
                    comparison_strip(ui, status, compared);
                    request = request.or(divider_handle(ui, compared));
                }
                if info_shown {
                    info_panel(ui, status);
                }
                if histogram_shown {
                    histogram_panel(ui, status);
                }
                if minimap_wanted(minimap, status) {
                    minimap_panel(ui, status, &mut minimap_texture);
                }
                if status.picking {
                    eyedropper_panel(ui, status, units, magnifier);
                }
                if let Some(crop) = &status.crop {
                    crop_action = crop_overlay(ui, crop);
                }
                if let Some(passport) = &status.passport {
                    let (pressed, closed) = passport_panel(ui, passport);
                    action = action.or(pressed);
                    passport_closed = closed;
                }
            }
            if keys_shown {
                keys_closed = key_sheet(ui, sorting_set, programs_set, hotkey_in_use.as_deref());
            }
            if settings_shown {
                edited = settings_dialog(
                    ui,
                    config,
                    &mut section,
                    &mut closed,
                    wallpaper_status.as_deref(),
                    &mut wallpaper_stop,
                    &mut hotkey_text,
                    hotkey_status.as_deref(),
                    update_status.as_deref(),
                    resident_status.as_deref(),
                    &mut check_updates,
                );
            }
            if let Some(typing) = typing.as_mut() {
                typing_outcome = line_box(ui, typing, &mut typing_focused);
            }
            if let Some(save) = saving.as_mut() {
                save_outcome = save_box(ui, save, &mut save_focused);
            }
            if let Some(clean) = cleaning.as_mut() {
                clean_outcome = clean_box(ui, clean);
            }
            if status.hovering {
                drop_invitation(ui);
            }
            if let Some(menu) = menu.filter(|_| status.recent.is_none()) {
                let (pressed, asked) = context_menu(ui, status, &config.programs, menu);
                action = action.or(pressed);
                request = request.or(asked);
            }
            // The strip sits where the toasts do, so they are stacked above it
            // rather than over it.
            let comparing = status.compared.is_some() && status.recent.is_none();
            toast_stack(ui, &toasts, if comparing { STRIP_HEIGHT } else { 0.0 });
        });
        self.minimap_texture = minimap_texture;
        self.recent_textures = recent_textures;
        self.recent_columns = recent_columns;
        self.recent_revealed = if status.recent.is_some() { recent_revealed } else { None };
        // A tile chosen inside this layout was drawn before the click landed;
        // the frame that answers it has to be asked for, as the crop bar's is.
        if recent_action.is_some() {
            self.recent_action = recent_action;
            self.owed_frame = true;
        }
        // The same for what a menu asked: the frame that carried the click
        // still shows the choice that was.
        if request.is_some() {
            self.request = request;
            self.owed_frame = true;
        }
        if self.context_menu.is_some_and(|menu| !egui::Popup::is_id_open(&self.context, menu.id)) {
            self.context_menu = None;
        }
        if keys_closed || passport_closed {
            self.keys_shown &= !keys_closed;
            self.passport_shown &= !passport_closed;
            self.owed_frame = true;
        }
        self.check_updates |= check_updates;
        // What was typed is kept only while the dialog that holds it is up:
        // opened again, the box shows the setting rather than an old draft.
        self.hotkey_text = if self.settings_shown { hotkey_text } else { None };
        self.mark_texture = mark_texture;
        self.cropped = crop_action;
        if wallpaper_stop {
            self.wallpaper_stop = true;
            self.owed_frame = true;
        }
        // A press on the bar happened inside this layout, so the frame that
        // carried it was drawn before the box moved. The frame that agrees
        // with itself has to be asked for — the same rule the settings
        // dialog's sections follow.
        if crop_action.is_some() {
            self.owed_frame = true;
        }
        self.typing_focused = typing_focused;
        self.save_focused = save_focused;
        // A box that was committed or cancelled does not come back next frame.
        let asked = typing.as_ref().map(|typing| typing.asking);
        self.typing = match typing_outcome {
            Some(_) => None,
            None => typing,
        };
        self.saving = match save_outcome {
            Some(_) => None,
            None => saving,
        };
        self.saved = match save_outcome {
            Some(Saved::As { name, target, bake, quality }) => Some(Saved::As { name, target, bake, quality }),
            Some(Saved::Cancelled) | None => None,
        };
        self.cleaning = match clean_outcome {
            Some(_) => None,
            None => cleaning,
        };
        self.cleaned = match clean_outcome {
            Some(Cleaned::Copy { keep, bake_turn }) => Some(Cleaned::Copy { keep, bake_turn }),
            Some(Cleaned::Cancelled) | None => None,
        };
        // The box appearing and the box going away both have to be drawn, the
        // same way the others are.
        if clean_outcome.is_some() {
            self.owed_frame = true;
        }
        // Held for the application to collect rather than added to what
        // `layout` returns: a fourth element on that tuple would make every
        // call site say what it is ignoring. A frame is owed either way — the
        // box appearing and the box going away both have to be drawn.
        if let Some(outcome) = typing_outcome {
            self.typed = match (outcome, asked) {
                (Typed::Commit(text), Some(asking)) => Some((asking, text)),
                _ => None,
            };
            self.owed_frame = true;
        }
        // A section chosen inside this layout is drawn inconsistently by it:
        // the list was painted before the click landed, so the old name is
        // still lit while the new section's controls are already on the
        // right. The frame that agrees with itself has to be asked for. Found
        // by a live screenshot after the fix for the cross below — the same
        // shape of defect, one control over.
        if section != self.section {
            self.owed_frame = true;
        }
        self.section = section;
        // The cross was pressed inside this very layout, so the frame that
        // carried the press still has the dialog in it. Reported alongside an
        // edit so the caller asks for the frame that does not — without it
        // the dialog stays on screen until something else wakes the loop,
        // which is what the owner saw: a window that closed only once the
        // pointer moved.
        if closed {
            self.settings_shown = false;
            // Nothing was edited, so this is not a settings change and must
            // not write the file. It is only a frame that is owed.
            self.owed_frame = true;
        }
        // The toolbar's menu opened or closed inside this layout: the frame
        // that carried the click was drawn before the menu came or went, so
        // the one that agrees with it is owed. A menu closed by a click below
        // the bar also lets the bar go, from where the pointer was last seen,
        // rather than leaving it down until the hand moves again.
        if self.menu_open() != menu_was_open {
            self.owed_frame = true;
            if menu_was_open {
                self.follow_pointer(self.pointer);
            }
        }
        (output, action, edited)
    }

    /// A one-line summary of what is being shown, used to tell whether the
    /// interface would draw anything different from last time.
    pub fn digest(&self, status: &Status) -> String {
        format!(
            "{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:.3}|{:?}|{:?}|{}|{}|{:?}|{}|{}|{}|{}",
            status.name,
            status.position,
            status.size,
            status.format,
            status.depth,
            status.colour,
            status.scale,
            status.fit,
            status.frame,
            status.hdr,
            status.locked,
            status.backdrop,
            self.keys_shown,
            self.info_shown,
            self.toolbar_shown,
            self.toasts.len(),
        ) + &format!(
            "|{}|{}|{}|{}|{:?}|{:?}",
            self.histogram_shown,
            self.passport_shown,
            status.clipping,
            status.picking,
            status.reading.map(|reading| (reading.at, reading.file)),
            // The counted total stands in for the whole shape: a histogram
            // that arrives, or one replaced by the next picture's, changes it.
            // Without this the panel would open empty and stay empty, because
            // nothing else in the digest moves when a count lands.
            status.histogram.as_ref().map(|histogram| histogram.counted),
        ) + &format!(
            "|{}|{}|{:?}|{:?}|{:?}",
            status.hovering, self.settings_shown, self.section, self.chrome.toolbar, self.chrome.status_line
        ) + &format!("|{:?}|{}", self.units, self.magnifier)
            + &format!(
                // The framing, rounded to a thousandth of the picture. This is
                // what makes a pan a change: the scale in the digest above
                // moves when zooming but not when dragging, and without this
                // the frame on the minimap would stay where the drag started.
                // Rounded rather than raw so that a float a hair from itself
                // does not ask for a frame nobody would see.
                "|{:?}|{}",
                (
                    (status.visible.0 * 1000.0) as i32,
                    (status.visible.1 * 1000.0) as i32,
                    (status.visible.2 * 1000.0) as i32,
                    (status.visible.3 * 1000.0) as i32,
                ),
                // Which picture the map is of, so a step to a neighbour of the
                // same shape redraws it.
                status.thumbnail.as_ref().map(|thumbnail| thumbnail.pixels.len()).unwrap_or(0),
            )
            + &format!("|{:?}", self.chrome.minimap)
            // The comparison: a blink flipping, a pane moving with the window,
            // a new pinned picture and the table that follows from it.
            + &format!(
                "|{:?}",
                status.compared.as_ref().map(|compared| (
                    compared.layout,
                    compared.showing,
                    compared.panes.map(|pane| (pane.left() as i32, pane.top() as i32, pane.width() as i32, pane.height() as i32)),
                    &compared.pinned_name,
                    compared.pinned_mark,
                    &compared.table,
                ))
            )
            // How the comparison is divided, and where the menu of the picture
            // hangs from: neither moves anything else in the digest.
            + &format!(
                "|{:?}|{:?}|{:?}",
                status.compared.as_ref().map(|compared| (compared.arrangement, compared.split, (compared.ratio * 1000.0) as i32)),
                status.order,
                self.context_menu,
            )
            // The box itself, and every keystroke in it.
            + &format!("|{:?}", self.typing)
            // The filters and the following, which change what the status
            // line says without anything else in the digest moving.
            + &format!("|{}|{:?}|{}", status.marked, status.pattern, status.following)
            // A show starting, pausing, changing pace or order, and the other
            // display coming and going — and the toolbar's menu, which is
            // where their buttons are on a narrow window.
            + &format!("|{:?}|{}|{}", status.slideshow, status.presenting, self.menu_open())
            // The start screen, by the one number the application moves when
            // anything on it changes, and what the hotkey box holds.
            + &format!(
                "|{:?}|{:?}|{:?}",
                status.recent.as_ref().map(|recents| (recents.version, recents.selected)),
                self.hotkey_text,
                (&self.hotkey_status, &self.update_status, &self.resident_status)
            )
            // The crop box, rounded to a tenth of a point. This is what makes
            // a crop drag ask for frames: nothing else in the digest moves
            // while the box is dragged, so without it the box would be drawn
            // where the drag started and stay there.
            + &format!(
                "|{:?}",
                status.crop.as_ref().map(|crop| (
                    (crop.rect.left() * 10.0) as i32,
                    (crop.rect.top() * 10.0) as i32,
                    (crop.rect.right() * 10.0) as i32,
                    (crop.rect.bottom() * 10.0) as i32,
                    crop.ratio,
                    crop.lossless,
                    crop.narrows,
                ))
            )
    }

    /// Whether the interface would draw something different from last time.
    ///
    /// A frame that would look identical is not laid out at all. That is what
    /// keeps a still picture free: the loop already wakes for real input, and
    /// this stops it from also redrawing for nothing.
    pub fn changed(&mut self, status: &Status) -> bool {
        let digest = self.digest(status);
        let changed = self.last.as_deref() != Some(digest.as_str());
        if changed {
            self.last = Some(digest);
        }
        changed
    }
}

/// The strip along the top: which product and which file on the left, the
/// things you would reach for with a mouse on the right.
///
/// The shape is the line's top bar — kilna and scheda open with the same one:
/// the mark and the name, then where you are as a trail, then the actions.
/// What stays nitid's own is that the bar is not always there: it comes down
/// when the pointer goes to the top of the window and leaves with it, because
/// in a viewer the photograph has the window, not the chrome.
///
/// It carries nothing that is not also a key, and every button says its key in
/// its tooltip — the toolbar is a way in for a hand on the mouse, not a second
/// set of features to keep in step with the first.
///
/// A button is disabled rather than hidden when it would do nothing: a strip
/// whose contents move about as folders change is harder to aim at than one
/// that is always the same shape.
///
/// The buttons are drawings, 30 points wide and touching, in groups with a line
/// between them (ADR 0057). They were words up to v0.49, and words had run out
/// of room: "Print" took the place of two buttons, and a window at 150% already
/// hid the last groups behind the menu.
///
/// The buttons are written down in groups, in the order they read from left
/// to right, and laid out from that list.
///
/// **A narrow window puts the last groups behind a menu** (v0.46). The groups
/// that would not fit beside the mark and the name go into it, whole and from
/// the end, so what stays on the bar still reads in the order it is written.
/// The window's own controls never go: they are the way to the settings and to
/// the list of keys, which is where a person who cannot find a button looks
/// next. In the menu every line has its name beside the drawing.
fn toolbar(
    ui: &mut egui::Ui,
    status: &Status,
    info_shown: bool,
    histogram_shown: bool,
    mark: &mut Option<egui::TextureHandle>,
) -> (Option<Action>, Option<Request>) {
    let groups = toolbar_groups(status, info_shown, histogram_shown);
    load_mark(ui, mark);

    let pressed = egui::Panel::top("toolbar")
        .exact_size(TOOLBAR_HEIGHT)
        .frame(egui::Frame::new().fill(crate::theme::panel(ui)).inner_margin(egui::Margin::symmetric(8, 0)))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let bar = ui.max_rect();
            let widths: Vec<f32> = groups.iter().map(|group| group.width(ui)).collect();
            let home = width_of(ui, |ui| {
                home_link(ui, mark);
            });
            let more = controls::ICON_BUTTON.x;
            let kept = groups_that_fit(&widths, controls::DIVIDER, more, bar.width() - home - controls::DIVIDER);
            let (pinned, rest) = groups.split_last().expect("the toolbar has the window's own controls");
            let (shown, hidden) = rest.split_at(kept);

            // The actions get their room, and the identity what is left of the
            // bar: it is the trail that gives way on a narrow window.
            let mut taken = widths[kept.min(rest.len())..].last().copied().unwrap_or_default();
            taken += widths[..kept].iter().map(|width| width + controls::DIVIDER).sum::<f32>();
            if !hidden.is_empty() {
                taken += more + controls::DIVIDER;
            }
            let (left, right) = bar.split_left_right_at_x(bar.right() - taken);
            let across = egui::Layout::left_to_right(egui::Align::Center);

            let mut place = ui.new_child(egui::UiBuilder::new().id_salt("identity").max_rect(left).layout(across));
            let home = identity(&mut place, status, mark).map(Asked::Action);

            let mut place = ui.new_child(egui::UiBuilder::new().id_salt("actions").max_rect(right).layout(across));
            let ui = &mut place;
            // Every button is drawn whatever was pressed before it; only the
            // first press is kept.
            let mut pressed = home;
            for group in shown {
                pressed = pressed.or(draw_group(ui, group));
                controls::divider(ui);
            }
            if !hidden.is_empty() {
                pressed = pressed.or(overflow_menu(ui, hidden));
                controls::divider(ui);
            }
            pressed.or(draw_group(ui, pinned))
        })
        .inner;
    match pressed {
        Some(Asked::Action(action)) => (Some(action), None),
        Some(Asked::Request(request)) => (None, Some(request)),
        None => (None, None),
    }
}

/// How wide `add` lays out, left to right, without anything of it being seen
/// or pressed.
///
/// Invisible and clipped to nothing as well: an invisible widget still takes
/// part in hit testing, and a measured copy of a button lying over the real
/// one would take its pointer.
fn width_of(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> f32 {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .sizing_pass()
            .invisible()
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(egui::Rect::NOTHING);
    add(&mut child);
    child.min_rect().width()
}

/// How many of the groups stay on the bar, given each one's width, what a
/// separator between two of them takes, what the menu's button takes, and the
/// room there is.
///
/// The last group is the window's own controls and is always on the bar, so
/// the count is of the others. They leave whole and from the end — a group
/// that would fit after one that did not still goes, or the bar would stop
/// reading in its written order — and the menu's button takes their place,
/// joined to its neighbours like a group.
fn groups_that_fit(widths: &[f32], join: f32, more: f32, room: f32) -> usize {
    let Some((pinned, rest)) = widths.split_last() else {
        return 0;
    };
    let whole = rest.iter().sum::<f32>() + pinned + join * rest.len() as f32;
    if whole <= room {
        return rest.len();
    }
    let mut used = pinned + join + more;
    let mut kept = 0;
    for width in rest {
        if used + join + width > room {
            break;
        }
        used += join + width;
        kept += 1;
    }
    kept
}

/// The button at the end of the bar holding the groups that did not fit, and
/// what was chosen from its menu.
///
/// The menu reads like the bar would have: the groups in their order,
/// separated, each line with its drawing, its name and its key, a state shown
/// as on or off and a dead one greyed rather than left out.
fn overflow_menu(ui: &mut egui::Ui, hidden: &[Group]) -> Option<Asked> {
    let open = egui::Popup::is_id_open(ui.ctx(), overflow_id());
    let button = controls::icon_button(ui, Icon::More, MORE, true, Some(open));
    let button = controls::tip(button, MORE, "");
    egui::Popup::menu(&button)
        .id(overflow_id())
        .accessible_name(MORE)
        .frame(controls::menu_frame(ui.ctx()))
        .show(|ui| {
            ui.set_width(238.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut chosen = None;
            for (index, group) in hidden.iter().enumerate() {
                if index > 0 {
                    controls::rule(ui);
                }
                for tool in &group.tools {
                    let line = Item::new(Mark::Icon(tool.icon), tool.label)
                        .key(key_of(tool.hint))
                        .enabled(tool.enabled)
                        .on(tool.on == Some(true))
                        .tight();
                    let pressed = line.show(ui).clicked();
                    chosen = chosen.or(pressed.then_some(tool.asks));
                }
            }
            chosen
        })
        .and_then(|shown| shown.inner)
}

/// The key a hint names in the brackets at its end: `S` from "A slideshow
/// …  (S)". The hint is the one place the key is written, and a test holds it
/// against the key the button asks for, so the menu reads it from there
/// rather than keeping a second copy that could say something else.
fn key_of(hint: &str) -> &str {
    hint.rsplit_once('(').and_then(|(_, tail)| tail.strip_suffix(')')).unwrap_or_default()
}

/// What a hint says without its key.
fn words_of(hint: &str) -> &str {
    match key_of(hint) {
        "" => hint,
        key => hint[..hint.len() - key.len() - 2].trim_end(),
    }
}

/// What a button of the bar asks for when it is pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Asked {
    Action(Action),
    Request(Request),
}

/// One button of the toolbar, as data.
#[derive(Clone, Copy)]
struct Tool {
    icon: Icon,
    /// What the menu calls it, beside its drawing.
    label: &'static str,
    /// What it does, and its key in brackets at the end — which a test holds
    /// against the key the button asks for. It is what the button is called to
    /// a screen reader, and what is said under it when the pointer rests there.
    hint: &'static str,
    enabled: bool,
    /// Whether it is on, for a button that carries a state. `None` for one
    /// that only does something.
    on: Option<bool>,
    asks: Asked,
}

impl Tool {
    /// What a screen reader calls the button: what it does, then its key.
    fn name(&self) -> String {
        match key_of(self.hint) {
            "" => self.hint.to_string(),
            key => format!("{} ({key})", words_of(self.hint)),
        }
    }
}

fn tool(icon: Icon, label: &'static str, hint: &'static str, enabled: bool, action: Action) -> Tool {
    Tool {
        icon,
        label,
        hint,
        enabled,
        on: None,
        asks: Asked::Action(action),
    }
}

fn state(icon: Icon, label: &'static str, hint: &'static str, enabled: bool, on: bool, action: Action) -> Tool {
    Tool {
        on: Some(on),
        ..tool(icon, label, hint, enabled, action)
    }
}

/// Buttons that belong together.
struct Group {
    tools: Vec<Tool>,
    /// What the group is called when its buttons are one choice, of which one
    /// is always taken. Drawn as a row in a frame rather than as buttons.
    choice: Option<&'static str>,
}

impl Group {
    fn of(tools: Vec<Tool>) -> Self {
        Self { tools, choice: None }
    }

    fn width(&self, ui: &egui::Ui) -> f32 {
        match self.choice {
            None => self.tools.len() as f32 * controls::ICON_BUTTON.x,
            Some(_) => controls::faces_width(ui, &self.faces()),
        }
    }

    fn faces(&self) -> Vec<Face<'_>> {
        self.tools
            .iter()
            .map(|tool| Face {
                icon: (tool.icon != Icon::Sort).then_some(tool.icon),
                label: tool.label,
                name: tool.hint,
                on: tool.on == Some(true),
            })
            .collect()
    }
}

/// One group's buttons, and what the first of them pressed asks for.
fn draw_group(ui: &mut egui::Ui, group: &Group) -> Option<Asked> {
    if let Some(name) = group.choice {
        return controls::faces(ui, name, &group.faces()).map(|index| group.tools[index].asks);
    }
    let mut chosen = None;
    for tool in &group.tools {
        let button = controls::icon_button(ui, tool.icon, &tool.name(), tool.enabled, tool.on);
        let pressed = button.clicked().then_some(tool.asks);
        controls::tip(button, words_of(tool.hint), key_of(tool.hint));
        chosen = chosen.or(pressed);
    }
    chosen
}

/// The toolbar's buttons, in groups, as they read from left to right.
///
/// Where the hand goes first is on the left: through the folder, then the
/// framing, then the turn, the scene, the cull and the comparison, then the
/// panels that read the picture, then where else the picture can go, and the
/// window's own controls at the end. A button is disabled rather than hidden
/// when it would do nothing: a strip whose contents move about as folders
/// change is harder to aim at than one that is always the same shape. The one
/// group that comes and goes is the split of a comparison, which is a question
/// only while there are two pictures side by side.
///
/// The order is also the order the groups give way in on a narrow window:
/// from the end, into the menu, all but the last.
fn toolbar_groups(status: &Status, info_shown: bool, histogram_shown: bool) -> Vec<Group> {
    let alone = status.position.is_none_or(|(_, count)| count <= 1);
    let showing = status.size.is_some();
    let comparing = status.compared.as_ref().map(|compared| compared.layout);
    // A comparison can be left from a picture with nothing beside it — a
    // paste replaces the right-hand one and takes the folder with it.
    let can_compare = comparing.is_some() || (showing && !alone);
    // A show that runs can always be stopped, whatever the folder became.
    let shuffled = status.slideshow.map(|show| show.shuffled);
    let can_show = shuffled.is_some() || (showing && !alone);

    let mut groups = vec![
        Group::of(vec![
            tool(Icon::Previous, "Previous", "Previous image  (←)", !alone, Action::Previous),
            tool(Icon::Next, "Next", "Next image  (→)", !alone, Action::Next),
        ]),
        Group::of(vec![
            tool(Icon::ZoomOut, "Zoom out", "Zoom out  (-)", showing, Action::ZoomOut),
            tool(Icon::ZoomIn, "Zoom in", "Zoom in  (+)", showing, Action::ZoomIn),
            tool(Icon::Fit, "Fit", "Fit to window  (0)", showing, Action::Fit),
            tool(Icon::Actual, "Actual size", "Actual size  (1)", showing, Action::Actual),
        ]),
        Group::of(vec![
            tool(Icon::TurnLeft, "Turn left", "Turn anticlockwise  (Shift+R)", showing, Action::TurnLeft),
            tool(Icon::TurnRight, "Turn right", "Turn clockwise  (R)", showing, Action::TurnRight),
        ]),
        Group::of(vec![
            state(
                Icon::Backdrop,
                "Backdrop",
                "What shows through transparency  (B)",
                true,
                status.backdrop.is_some(),
                Action::Backdrop,
            ),
            state(Icon::Lock, "Lock", "Hold the framing across a step  (L)", !alone, status.locked, Action::Lock),
        ]),
        // The cull, in the order the hand meets it: judge this one, judge it
        // the other way, look at what the judging produced — and put two
        // frames against each other when judging one alone is not enough.
        Group::of(vec![
            state(
                Icon::Keep,
                "Keep",
                "Keep this one; again to take the mark off  (P)",
                showing,
                status.mark == crate::cull::Mark::Keep,
                Action::Keep,
            ),
            state(
                Icon::Reject,
                "Reject",
                "Reject this one; again to take the mark off  (X)",
                showing,
                status.mark == crate::cull::Mark::Reject,
                Action::Reject,
            ),
            state(
                Icon::Marked,
                "Marked",
                "Walk only the pictures that are marked  (M)",
                !alone,
                status.marked,
                Action::Filter,
            ),
            state(
                Icon::SideBySide,
                "Compare",
                "Put the next one beside this one; again to stop  (V)",
                can_compare,
                comparing == Some(Layout::Side),
                Action::Compare,
            ),
            state(
                Icon::Blink,
                "Blink",
                "Blink the next one over this one; again to stop  (Shift+V)",
                can_compare,
                comparing == Some(Layout::Blink),
                Action::Blink,
            ),
        ]),
        // From what the file says, through what it is made of, to one pixel.
        Group::of(vec![
            state(Icon::Info, "Info", "What the file says about itself  (I)", showing, info_shown, Action::Info),
            state(
                Icon::Tones,
                "Tones",
                "What tones the picture is made of  (H)",
                showing,
                histogram_shown,
                Action::Histogram,
            ),
            state(
                Icon::Clipping,
                "Clip",
                "Mark what the file clipped  (G)",
                showing,
                status.clipping,
                Action::Clipping,
            ),
            state(
                Icon::Pick,
                "Pick",
                "Read the colour under the pointer  (C)",
                showing,
                status.picking,
                Action::Pick,
            ),
        ]),
        // Where else the picture goes: one after another on this screen, on
        // the television, on paper.
        Group::of(vec![
            state(
                Icon::Slideshow,
                "Show",
                "A slideshow in the folder's order; again to stop  (S)",
                can_show,
                shuffled == Some(false),
                Action::Slideshow,
            ),
            state(
                Icon::Shuffle,
                "Shuffle",
                "A slideshow in a shuffled order; again to stop  (Shift+S)",
                can_show,
                shuffled == Some(true),
                Action::Shuffle,
            ),
            state(
                Icon::Display,
                "Display",
                "The picture on another display, the next one, then off  (D)",
                showing || status.presenting,
                status.presenting,
                Action::Display,
            ),
            tool(Icon::Print, "Print", "Print the picture  (Ctrl+P)", showing, Action::Print),
        ]),
        Group::of(vec![
            tool(Icon::FullScreen, "Full screen", "Full screen  (F11)", true, Action::FullScreen),
            tool(Icon::Settings, "Settings", "Settings  (,)", true, Action::Settings),
            tool(Icon::Keys, "Keys", "Keys  (?)", true, Action::Keys),
        ]),
    ];
    if let Some(compared) = status.compared.as_ref().filter(|compared| compared.layout == Layout::Side) {
        let split = |icon, label, hint, arrangement| Tool {
            icon,
            label,
            hint,
            enabled: true,
            on: Some(compared.arrangement == arrangement),
            asks: Asked::Request(Request::Arrange(arrangement)),
        };
        let cull = 5;
        groups.insert(
            cull,
            Group {
                tools: vec![
                    split(Icon::SideBySide, "Side by side", "Split: vertical, side by side", Arrangement::Vertical),
                    split(
                        Icon::Stacked,
                        "One above the other",
                        "Split: horizontal, one above the other",
                        Arrangement::Horizontal,
                    ),
                    split(Icon::Sort, "Auto", "Split: whichever way shows the pictures larger", Arrangement::Auto),
                ],
                choice: Some("Split"),
            },
        );
    }
    groups
}

/// How big the mark is drawn in the bar, in points.
const MARK_SIZE: f32 = 20.0;

/// Which of the icon's images the mark is drawn from: the one that is at
/// least the mark's size at 150%, the scale most laptops of the line run at.
const MARK_PIXELS: u32 = 32;

/// What goes between two steps of the trail.
const TRAIL_STEP: &str = "  ›  ";

/// The least room the trail is drawn in, in points: the ellipsis, a step and
/// the start of the file's name. Below it the trail is left out.
const TRAIL_LEAST: f32 = 80.0;

/// The room kept between the trail and the first button.
const TRAIL_BESIDE: f32 = 12.0;

/// Upload the mark the first time the bar is shown.
fn load_mark(ui: &egui::Ui, mark: &mut Option<egui::TextureHandle>) {
    if mark.is_none() {
        *mark = crate::icon::rgba(MARK_PIXELS).map(|(pixels, width, height)| {
            ui.ctx().load_texture(
                "mark",
                egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &pixels),
                egui::TextureOptions::LINEAR,
            )
        });
    }
}

/// The mark and the name: the part of the identity that never gives way, and
/// so the room the actions leave it however narrow the window.
///
/// They are the way home, the way they are on a web page: they open the start
/// screen. A button of its own would have been one more on a bar that has no
/// room left for one.
fn home_link(ui: &mut egui::Ui, mark: &Option<egui::TextureHandle>) -> egui::Response {
    let home = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(texture) = mark {
                ui.add(egui::Image::new((texture.id(), egui::vec2(MARK_SIZE, MARK_SIZE))));
            }
            ui.add(egui::Label::new(egui::RichText::new("nitid").semibold()).selectable(false));
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    home.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{HOME} (O)")));
    home
}

/// What the mark and the name open.
const HOME: &str = "The pictures looked at lately";

/// The left of the bar: the mark, the name, and the trail to the file.
fn identity(ui: &mut egui::Ui, status: &Status, mark: &mut Option<egui::TextureHandle>) -> Option<Action> {
    let home = controls::tip(home_link(ui, mark), HOME, "O");
    let home = home.clicked().then_some(Action::Recent);

    let Some(path) = &status.path else {
        return home;
    };
    let steps = trail(path);
    if steps.is_empty() {
        return home;
    }
    // The trail is what gives way on a narrow window, and with too little
    // room it gives way entirely: the ellipsis and two letters of a name say
    // nothing, and a label given no room at all is not cut short but drawn
    // whole, under the buttons — which is what the first window narrow
    // enough to fill the bar showed (v0.46).
    if ui.available_width() - controls::DIVIDER - TRAIL_BESIDE < TRAIL_LEAST {
        return home;
    }
    controls::divider(ui);
    // Clear of the first button, which is as much a target as the mark is.
    // A place of its own rather than a width set on this one, which is measured
    // from where the bar begins: with a little room the trail was laid out in
    // less than none and drawn over the name.
    let whole = ui.max_rect();
    let room = egui::Rect::from_min_max(
        egui::pos2(ui.cursor().left(), whole.top()),
        egui::pos2(whole.right() - TRAIL_BESIDE, whole.bottom()),
    );
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)));

    // Measured with the font the steps are drawn in, so what is dropped is
    // decided by what fits rather than by a count of characters.
    let palette = crate::theme::palette(ui);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let measure = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), palette.text).size().x;
    let room = ui.available_width();
    let shown = fit_trail(&steps, room, &measure);

    let mut job = egui::text::LayoutJob::default();
    let dim = egui::TextFormat::simple(font.clone(), palette.dim);
    let plain = egui::TextFormat::simple(font, palette.text);
    if shown.len() < steps.len() {
        job.append("…", 0.0, dim.clone());
        job.append(TRAIL_STEP, 0.0, dim.clone());
    }
    for (index, step) in shown.iter().enumerate() {
        let last = index + 1 == shown.len();
        job.append(step, 0.0, if last { plain.clone() } else { dim.clone() });
        if !last {
            job.append(TRAIL_STEP, 0.0, dim.clone());
        }
    }
    // Cut short by the label itself: a label in a row extends its text to
    // whatever length it is unless told to truncate, and replaces any wrap
    // the job carries with that — so a truncation set on the job was never
    // applied, and a name longer than the room ran on under the buttons.
    ui.add(egui::Label::new(job).selectable(false).truncate())
        .on_hover_text(path.display().to_string());
    home
}

/// The folders a file sits in, then the file: the steps of the trail.
///
/// The drive and the root are left out. A trail answers "where in my pictures
/// is this", and `C:\` is on every one of them.
fn trail(path: &std::path::Path) -> Vec<String> {
    path.components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// The steps that fit in `room`, dropping from the start.
///
/// The file is kept whatever happens — it is the one step the trail exists to
/// show — and the folders nearest it go last, because the folder a picture is
/// in says more than the one that folder is in. When a step is dropped, room
/// is kept for the ellipsis that says so.
fn fit_trail<'a>(steps: &'a [String], room: f32, measure: &dyn Fn(&str) -> f32) -> &'a [String] {
    let separator = measure(TRAIL_STEP);
    let ellipsis = measure("…") + separator;
    let mut used = 0.0;
    let mut first = steps.len();
    for (index, step) in steps.iter().enumerate().rev() {
        let width = measure(step) + if index + 1 < steps.len() { separator } else { 0.0 };
        let keep_ellipsis = if index > 0 { ellipsis } else { 0.0 };
        if first < steps.len() && used + width + keep_ellipsis > room {
            break;
        }
        used += width;
        first = index;
    }
    &steps[first..]
}

/// Facts laid out in a row, each whole or not at all.
///
/// They are given in the order they matter in, and the first that does not fit
/// ends the row: a later, shorter one standing in its place would make the line
/// read differently at every width.
struct Facts {
    /// The room to leave for what comes after them.
    keep: f32,
    full: bool,
}

impl Facts {
    fn leaving(keep: f32) -> Self {
        Self { keep, full: false }
    }

    /// One more fact, after a separator.
    fn add(&mut self, ui: &mut egui::Ui, fact: impl Fn(&mut egui::Ui)) {
        let whole = |ui: &mut egui::Ui| {
            separator(ui);
            fact(ui);
        };
        if self.full || width_of(ui, whole) + self.keep > ui.available_width() {
            self.full = true;
            return;
        }
        whole(ui);
    }
}

/// The least of a picture's name the status line keeps, however narrow the
/// window: enough for the counter a camera ends it with.
const NAME_KEPT: f32 = 96.0;

/// The bar along the bottom: what this picture is.
///
/// Two things in it answer a click. The count opens the order the pictures go
/// in, because "17 of 248" is where a person asks "seventeenth by what"; and the
/// word about the colour opens the explanation of it.
///
/// A narrow window shows less of it, never one thing over another: the facts
/// leave from the end of the line, then the name gives up its beginning.
fn status_line(ui: &mut egui::Ui, status: &Status) -> (Option<Action>, Option<Request>) {
    egui::Panel::bottom("status")
        .exact_size(STATUS_HEIGHT)
        .frame(egui::Frame::new().fill(crate::theme::panel(ui)).inner_margin(egui::Margin::symmetric(12, 0)))
        .show(ui, |ui| {
            crate::theme::over_photograph(ui);
            ui.spacing_mut().item_spacing.x = 8.0;
            let whole = ui.max_rect();
            let centred = egui::Align::Center;

            let count = status.position.map(|(position, count)| format!("{position} of {count}"));
            let counted = count.as_deref().map_or(0.0, |count| {
                width_of(ui, |ui| {
                    separator(ui);
                    controls::quiet_button(ui, count, Icon::Sort, "", false);
                })
            });

            // The zoom sits at the right-hand end, where it does not move when
            // the file name changes length.
            let mut end = ui.new_child(egui::UiBuilder::new().max_rect(whole).layout(egui::Layout::right_to_left(centred)));
            how_it_is_shown(&mut end, status, Facts::leaving(NAME_KEPT + counted + 16.0));

            let left = egui::Rect::from_min_max(whole.min, egui::pos2(end.min_rect().left() - 12.0, whole.bottom()));
            let mut start = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::left_to_right(centred)));
            what_it_is(&mut start, status, count.as_deref(), counted)
        })
        .inner
}

/// The start of the status line: the picture's name, its place among the
/// others, and what is known about the file.
fn what_it_is(ui: &mut egui::Ui, status: &Status, count: Option<&str>, counted: f32) -> (Option<Action>, Option<Request>) {
    let action = std::cell::Cell::new(None);
    let mut request = None;

    let font = egui::FontId::new(egui::TextStyle::Body.resolve(ui.style()).size, crate::theme::strong_family());
    let painter = ui.painter().clone();
    let measure = |text: &str| painter.layout_no_wrap(text.to_owned(), font.clone(), crate::theme::CLEAR).size().x;
    let name = fit_tail(&status.name, ui.available_width() - counted - 8.0, &measure);
    let cut = name != status.name;
    let name = ui.label(egui::RichText::new(name).semibold());
    if cut {
        name.on_hover_text(&status.name);
    }

    if let Some(count) = count {
        separator(ui);
        let open = egui::Popup::is_id_open(ui.ctx(), sort_id());
        let button = controls::quiet_button(ui, count, Icon::Sort, &format!("{count}. Sort order (A)"), open);
        let button = controls::tip(button, "Sort order", "A");
        request = sort_popover(&button, status.order);
    }

    let mut facts = Facts::leaving(0.0);
    if status.position.is_some() {
        // The filter says so beside the count it changed, rather than
        // somewhere else in the line: "2 of 5" reading differently from the
        // folder on disk is exactly the thing that needs explaining, and the
        // explanation belongs next to it.
        if let Some(pattern) = &status.pattern {
            facts.add(ui, |ui| {
                ui.label(egui::RichText::new(pattern).semibold())
                    .on_hover_text("Only the names matching this are walked  (Ctrl+F to change, an empty box for every name)");
            });
        }
        if status.marked {
            facts.add(ui, |ui| {
                ui.label(egui::RichText::new("marked only").semibold())
                    .on_hover_text("Only the marked pictures are being walked  (M)");
            });
        }
    }

    // What this picture was judged to be worth. Nothing at all when nothing
    // has been said about it.
    if status.mark.is_marked() {
        facts.add(ui, |ui| {
            ui.label(egui::RichText::new(status.mark.name()).semibold())
                .on_hover_text("What this picture was marked as  (P keep, X reject, U to take it off)");
        });
    }

    if let Some((width, height)) = status.size {
        facts.add(ui, |ui| {
            ui.label(monospace(format!("{width}×{height}")));
        });
    }

    if let Some(format) = status.format {
        facts.add(ui, |ui| {
            ui.label(format.name());
        });
    }

    if let Some(depth) = status.depth {
        facts.add(ui, |ui| {
            ui.label(monospace(match depth {
                Depth::Eight => "8-bit",
                Depth::Sixteen => "16-bit",
            }));
        });
    }

    if let Some(colour) = &status.colour {
        // Colour management is invisible when it works and inexplicable when
        // it does not, so the word describing it is the handle for the
        // explanation.
        facts.add(ui, |ui| {
            let chip = controls::chip(ui, colour, "What is happening to this image's colour (K)");
            let chip = controls::tip(chip, "What is happening to this image's colour", "K");
            if chip.clicked() {
                action.set(Some(Action::Passport));
            }
        });
    }

    if status.hdr {
        facts.add(ui, |ui| {
            ui.label(egui::RichText::new("HDR").semibold());
        });
    }

    // Only when it is not the viewer's own scene: the default needs no name,
    // because it is what the viewer always is.
    if let Some(backdrop) = status.backdrop {
        facts.add(ui, |ui| {
            ui.label(backdrop).on_hover_text("What shows through a transparent pixel  (B)");
        });
    }

    if let Some((frame, count, paused)) = status.frame {
        facts.add(ui, |ui| {
            ui.label(monospace(format!("frame {frame}/{count}")));
        });
        if paused {
            facts.add(ui, |ui| {
                ui.label("paused");
            });
        }
    }

    (action.get(), request)
}

/// The end of the status line, from the right: the zoom, and every mode that
/// changes what the window does.
fn how_it_is_shown(ui: &mut egui::Ui, status: &Status, mut facts: Facts) {
    ui.label(monospace(format!("{:.0}%", status.scale * 100.0)));
    // A show changes what the window does by itself, so it says so — and what
    // pace it is going at, which is the one thing about it a person adjusts.
    if let Some(show) = status.slideshow {
        let pace = crate::slideshow::interval_text(show.interval);
        let word = match (show.paused, show.shuffled) {
            (true, _) => "slideshow paused".to_string(),
            (false, false) => format!("slideshow · {pace}"),
            (false, true) => format!("shuffled · {pace}"),
        };
        facts.add(ui, |ui| {
            ui.label(egui::RichText::new(&word).semibold())
                .on_hover_text("A slideshow  (Space pauses, ↑ ↓ change the pace, Esc stops)");
        });
    }
    if status.presenting {
        facts.add(ui, |ui| {
            ui.label(egui::RichText::new("on the other display").semibold())
                .on_hover_text("The picture is on another display too  (D for the next one or to stop)");
        });
    }
    // The window changes pictures by itself while following, so it says so
    // where the other self-moving modes do.
    if status.following {
        facts.add(ui, |ui| {
            ui.label(egui::RichText::new("following").semibold())
                .on_hover_text("The newest picture comes up as it arrives in the folder  (N to stop)");
        });
    }
    // A comparison changes what the arrow keys and the zoom do, so it says so
    // where the zoom is read.
    if let Some(compared) = &status.compared {
        let (word, hint) = match compared.layout {
            Layout::Side => ("side by side", "Comparing with the pinned picture  (V to stop, Enter to pin this one)"),
            Layout::Blink => ("blinking", "Blinking against the pinned picture  (Shift+V to stop, Enter to pin this one)"),
        };
        facts.add(ui, |ui| {
            ui.label(egui::RichText::new(word).semibold()).on_hover_text(hint);
        });
    }
    // Beside the zoom, because that is what it holds.
    if status.locked {
        facts.add(ui, |ui| {
            ui.label(egui::RichText::new("locked").semibold())
                .on_hover_text("The framing is held across a step to the next image  (L)");
        });
    }
    let fit = match status.fit {
        FitMode::Fit => "fit",
        FitMode::Actual => "actual",
        FitMode::Free => return,
    };
    facts.add(ui, |ui| {
        ui.label(fit);
    });
}

/// The order the pictures go in, in a box over the count that opened it.
///
/// It stays while choices are made in it: "by date, no, the other way round" is
/// one thought, and the picture's place in the count moves as it is had.
fn sort_popover(button: &egui::Response, order: Option<Order>) -> Option<Request> {
    let frame = controls::floating(&button.ctx, crate::theme::dowel::radius::LG, egui::Margin::same(10));
    egui::Popup::from_toggle_button_response(button)
        .id(sort_id())
        .accessible_name("Sort order")
        .align(egui::RectAlign::TOP_START)
        .gap(10.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(frame)
        .show(|ui| {
            ui.set_width(266.0);
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Sort order").semibold());
                controls::key(ui, "A");
            });
            ui.add_space(6.0);

            let mut chosen = None;
            for key in SortKey::ALL {
                let on = order.is_some_and(|order| order.key == key);
                // What a choice puts first, said before it is made: "size"
                // alone does not tell whether the folder opens on the largest.
                let would = order.filter(|_| on).unwrap_or(Order::by(key));
                if Item::new(Mark::Choice(on), key.label()).note(would.first()).show(ui).clicked() && !on {
                    chosen = Some(would);
                }
            }
            controls::rule(ui);
            let mut descending = order.map(|order| order.descending);
            let ways = [
                (Some(false), Some(Icon::Ascending), "Ascending"),
                (Some(true), Some(Icon::Descending), "Descending"),
            ];
            if controls::segments(ui, "Direction", &mut descending, &ways, true)
                && let Some(descending) = descending
            {
                chosen = Some(Order {
                    descending,
                    ..order.unwrap_or_default()
                });
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                controls::key(ui, "A");
                ui.label(egui::RichText::new("next order,").small().color(crate::theme::palette(ui).dim));
                controls::key(ui, "Shift+A");
                ui.label(egui::RichText::new("reverse").small().color(crate::theme::palette(ui).dim));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                controls::hint(ui, "One order for all folders.");
            });
            chosen.map(Request::Sort)
        })
        .and_then(|shown| shown.inner)
}

/// The menu of the picture: what can be done with the file, where the pointer
/// already is.
///
/// Everything in it has a key, and says it. The menu is the way to find a key
/// out, and the way to do the thing for somebody whose hand is on the mouse.
fn context_menu(ui: &mut egui::Ui, status: &Status, programs: &Programs, menu: ContextMenu) -> (Option<Action>, Option<Request>) {
    let several = status.position.is_some();
    let shown = egui::Popup::new(menu.id, ui.ctx().clone(), menu.at, ui.layer_id())
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .open_memory(None)
        .accessible_name("Picture")
        .frame(controls::menu_frame(ui.ctx()))
        .show(|ui| {
            ui.set_width(258.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut action = None;
            let mut request = None;
            let mut ask = |pressed: bool, wanted: Request| {
                if pressed {
                    request = Some(wanted);
                }
            };

            let line = Item::new(Mark::Icon(Icon::OpenWith), "Open with").enabled(status.filed).opens().show(ui);
            if let Some(asked) = submenu(ui, &line, 240.0, |ui| open_with(ui, programs)) {
                ask(true, asked);
            }
            let line = Item::new(Mark::Icon(Icon::Folder), "Show in Explorer").enabled(status.filed);
            ask(line.show(ui).clicked(), Request::ShowInExplorer);
            let line = Item::new(Mark::Icon(Icon::Picture), "Copy image").key("Ctrl+C").enabled(status.size.is_some());
            ask(line.show(ui).clicked(), Request::CopyPicture);
            let line = Item::new(Mark::Icon(Icon::CopyPath), "Copy as path").key("Ctrl+Shift+C").enabled(status.filed);
            ask(line.show(ui).clicked(), Request::CopyPath);
            controls::rule(ui);

            let line = Item::new(Mark::Icon(Icon::Sort), "Sort order").key("A").enabled(several).opens().show(ui);
            if let Some(asked) = submenu(ui, &line, 188.0, |ui| sort_lines(ui, status.order)) {
                ask(true, asked);
            }
            let comparing = status.compared.as_ref().is_some_and(|compared| compared.layout == Layout::Side);
            let line = Item::new(Mark::Icon(Icon::SideBySide), "Compare with next")
                .key("V")
                .enabled(several || comparing)
                .on(comparing);
            if line.show(ui).clicked() {
                action = Some(Action::Compare);
            }
            let line = Item::new(Mark::Icon(Icon::Display), "Set as desktop picture").key("W").enabled(status.filed);
            ask(line.show(ui).clicked(), Request::Wallpaper);
            controls::rule(ui);

            let line = Item::new(Mark::Icon(Icon::Delete), "Delete").key("Del").enabled(status.filed);
            ask(line.show(ui).clicked(), Request::Delete);
            (action, request)
        });
    shown.map_or((None, None), |shown| shown.inner)
}

/// A menu beside the line of another that opens it, and what was chosen there.
fn submenu(ui: &egui::Ui, line: &egui::Response, width: f32, content: impl FnOnce(&mut egui::Ui) -> Option<Request>) -> Option<Request> {
    egui::containers::menu::SubMenu::new()
        .show(ui, line, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            content(ui)
        })
        .and_then(|shown| shown.inner)
}

/// The programs a picture can be handed to: the one that edits it, the ones
/// with a key of their own, and whatever Windows offers.
fn open_with(ui: &mut egui::Ui, programs: &Programs) -> Option<Request> {
    let mut chosen = None;
    let named = |program: &std::path::Path| program.file_stem().map(|name| name.to_string_lossy().into_owned());
    let editor = named(&programs.editor).unwrap_or_else(|| "The program that edits it".to_string());
    if Item::new(Mark::Icon(Icon::OpenWith), &editor).key("E").show(ui).clicked() {
        chosen = Some(Request::Edit);
    }
    for (index, program) in programs.commands.iter().enumerate() {
        let Some(name) = named(program) else { continue };
        let key = format!("Alt+{}", index + 1);
        if Item::new(Mark::Icon(Icon::OpenWith), &name).key(&key).show(ui).clicked() {
            chosen = Some(Request::Program(index + 1));
        }
    }
    controls::rule(ui);
    if Item::new(Mark::Icon(Icon::More), "Choose a program…").show(ui).clicked() {
        chosen = Some(Request::ChooseProgram);
    }
    chosen
}

/// The orders, as lines of a menu.
fn sort_lines(ui: &mut egui::Ui, order: Option<Order>) -> Option<Request> {
    let mut chosen = None;
    for key in SortKey::ALL {
        let on = order.is_some_and(|order| order.key == key);
        if Item::new(Mark::Choice(on), key.label()).show(ui).clicked() && !on {
            chosen = Some(Order::by(key));
        }
    }
    controls::rule(ui);
    for (descending, label) in [(false, "Ascending"), (true, "Descending")] {
        let on = order.is_some_and(|order| order.descending == descending);
        if Item::new(Mark::Choice(on), label).show(ui).clicked() && !on {
            chosen = Some(Order {
                descending,
                ..order.unwrap_or_default()
            });
        }
    }
    chosen.map(Request::Sort)
}

/// What the file says about itself, down the right-hand edge.
///
/// An overlay rather than a column that pushes the picture aside: the chrome
/// disappears by design, and a panel that reflowed the framing every time it
/// opened would move the thing being looked at.
///
/// Every row copies its value when clicked. A lens name, a shutter speed or a
/// coordinate is nearly always wanted somewhere else — a caption, a search, a
/// map — and reading it off the screen to type it back in is the part that
/// wastes the panel.
fn info_panel(ui: &mut egui::Ui, status: &Status) {
    egui::Panel::right("info")
        .exact_size(300.0)
        .resizable(false)
        .frame(egui::Frame::new().fill(crate::theme::panel(ui)).inner_margin(egui::Margin::symmetric(12, 10)))
        .show(ui, |ui| {
            crate::theme::over_photograph(ui);
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.label(egui::RichText::new("Info").semibold());
                ui.add_space(6.0);

                // What the viewer knows without asking the file. Always
                // present, so a screenshot with no EXIF still says something.
                if let Some((width, height)) = status.size {
                    row(ui, "Size", &format!("{width} × {height}"), true);
                }
                if let Some(format) = status.format {
                    row(ui, "Format", format.name(), false);
                }
                if let Some(depth) = status.depth {
                    row(
                        ui,
                        "Depth",
                        match depth {
                            Depth::Eight => "8-bit",
                            Depth::Sixteen => "16-bit",
                        },
                        true,
                    );
                }
                if let Some(colour) = &status.colour {
                    row(ui, "Colour", colour, false);
                }
                if let Some(bytes) = status.file_size {
                    row(ui, "File", &file_size(bytes), true);
                }
                if let Some(path) = &status.path {
                    row(ui, "Path", &path.display().to_string(), false);
                }

                // What the camera wrote. Absent for every screenshot and most
                // PNGs, which is why the section only appears when there is
                // something in it.
                let camera = status.metadata.camera();
                if !camera.is_empty() {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("Camera").semibold());
                    ui.add_space(4.0);
                    for entry in &camera {
                        row(ui, entry.label, &entry.value, entry.label != "Lens");
                    }
                }

                if let Some(place) = status.metadata.location {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("Place").semibold());
                    ui.add_space(4.0);
                    row(ui, "Coordinates", &place.as_text(), true);
                }
            });
        });
}

/// One row of the panel: a label, a value, and a click that copies the value.
///
/// `measurable` picks the font: monospace for anything with digits in it, so
/// they do not jitter, which is the reference layout's rule.
fn row(ui: &mut egui::Ui, label: &str, value: &str, measurable: bool) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let text = if measurable {
                monospace(value.to_string())
            } else {
                egui::RichText::new(value)
            };
            // A label rather than a button: the panel is a reading surface,
            // and eighteen buttons in a column would read as a form.
            let response = ui.add(egui::Label::new(text).sense(egui::Sense::click()).truncate());
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.on_hover_text("Click to copy").clicked() {
                ui.ctx().copy_text(value.to_string());
            }
        });
    });
}

/// A file size the way a person reads one.
pub(crate) fn file_size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("MB", 1024 * 1024), ("kB", 1024), ("bytes", 1)];
    for (unit, scale) in UNITS {
        if bytes >= scale {
            return if scale == 1 {
                format!("{bytes} {unit}")
            } else {
                format!("{:.1} {unit}", bytes as f64 / scale as f64)
            };
        }
    }
    format!("{bytes} bytes")
}

/// How tall the histogram's plot is, in logical points.
///
/// Tall enough for the shape of a curve to be legible, short enough that it
/// sits over a corner of the photograph rather than across it.
const HISTOGRAM_HEIGHT: f32 = 96.0;

/// How wide the histogram panel is.
///
/// One logical point per bucket plus its margins, so no column is dropped or
/// doubled by the rounding a narrower panel would force.
const HISTOGRAM_WIDTH: f32 = BUCKETS as f32 + 20.0;

/// How tall the whole panel comes out: the plot, the axis labels under it, and
/// the frame's own margins.
///
/// Used to place the panel from the bottom of the free area upwards, so it sits
/// on the status line rather than through it.
const HISTOGRAM_PANEL_HEIGHT: f32 = HISTOGRAM_HEIGHT + 34.0;

/// How much of the plot is left empty above the tallest column.
///
/// Without it the peak bucket runs into the ceiling and is drawn clipped, which
/// reads as a column that continues past the top — exactly the wrong thing for
/// a plot whose job is to show where the picture's values *stop*. Measured on a
/// flat-toned file, where one bucket holds nearly everything.
const HISTOGRAM_HEADROOM: f32 = 0.94;

// The two invariants the drawing depends on, held where the numbers are and
// checked as the crate builds rather than as a test runs: the peak column has
// to stay clear of the ceiling without wasting most of the plot, and the panel
// has to declare a height that covers the plot plus the labels under it — the
// figure it is placed by. Both were wrong in the build that reached a hands-on
// run, one clipping the tallest column and one hanging the panel through the
// status line.
const _: () = {
    assert!(HISTOGRAM_HEADROOM < 1.0, "the peak column is drawn right up to the ceiling");
    assert!(HISTOGRAM_HEADROOM > 0.8, "the plot wastes too much of its height");
    assert!(
        HISTOGRAM_PANEL_HEIGHT >= HISTOGRAM_HEIGHT + 30.0,
        "the panel does not cover the plot and the axis labels under it",
    );
};

/// What tones the picture is made of.
///
/// An overlay in the corner rather than a panel that takes a strip of window:
/// the picture keeps its framing while this is up, which is the same decision
/// the Info panel was built on — a histogram that reflows the photograph
/// changes the thing it is measuring.
///
/// It sits at the bottom left, clear of the Info panel on the right and of the
/// toolbar at the top, so the two can be read together.
///
/// Placed against the area the panels have left rather than against the window,
/// which is what a fixed offset from the bottom would do: the status line's
/// height is its text and its margins, so an offset guessed to clear it is a
/// guess that a different font size or a taller line silently invalidates.
/// Measured, the guess was already wrong — the panel hung past the bottom edge
/// and took the status line with it.
fn histogram_panel(ui: &mut egui::Ui, status: &Status) {
    // What is left of the window once the status line and any toolbar have
    // taken their strips. `available_rect_before_wrap` is what the panels
    // actually shrink; `max_rect` is the root allocation and still spans the
    // whole window, which is how the first attempt drew the panel through the
    // status line.
    let free = ui.available_rect_before_wrap();
    // The crop bar has the same corner, and the tones are worth seeing while
    // a crop is framed: they go above it.
    let crop_bar = status
        .crop
        .as_ref()
        .and_then(|_| ui.ctx().memory(|memory| memory.area_rect(egui::Id::unique("crop-bar"))))
        .map_or(0.0, |bar| bar.height() + 12.0);
    area("histogram")
        .fixed_pos(egui::pos2(free.left() + 12.0, free.bottom() - HISTOGRAM_PANEL_HEIGHT - 12.0 - crop_bar))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(crate::theme::panel(ui))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .corner_radius(crate::theme::PANEL_RADIUS)
                .show(ui, |ui| {
                    crate::theme::over_photograph(ui);
                    ui.set_width(HISTOGRAM_WIDTH);
                    match &status.histogram {
                        Some(histogram) if !histogram.is_empty() => plot_histogram(ui, histogram),
                        // Counted, and there was nothing to count.
                        Some(_) => {
                            ui.label(egui::RichText::new("Tones").semibold());
                            ui.label(egui::RichText::new("nothing but transparency").weak());
                        }
                        // The count is on its way. Said rather than shown as
                        // empty axes, which would read as a picture with no
                        // tones in it.
                        None => {
                            ui.label(egui::RichText::new("Tones").semibold());
                            ui.label(egui::RichText::new("counting…").weak());
                        }
                    }
                });
        });
}

/// Draw the four curves.
///
/// The three channels are drawn in their own colours and **added** where they
/// overlap, so a grey picture reads as one white shape rather than as whichever
/// channel happened to be painted last. Drawn as opaque rectangles in order the
/// third channel simply covers the other two: measured on a grey gradient, the
/// whole plot came out blue, because blue is drawn last. Luminance goes over
/// the top in outline: it is the curve an exposure is judged by, and it has to
/// stay readable through whatever the channels are doing underneath.
fn plot_histogram(ui: &mut egui::Ui, histogram: &Histogram) {
    let (response, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), HISTOGRAM_HEIGHT), egui::Sense::hover());
    let rect = response.rect;

    // One scale for all four curves: drawn against their own maxima, a flat
    // channel and a peaked one would look alike and a colour cast would
    // disappear. The headroom keeps the tallest column clear of the ceiling.
    let peak = histogram.peak().max(1) as f32;
    let width = rect.width() / BUCKETS as f32;
    let plot = |count: u32| (count as f32 / peak).min(1.0) * rect.height() * HISTOGRAM_HEADROOM;

    // The plot's own ground, so the curves are read against something rather
    // than against whatever part of the photograph is behind them.
    painter.rect_filled(rect, crate::theme::corner(crate::theme::dowel::radius::XS), crate::theme::PLOT_GROUND);

    // One column per bucket, its colour mixed from whichever channels reach
    // that height. Walking the buckets rather than the channels is what makes
    // the addition possible: all three counts for a bucket are in hand at once.
    for bucket in 0..BUCKETS {
        let heights = [
            plot(histogram.channels[0][bucket]),
            plot(histogram.channels[1][bucket]),
            plot(histogram.channels[2][bucket]),
        ];
        let tallest = heights[0].max(heights[1]).max(heights[2]);
        if tallest <= 0.0 {
            continue;
        }

        // The column is drawn in bands from the bottom up, each band coloured
        // by the channels still present at that height. Sorting the three
        // heights gives the band boundaries directly.
        let mut steps = heights;
        steps.sort_by(f32::total_cmp);

        let x = rect.left() + bucket as f32 * width;
        let mut from = 0.0f32;
        for boundary in steps {
            if boundary <= from {
                continue;
            }
            // Which channels still reach into this band.
            let colour = crate::theme::channels([heights[0] >= boundary, heights[1] >= boundary, heights[2] >= boundary]);
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(x, rect.bottom() - boundary), egui::pos2(x + width, rect.bottom() - from)),
                0.0,
                colour,
            );
            from = boundary;
        }
    }

    // Luminance last, as a line over the channels rather than a filled shape,
    // so it is legible whatever they are doing underneath.
    let line: Vec<egui::Pos2> = histogram
        .luma
        .iter()
        .enumerate()
        .map(|(bucket, count)| egui::pos2(rect.left() + bucket as f32 * width + width / 2.0, rect.bottom() - plot(*count)))
        .collect();
    painter.add(egui::Shape::line(line, egui::Stroke::new(1.0, crate::theme::LUMA)));

    ui.add_space(2.0);
    // What the axis means, because a histogram measured somewhere else answers
    // a different question — see the module for why it is the file's values.
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("shadows").weak().small());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new("highlights").weak().small());
        });
    });
}

/// What the eyedropper reads, beside the pointer's own end of the window.
///
/// Anchored to the top-left rather than following the pointer: a panel that
/// chased the cursor would cover the pixel being read, which is the one thing
/// the person is looking at. It sits under the toolbar's band so the two never
/// argue over the same strip.
fn eyedropper_panel(ui: &mut egui::Ui, status: &Status, units: Units, magnifier: bool) {
    area("eyedropper")
        .fixed_pos(egui::pos2(ui.max_rect().left() + 12.0, ui.max_rect().top() + TOOLBAR_HEIGHT + 12.0))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(crate::theme::panel(ui))
                .inner_margin(egui::Margin::symmetric(12, 10))
                .corner_radius(crate::theme::PANEL_RADIUS)
                .show(ui, |ui| {
                    crate::theme::over_photograph(ui);
                    ui.set_width(EYEDROPPER_WIDTH);
                    let Some(reading) = status.reading else {
                        // Off the picture: said rather than shown as a blank
                        // swatch, which would read as "black".
                        ui.label(egui::RichText::new("Colour").semibold());
                        ui.label(egui::RichText::new("point at the picture").weak());
                        return;
                    };

                    if magnifier {
                        // The pixel and its neighbours, magnified, with the
                        // one being read marked: the swatch's job done by the
                        // centre cell, and the question "which pixel is that"
                        // answered by the cells around it.
                        neighbourhood(ui, &reading.around);
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(reading.hex()).monospace().semibold());
                    } else {
                        ui.horizontal(|ui| {
                            // The colour itself, as the display shows it — a
                            // swatch drawn in the file's numbers would be a
                            // different colour from the pixel beside it.
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                rect,
                                crate::theme::corner(crate::theme::dowel::radius::XS),
                                crate::theme::pixel(reading.display),
                            );
                            ui.label(egui::RichText::new(reading.hex()).monospace().semibold());
                        });
                    }

                    ui.add_space(4.0);
                    row(ui, "File", &reading.channels(units), true);
                    // Only when it says something the line above did not: on
                    // an untagged image the two are the same number twice.
                    if reading.converted() {
                        row(
                            ui,
                            "Display",
                            &format!("{} {} {}", reading.display[0], reading.display[1], reading.display[2]),
                            false,
                        );
                    }
                    if reading.alpha != 255 {
                        row(ui, "Alpha", &reading.alpha.to_string(), true);
                    }
                    row(ui, "At", &format!("{}, {}", reading.at.0, reading.at.1), false);

                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("click to copy").weak().small());
                });
        });
}

/// The width of the eyedropper panel's contents, in points.
///
/// Wide enough for the neighbourhood with a margin to spare; the same width
/// with the magnifier off, so turning it off does not make the panel jump.
const EYEDROPPER_WIDTH: f32 = 200.0;

/// One cell of the neighbourhood, in points. Nine of them fit the panel.
const NEIGHBOURHOOD_CELL: f32 = 20.0;

const _: () = assert!(
    NEIGHBOURHOOD_CELL * NEIGHBOURHOOD_SIDE as f32 <= EYEDROPPER_WIDTH,
    "the neighbourhood is wider than the panel it sits in"
);

/// The pixels around the reading, magnified, with the one being read marked.
///
/// Every cell is painted, including the ones outside the picture, which get
/// the panel's own dark: a corner pixel's neighbourhood is mostly not there,
/// and leaving those cells unpainted would let the grid change size as the
/// pointer nears an edge.
fn neighbourhood(ui: &mut egui::Ui, around: &Neighbourhood) {
    let side = NEIGHBOURHOOD_CELL * NEIGHBOURHOOD_SIDE as f32;
    let (grid, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let painter = ui.painter();

    for row in 0..NEIGHBOURHOOD_SIDE {
        for column in 0..NEIGHBOURHOOD_SIDE {
            let cell = egui::Rect::from_min_size(
                grid.min + egui::vec2(column as f32 * NEIGHBOURHOOD_CELL, row as f32 * NEIGHBOURHOOD_CELL),
                egui::vec2(NEIGHBOURHOOD_CELL, NEIGHBOURHOOD_CELL),
            );
            let colour = match around.cell(column, row) {
                Some(pixel) => crate::theme::pixel(pixel),
                // Outside the picture: the chrome's own ground, which is not
                // a colour the file could hold, so it reads as absence rather
                // than as black.
                None => crate::theme::palette(ui).bg,
            };
            painter.rect_filled(cell, 0.0, colour);
        }
    }

    // The centre, marked in white inside black so it shows against a light
    // pixel and a dark one alike. Drawn last so no neighbour paints over it.
    let centre = egui::Rect::from_min_size(
        grid.min
            + egui::vec2(
                NEIGHBOURHOOD_RADIUS as f32 * NEIGHBOURHOOD_CELL,
                NEIGHBOURHOOD_RADIUS as f32 * NEIGHBOURHOOD_CELL,
            ),
        egui::vec2(NEIGHBOURHOOD_CELL, NEIGHBOURHOOD_CELL),
    );
    painter.rect_stroke(centre, 0.0, egui::Stroke::new(1.0, crate::theme::MARK_EDGE), egui::StrokeKind::Outside);
    painter.rect_stroke(centre, 0.0, egui::Stroke::new(1.5, crate::theme::MARK), egui::StrokeKind::Inside);
}

/// How wide the minimap is drawn, in logical points.
///
/// Small enough to sit in a corner of a photograph without becoming furniture,
/// big enough that the frame inside it is a shape rather than a dot: at a
/// tenth of the picture — a reasonable zoom to want a map at — the frame is
/// fourteen points across.
const MINIMAP_WIDTH: f32 = 140.0;

/// The thinnest the frame is allowed to be drawn, in points.
///
/// At a deep zoom the visible fraction is a hair, and a rectangle drawn to
/// scale would be thinner than its own outline — a frame that vanishes exactly
/// when the map is most needed. Held to something the eye can find instead,
/// which makes it a marker rather than a measurement at that zoom, and the
/// zoom in the status line is what states the measurement.
const MINIMAP_MIN_FRAME: f32 = 6.0;

/// Whether the minimap is on screen this frame.
///
/// The default answer is about the picture rather than the pointer: a map of a
/// photograph that is wholly on screen would point at all of itself, which is
/// furniture that says nothing. `Always` is for someone who would rather have
/// the thumbnail there than have it appear and disappear as they zoom.
fn minimap_wanted(minimap: Minimap, status: &Status) -> bool {
    if status.thumbnail.is_none() {
        return false;
    }
    match minimap {
        Minimap::Never => false,
        Minimap::Always => true,
        // A whisker under the whole, so a picture fitted to the window — where
        // the fractions come out at one but for floating-point dust — counts
        // as wholly visible rather than as a map worth showing.
        Minimap::Zoomed => status.visible.2 < 0.999 || status.visible.3 < 0.999,
    }
}

/// Where in the picture the window is: the whole image small, with the visible
/// part framed.
///
/// Bottom right, which is the corner the other panels leave alone: the
/// histogram sits bottom left and the Info panel takes the right edge from the
/// top. Placed against the area the panels have left rather than against the
/// window, for the reason the histogram is — the status line's height is its
/// text, and an offset guessed to clear it is a guess.
fn minimap_panel(ui: &mut egui::Ui, status: &Status, texture: &mut Option<(egui::TextureHandle, usize)>) {
    let Some(thumbnail) = &status.thumbnail else {
        return;
    };
    if thumbnail.width == 0 || thumbnail.height == 0 {
        return;
    }

    // The picture's proportions decide the height; only the width is fixed.
    let height = MINIMAP_WIDTH * thumbnail.height as f32 / thumbnail.width as f32;
    let free = ui.available_rect_before_wrap();

    // Uploaded once per picture. The key is the copy's own length, which
    // changes with the picture and not with the framing: re-uploading inside a
    // drag is precisely the cost this panel must not have.
    let handle = match texture {
        Some((handle, key)) if *key == thumbnail.pixels.len() => handle.clone(),
        _ => {
            let image = egui::ColorImage::from_rgb([thumbnail.width as usize, thumbnail.height as usize], &thumbnail.pixels);
            let handle = ui.ctx().load_texture("minimap", image, egui::TextureOptions::LINEAR);
            *texture = Some((handle.clone(), thumbnail.pixels.len()));
            handle
        }
    };

    area("minimap")
        .fixed_pos(egui::pos2(free.right() - MINIMAP_WIDTH - 22.0, free.bottom() - height - 22.0))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(crate::theme::panel(ui))
                .inner_margin(egui::Margin::same(5))
                .corner_radius(crate::theme::PANEL_RADIUS)
                .show(ui, |ui| {
                    let (map, _) = ui.allocate_exact_size(egui::vec2(MINIMAP_WIDTH, height), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.image(
                        handle.id(),
                        map,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        crate::theme::UNTINTED,
                    );
                    frame_on_map(painter, map, status.visible);
                });
        });
}

/// Where on the map the frame goes: the visible fraction in the map's own
/// points, widened if it came out too thin to find, and held inside the map.
///
/// Separated from the drawing so the property the panel exists for — the frame
/// points at the part of the picture on screen — is checkable without a
/// painter or a screenshot.
fn framed(map: egui::Rect, visible: (f32, f32, f32, f32)) -> egui::Rect {
    let (left, top, width, height) = visible;

    // The frame in points, then widened if it came out too thin to see. The
    // widening is centred on where the frame actually is, so it still points
    // at the right part rather than growing from one corner.
    let mut rect = egui::Rect::from_min_size(
        map.min + egui::vec2(left * map.width(), top * map.height()),
        egui::vec2(width * map.width(), height * map.height()),
    );
    if rect.width() < MINIMAP_MIN_FRAME {
        rect = rect.expand2(egui::vec2((MINIMAP_MIN_FRAME - rect.width()) / 2.0, 0.0));
    }
    if rect.height() < MINIMAP_MIN_FRAME {
        rect = rect.expand2(egui::vec2(0.0, (MINIMAP_MIN_FRAME - rect.height()) / 2.0));
    }
    // Held inside the map after the widening, which can push it past an edge
    // when the visible part is against one.
    rect.translate(egui::vec2(
        (map.left() - rect.left()).max(0.0) + (map.right() - rect.right()).min(0.0),
        (map.top() - rect.top()).max(0.0) + (map.bottom() - rect.bottom()).min(0.0),
    ))
}

/// The rectangle saying which part of the map is on screen.
///
/// Drawn in white inside black, the way the eyedropper marks its centre: a
/// single-coloured outline disappears into whichever photograph it lands on,
/// and a map whose frame cannot be found is a map that has stopped answering.
fn frame_on_map(painter: &egui::Painter, map: egui::Rect, visible: (f32, f32, f32, f32)) {
    let rect = framed(map, visible);

    // What is off screen, dimmed, so the frame reads as "this part" rather
    // than as a rectangle drawn on a picture.
    let shade = crate::theme::SHADE;
    for outside in [
        egui::Rect::from_min_max(map.min, egui::pos2(map.right(), rect.top())),
        egui::Rect::from_min_max(egui::pos2(map.left(), rect.bottom()), map.max),
        egui::Rect::from_min_max(egui::pos2(map.left(), rect.top()), egui::pos2(rect.left(), rect.bottom())),
        egui::Rect::from_min_max(egui::pos2(rect.right(), rect.top()), egui::pos2(map.right(), rect.bottom())),
    ] {
        if outside.width() > 0.0 && outside.height() > 0.0 {
            painter.rect_filled(outside, 0.0, shade);
        }
    }

    painter.rect_stroke(rect, 0.0, egui::Stroke::new(3.0, crate::theme::MARK_EDGE), egui::StrokeKind::Outside);
    painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.5, crate::theme::MARK), egui::StrokeKind::Inside);
}

/// A save in the making: what the box is showing before anything is written.
pub struct Saving {
    /// The name without its extension. The format supplies that.
    stem: String,
    target: crate::export::Target,
    /// Whether to convert the colour to sRGB rather than hand the profile
    /// along with the numbers.
    bake: bool,
    /// JPEG quality. The lossless formats ignore it, and the box hides it for
    /// them (`Target::is_lossy`).
    quality: u8,
    /// What this choice would cost, as the export module words it. Refreshed
    /// each frame, because it changes with the format chosen in the box.
    losses: Vec<String>,
}

/// What the save box decided this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saved {
    /// Write the picture this way.
    As {
        name: String,
        target: crate::export::Target,
        bake: bool,
        quality: u8,
    },
    /// Put the box away and write nothing.
    Cancelled,
}

/// The room between one thing a dialog asks and the next.
const BLOCK: f32 = 12.0;

/// The inside of a dialog that asks one thing.
fn body<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 14)).show(ui, add).inner
}

/// What a control below it is about.
fn dim(ui: &mut egui::Ui, words: &str) {
    ui.label(egui::RichText::new(words).color(crate::theme::palette(ui).dim));
}

/// The two answers to a dialog, and the keys that give them: `true` for the one
/// that does it, `false` for the one that does not.
fn answers(ui: &mut egui::Ui, does: &str, keys: &str) -> Option<bool> {
    ui.horizontal(|ui| {
        let mut answer = None;
        if controls::button(ui, does).clicked() {
            answer = Some(true);
        }
        if controls::button(ui, "Cancel").clicked() {
            answer = Some(false);
        }
        controls::hint(ui, keys);
        answer
    })
    .inner
}

/// The save box: choose a format and a colour, and say what each costs.
///
/// Everything it can lose is stated here rather than reported afterwards. A
/// file that has already been written is a poor place to learn that its
/// highlights are gone.
fn save_box(ui: &mut egui::Ui, saving: &mut Saving, focused: &mut bool) -> Option<Saved> {
    let (closed, outcome) = controls::dialog(ui, "save", "Save as", "Close without saving (Esc)", 440.0, Over::Everything, |ui| {
        body(ui, |ui| {
            let mut outcome = None;
            let field = ui.add(controls::field(&mut saving.stem, "a name for the new file").desired_width(f32::INFINITY));
            if !*focused {
                field.request_focus();
                *focused = true;
            }
            // The whole stem, selected: unlike a rename, the name offered here
            // is a suggestion rather than the file's own, so typing over all
            // of it is the common case.
            if field.gained_focus() {
                let end = saving.stem.chars().count();
                select_range(ui, field.id, 0, end);
            }

            ui.add_space(BLOCK);
            let targets: Vec<_> = crate::export::Target::ALL.iter().map(|target| (*target, target.label())).collect();
            choice(ui, "Format", &mut saving.target, &targets);
            controls::hint(ui, &format!("The name ends in .{}", saving.target.extension()));

            if saving.target.is_lossy() {
                ui.add_space(BLOCK);
                dim(ui, "Quality");
                controls::slider(ui, egui::Slider::new(&mut saving.quality, 1..=100));
            }

            ui.add_space(BLOCK);
            controls::check(ui, &mut saving.bake, "Bake the colour into sRGB");
            controls::hint_under(
                ui,
                if saving.bake {
                    "The colour you see is written into the numbers. For anywhere that ignores a profile."
                } else {
                    "The file's own numbers, with its profile alongside. Nothing is converted."
                },
            );

            // What this choice costs, in the export module's own words: the
            // code that writes the file is the one that knows, and a second
            // wording here would be a second thing to keep true.
            if !saving.losses.is_empty() {
                ui.add_space(6.0);
                for loss in &saving.losses {
                    controls::hint(ui, loss);
                }
            }

            ui.add_space(BLOCK);
            match answers(ui, "Save", "Enter to save, Esc to cancel") {
                Some(true) => outcome = Some(saving.committed()),
                Some(false) => outcome = Some(Saved::Cancelled),
                None => {}
            }

            if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                outcome = Some(saving.committed());
            }
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                outcome = Some(Saved::Cancelled);
            }
            outcome
        })
    });
    let outcome = if closed { Some(Saved::Cancelled) } else { outcome };

    // An empty name is not a save, the same way an empty one is not a rename.
    match outcome {
        Some(Saved::As { ref name, .. }) if name.trim().is_empty() => Some(Saved::Cancelled),
        other => other,
    }
}

impl Saving {
    /// What this box is asking for, as the application will receive it.
    ///
    /// An extension typed into the name decides the format, rather than being
    /// appended to by a second one: someone who types "gull.png" while the
    /// buttons say JPEG means a PNG, and a viewer that wrote "gull.png.jpg"
    /// would be arguing with them. Anything else — "v2.final", a name with a
    /// dot in it — is a name, and the chosen format still supplies the
    /// extension.
    fn committed(&self) -> Saved {
        let typed = self.stem.trim();
        let named = std::path::Path::new(typed)
            .extension()
            .and_then(|extension| crate::export::Target::from_extension(&extension.to_string_lossy()));

        match named {
            Some(target) => Saved::As {
                name: typed.to_string(),
                target,
                bake: self.bake,
                quality: self.quality,
            },
            None => Saved::As {
                name: format!("{typed}.{}", self.target.extension()),
                target: self.target,
                bake: self.bake,
                quality: self.quality,
            },
        }
    }
}

/// A clean copy in the making: what the box is showing before anything is
/// written.
pub struct Cleaning {
    /// The file's name, so the box can say what it is about.
    name: String,
    /// What the file was found to be carrying.
    found: crate::scrub::Found,
    /// How the picture would have to be turned for its orientation tag to
    /// become unnecessary, in words, or `None` when it is already upright.
    turn: Option<String>,
    /// Whether that turn can be baked into the pixels without an encoder.
    bakeable: bool,
    keep: crate::scrub::Keep,
    bake_turn: bool,
}

/// What the clean-copy box decided this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cleaned {
    /// Write a clean copy this way.
    Copy {
        keep: crate::scrub::Keep,
        /// Whether to turn the pixels so the orientation tag can go.
        bake_turn: bool,
    },
    /// Put the box away and write nothing.
    Cancelled,
}

/// The clean-copy box: say what the file is carrying, and what will be left.
///
/// Built around naming what goes rather than asking for trust. "Strip metadata"
/// on its own is a promise a person cannot check; "EXIF, XMP (4.2 kB)" is a
/// statement they can weigh, and it is the module that does the work which
/// supplies it.
///
/// The orientation gets its own line because it is the one field that is both
/// metadata and load-bearing: strip it from a photograph taken sideways and the
/// picture is shown sideways ever after. So the box offers to put the turn into
/// the pixels first, and when that cannot be done without an encoder it says so
/// instead of silently doing one or the other.
fn clean_box(ui: &mut egui::Ui, cleaning: &mut Cleaning) -> Option<Cleaned> {
    let title = "Save a clean copy";
    let (closed, outcome) = controls::dialog(ui, "clean", title, "Close without saving (Esc)", 460.0, Over::Everything, |ui| {
        body(ui, |ui| {
            ui.label(egui::RichText::new(&cleaning.name).semibold());
            ui.add_space(4.0);

            // What is there, named. The one line a person reads to decide.
            ui.label(format!("Carries: {}", cleaning.found.describe()));
            controls::hint(
                ui,
                "The picture itself is copied across untouched — no encoder runs, so nothing is re-compressed.",
            );

            ui.add_space(BLOCK);
            let turn = match cleaning.turn.as_deref() {
                Some(turn) => format!("Turn the pixels {turn}, so the orientation can go"),
                None => "Turn the pixels (this one is already upright)".to_string(),
            };
            controls::check(ui, &mut cleaning.bake_turn, &turn);
            if cleaning.turn.is_some() {
                controls::hint_under(
                    ui,
                    if cleaning.bakeable {
                        "Done by moving the compression's own coefficients: the picture is not decoded, and nothing is re-compressed."
                    } else {
                        "This file's pixels cannot be turned without re-compressing them, so the orientation tag is kept instead. Everything else still goes."
                    },
                );
            }
            ui.add_space(6.0);
            let mut strip_profile = cleaning.keep == crate::scrub::Keep::Nothing;
            controls::check(ui, &mut strip_profile, "Take the colour profile too");
            cleaning.keep = if strip_profile {
                crate::scrub::Keep::Nothing
            } else {
                crate::scrub::Keep::Profile
            };
            controls::hint_under(
                ui,
                if strip_profile {
                    "The file will state nothing about its colour, and whoever opens it will read the numbers as sRGB. Right only if that is what they are."
                } else {
                    "Kept. A profile says nothing about you, the camera or the place — and a picture without one is not anonymous, it is wrong."
                },
            );

            ui.add_space(BLOCK);
            let copy = Cleaned::Copy {
                keep: cleaning.keep,
                bake_turn: cleaning.bake_turn,
            };
            let mut outcome = match answers(ui, "Save a copy", "Enter to save, Esc to cancel") {
                Some(true) => Some(copy),
                Some(false) => Some(Cleaned::Cancelled),
                None => None,
            };
            if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                outcome = Some(Cleaned::Copy {
                    keep: cleaning.keep,
                    bake_turn: cleaning.bake_turn,
                });
            }
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                outcome = Some(Cleaned::Cancelled);
            }
            outcome
        })
    });
    if closed { Some(Cleaned::Cancelled) } else { outcome }
}

/// What a one-line box is asking for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asking {
    /// A new name for the file on screen (`F2`).
    Name,
    /// A pattern for the names the arrow keys walk (`Ctrl+F`).
    Pattern,
}

impl Asking {
    /// The box's title.
    fn title(self) -> &'static str {
        match self {
            Self::Name => "Rename",
            Self::Pattern => "Walk only the names that match",
        }
    }

    /// What the empty field says it wants.
    fn hint(self) -> &'static str {
        match self {
            Self::Name => "a name for this file",
            Self::Pattern => "*.png, IMG_????.jpg, or a word in the name",
        }
    }

    /// The button that commits.
    fn commit(self) -> &'static str {
        match self {
            Self::Name => "Rename",
            Self::Pattern => "Walk these",
        }
    }

    /// The line under the field.
    fn help(self) -> &'static str {
        match self {
            Self::Name => "Enter to rename, Esc to cancel",
            Self::Pattern => "Enter to walk them, an empty box for every name, Esc to cancel",
        }
    }
}

/// A one-line box while it is up.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Typing {
    asking: Asking,
    text: String,
}

/// What a one-line box decided this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Typed {
    /// Commit this text.
    Commit(String),
    /// Put the box away and change nothing.
    Cancelled,
}

/// A one-line box: a new name for the file on screen, or a pattern for the
/// names to walk.
///
/// Centred like the colour passport, and for the same reason — this is done
/// deliberately, once, and the picture behind it is not what is being read
/// while it is up.
///
/// Enter commits, Escape cancels, and the box takes the keyboard while it is
/// open so that typing a name does not also step through the folder and
/// toggle the zebra. That last part is the application's job: this reports
/// that it is open, and the application stops answering keys.
fn line_box(ui: &mut egui::Ui, typing: &mut Typing, focused: &mut bool) -> Option<Typed> {
    let asking = typing.asking;
    let (closed, outcome) = controls::dialog(ui, "line", asking.title(), "Close and change nothing (Esc)", 420.0, Over::Everything, |ui| {
        body(ui, |ui| {
            let field = ui.add(controls::field(&mut typing.text, asking.hint()).desired_width(f32::INFINITY));

            // Focus on the frame after the box appears: egui gives focus to a
            // widget by id, and the widget does not exist until it has been
            // laid out once.
            if !*focused {
                field.request_focus();
                *focused = true;
            }

            // Done once, on the frame focus is taken, or every keystroke would
            // put the selection back and the box could not be edited at all.
            if field.gained_focus() {
                match asking {
                    // The name without its extension, selected, so typing
                    // replaces the name and leaves ".jpg" alone — the common
                    // case.
                    Asking::Name => {
                        if let Some(stem) = typing.text.rfind('.').filter(|dot| *dot > 0) {
                            select_range(ui, field.id, 0, stem);
                        }
                    }
                    // The whole pattern: a new one is typed over it, and the
                    // old one is a key away from being edited instead.
                    Asking::Pattern => select_range(ui, field.id, 0, typing.text.chars().count()),
                }
            }

            ui.add_space(BLOCK);
            let mut outcome = match answers(ui, asking.commit(), asking.help()) {
                Some(true) => Some(Typed::Commit(typing.text.clone())),
                Some(false) => Some(Typed::Cancelled),
                None => None,
            };

            // Enter commits from inside the field, which is where the hands
            // already are.
            if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                outcome = Some(Typed::Commit(typing.text.clone()));
            }
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                outcome = Some(Typed::Cancelled);
            }
            outcome
        })
    });
    let outcome = if closed { Some(Typed::Cancelled) } else { outcome };

    // An empty name is not a rename. Treated as a cancel rather than handed
    // to the file layer, which would refuse it with a message about something
    // the person can see for themselves. An empty pattern is an answer: every
    // name again.
    match outcome {
        Some(Typed::Commit(text)) if asking == Asking::Name && text.trim().is_empty() => Some(Typed::Cancelled),
        other => other,
    }
}

/// Select part of the text in a `TextEdit`, by character index.
///
/// egui keeps the cursor in the widget's own state rather than in the string,
/// so a selection is set by writing that state back.
fn select_range(ui: &egui::Ui, id: egui::Id, from: usize, to: usize) {
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) else {
        return;
    };
    let range = egui::text::CCursorRange::two(egui::text::CCursor::new(from), egui::text::CCursor::new(to));
    state.cursor.set_char_range(Some(range));
    state.store(ui.ctx(), id);
}

/// The colour path, spelled out.
///
/// Centred like the key sheet rather than tucked in a corner: this is read
/// once, deliberately, to answer a question — not watched while working, the
/// way the histogram and the eyedropper are.
///
/// Returns what was pressed, and whether that was the cross.
fn passport_panel(ui: &mut egui::Ui, passport: &Passport) -> (Option<Action>, bool) {
    let (closed, action) = controls::dialog(ui, "colour", "Colour", "Close (Esc)", 440.0, Over::Picture, |ui| {
        body(ui, |ui| {
            ui.label(passport.summary());
            ui.add_space(BLOCK);

            egui::Grid::new("passport").num_columns(2).spacing([18.0, 4.0]).show(ui, |ui| {
                // The two ends of the path, named as the profiles name
                // themselves rather than as the viewer's guess at what they
                // are.
                dim(ui, "This file");
                ui.label(match &passport.source {
                    Some(name) => name.clone(),
                    // Not "sRGB": an untagged file is passed through rather
                    // than assumed, which is the whole point of ADR 0005.
                    None => "says nothing".to_string(),
                });
                ui.end_row();

                dim(ui, "This display");
                ui.label(passport.display.clone().unwrap_or_else(|| "unnamed".to_string()));
                ui.end_row();

                dim(ui, "Between them");
                ui.label(if passport.converting {
                    format!("converted, moving a primary by up to {:.0}%", passport.distance * 100.0)
                } else {
                    "nothing to convert".to_string()
                });
                ui.end_row();
            });

            ui.add_space(BLOCK);
            controls::hint(ui, "The conversion happens on the GPU, per frame, from the pixels as the file stored them.");
            ui.add_space(BLOCK);
            // The question this panel answers is usually asked of somebody
            // else — "why does it look wrong here" — and the answer has to
            // travel whole: a screenshot of a dialog is not something anyone
            // can search, quote or paste into an issue.
            let copy = controls::button(ui, "Copy as Markdown");
            let copy = controls::tip(copy, "The whole passport, as a block to paste into a chat or an issue", "Shift+K");
            copy.clicked().then_some(Action::CopyPassport)
        })
    });
    (action, closed)
}

/// Every key there is, because the chrome does not advertise them.
///
/// In as many columns as the window has room for, and scrolled when even that
/// is not enough: the list outgrew a laptop's screen at 150% some versions ago,
/// and one that runs off the bottom hides exactly the keys nobody remembers.
///
/// Returns whether its cross was pressed.
fn key_sheet(ui: &mut egui::Ui, sorting_set: bool, programs_set: bool, hotkey: Option<&str>) -> bool {
    let window = ui.ctx().content_rect();
    let columns = if window.width() >= 980.0 { 2 } else { 1 };
    let width = if columns == 2 { 940.0 } else { (window.width() - 32.0).clamp(280.0, 560.0) };
    let height = (window.height() - 180.0).max(120.0);
    let (closed, _) = controls::dialog(ui, "keys", "Keys", "Close the list (Esc)", width, Over::Picture, |ui| {
        body(ui, |ui| {
            crate::theme::over_photograph(ui);
            egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                let share = KEYS.len().div_ceil(columns);
                ui.columns(columns, |places| {
                    for (place, keys) in places.iter_mut().zip(KEYS.chunks(share)) {
                        egui::Grid::new(("keys", keys.as_ptr() as usize))
                            .num_columns(2)
                            .spacing([16.0, 4.0])
                            .show(place, |ui| {
                                for (key, action) in keys {
                                    // The hotkey's row names the key this viewer
                                    // is actually listening for: the list holds
                                    // the default, and a person who chose
                                    // another should not be told the old one.
                                    let key = match *key {
                                        HOTKEY_ROW => hotkey.unwrap_or("(off)"),
                                        other => other,
                                    };
                                    ui.label(monospace(key));
                                    ui.add(egui::Label::new(*action).wrap());
                                    ui.end_row();
                                }
                            });
                    }
                });
            });
            ui.add_space(8.0);
            if !sorting_set {
                controls::hint(ui, "The digit keys have no folders yet — set them in Settings, under Files.");
            }
            if !programs_set {
                controls::hint(ui, "Alt and a digit have no programs yet — set them in Settings, under Programs.");
            }
            controls::hint(ui, TOOLBAR_HINT);
        });
    });
    closed
}

/// The settings, sections down the left and the chosen one on the right.
///
/// Returns whether anything was changed. The caller writes the file and puts
/// the change into effect at once: a setting that waited for a restart would
/// be a setting nobody can judge while choosing it.
///
/// Every control here edits the config in place. There is no OK button and
/// nothing to apply — the dialog is a view onto the settings, not a copy of
/// them that has to be reconciled.
#[allow(clippy::too_many_arguments)]
fn settings_dialog(
    ui: &mut egui::Ui,
    config: &mut Config,
    section: &mut Section,
    closed: &mut bool,
    wallpaper: Option<&str>,
    stop: &mut bool,
    hotkey_text: &mut Option<String>,
    hotkey_status: Option<&str>,
    update_status: Option<&str>,
    resident_status: Option<&str>,
    check_updates: &mut bool,
) -> bool {
    // A fixed size rather than whatever the tallest section wants: the
    // sections are not all the same height, and the shortest must not make the
    // window jump when it is picked. Less only where the window has less.
    let window = ui.ctx().content_rect().shrink(16.0);
    let width = SETTINGS_SIZE.x.min(window.width());
    // The title, the line at the foot and the two rules between them.
    let height = (SETTINGS_SIZE.y.min(window.height()) - 82.0).max(120.0);

    // A narrow window takes from the list first: its names are short, and what
    // is on the right has sliders and paths in it.
    let sections_width = if width < NARROW_SETTINGS { NARROW_SECTIONS } else { SECTIONS_WIDTH };

    let (cross, edited) = controls::dialog(ui, "settings", "Settings", "Close settings (Esc)", width, Over::Everything, |ui| {
        let edited = ui
            .horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                // Both halves are columns, said outright: a frame lays out the
                // way the row it stands in does.
                let column = egui::Layout::top_down(egui::Align::Min);
                let list = egui::vec2(sections_width, height);
                let sections = ui.allocate_ui_with_layout(list, column, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.set_width(sections_width - 16.0);
                        ui.set_height(height - 16.0);
                        // In a low window the list is longer than the room, and would push the cross off the top.
                        egui::ScrollArea::vertical().id_salt("sections").max_height(height - 16.0).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for choice in Section::ALL {
                                if controls::nav_row(ui, choice.name(), *section == choice).clicked() {
                                    *section = choice;
                                }
                            }
                        });
                    })
                });
                let line = sections.response.rect.right_top();
                ui.painter()
                    .vline(line.x, line.y..=line.y + height, egui::Stroke::new(1.0, crate::theme::palette(ui).line));

                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), column, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(section.name())
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = crate::theme::ITEM_SPACING;
                            let margin = egui::Margin::symmetric(20, 14);
                            let room = ui.available_width() - margin.sum().x;
                            ui.spacing_mut().slider_width = (room - SLIDER_FIGURE).clamp(60.0, 220.0);
                            egui::Frame::new()
                                .inner_margin(margin)
                                .show(ui, |ui| match *section {
                                    Section::Gestures => gestures_section(ui, &mut config.gestures),
                                    Section::Files => files_section(ui, &mut config.sorting),
                                    Section::Programs => programs_section(ui, &mut config.programs),
                                    Section::Appearance => appearance_section(ui, &mut config.appearance),
                                    Section::Opening => opening_section(ui, &mut config.behaviour, hotkey_text, hotkey_status),
                                    Section::Slideshow => slideshow_section(ui, &mut config.slideshow),
                                    Section::Tools => tools_section(ui, &mut config.tools),
                                    Section::Sending => sending_section(ui, &mut config.sending),
                                    Section::Desktop => desktop_section(ui, &mut config.wallpaper, wallpaper, stop),
                                    Section::Updates => updates_section(ui, &mut config.updates, update_status, resident_status, check_updates),
                                })
                                .inner
                        })
                        .inner
                })
                .inner
            })
            .inner;
        controls::edge(ui);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
            controls::hint(ui, SETTINGS_HINT);
        });
        edited
    });

    // The cross was pressed. Reported the same way an edit is, so the caller
    // puts the dialog away rather than the dialog reaching for the interface.
    if cross {
        *closed = true;
    }

    edited
}

/// How big the settings are, in a window that has room for them.
const SETTINGS_SIZE: egui::Vec2 = egui::vec2(720.0, 600.0);

/// How wide the list of sections is.
const SECTIONS_WIDTH: f32 = 168.0;

/// The same where the settings are narrower than [`NARROW_SETTINGS`].
const NARROW_SECTIONS: f32 = 116.0;

/// The width under which the settings are short of room.
const NARROW_SETTINGS: f32 = 560.0;

/// What a slider's figure and the space before it take.
const SLIDER_FIGURE: f32 = 84.0;

/// What the settings dialog says about itself, where a person would read it.
const SETTINGS_HINT: &str = "Changes take effect at once. Esc closes.";

/// The name of a section, at its top.
fn title(ui: &mut egui::Ui, words: &str) {
    ui.label(egui::RichText::new(words).heading());
    ui.add_space(8.0);
}

/// The name of a second subject in the same section.
fn subtitle(ui: &mut egui::Ui, words: &str) {
    ui.add_space(18.0);
    ui.label(egui::RichText::new(words).semibold());
}

/// The wheel and the mouse.
fn gestures_section(ui: &mut egui::Ui, gestures: &mut Gestures) -> bool {
    let mut edited = false;
    title(ui, "Gestures");

    edited |= choice(ui, "Wheel", &mut gestures.wheel, &[(Wheel::Zoom, "zoom"), (Wheel::Step, "next image")]);
    // Said rather than left to be discovered: the setting chooses which
    // gesture is the bare one, and a person who wants the other needs to know
    // it did not go away.
    controls::hint(
        ui,
        match gestures.wheel {
            Wheel::Zoom => "Ctrl+wheel steps through the folder.",
            Wheel::Step => "Ctrl+wheel zooms.",
        },
    );
    ui.add_space(BLOCK);

    edited |= controls::check(ui, &mut gestures.invert_wheel, "Reverse the wheel's direction").changed();
    edited |= controls::check(ui, &mut gestures.middle_toggles, "Middle click toggles fit and 100%").changed();

    ui.add_space(BLOCK);
    dim(ui, "Zoom per notch");
    edited |= controls::slider(
        ui,
        egui::Slider::new(&mut gestures.zoom_step, MIN_ZOOM_STEP..=MAX_ZOOM_STEP)
            .custom_formatter(|value, _| format!("{:.0}%", (value - 1.0) * 100.0))
            .custom_parser(|text| text.trim_end_matches('%').parse::<f64>().ok().map(|percent| percent / 100.0 + 1.0)),
    )
    .changed();

    edited
}

/// What is on screen besides the picture.
fn appearance_section(ui: &mut egui::Ui, appearance: &mut Appearance) -> bool {
    let mut edited = false;
    title(ui, "View");

    edited |= chrome_choice(ui, "Toolbar", &mut appearance.toolbar);
    ui.add_space(BLOCK);
    edited |= chrome_choice(ui, "Status line", &mut appearance.status_line);
    ui.add_space(BLOCK);
    edited |= choice(
        ui,
        "Minimap",
        &mut appearance.minimap,
        &[(Minimap::Zoomed, "when zoomed"), (Minimap::Always, "always"), (Minimap::Never, "never")],
    );
    controls::hint(ui, "Where in the picture the window is, once part of it is off screen.");

    ui.add_space(BLOCK);
    let backdrops: Vec<_> = Backdrop::ALL.into_iter().map(|backdrop| (backdrop, backdrop.label())).collect();
    edited |= choice(ui, "Behind transparency", &mut appearance.backdrop, &backdrops);
    controls::hint(ui, "Where B starts. It still walks the four for the session.");

    ui.add_space(BLOCK);
    // The decision, said where someone would go looking for the switch that
    // is not here. See the reference layout: the scene behind a photograph
    // stays dark so the photograph is what is lit.
    controls::hint(
        ui,
        "The viewer is dark by decision: the scene behind a photograph stays dark so the photograph is what is lit.",
    );

    edited
}

/// A path in the settings, typed: the key it answers to, and the box.
///
/// Edited as text, so an empty box means "none" and there is nothing to clear
/// separately.
fn path_row(ui: &mut egui::Ui, key: &str, path: &mut std::path::PathBuf, hint: &str) -> bool {
    ui.horizontal(|ui| {
        let (place, _) = ui.allocate_exact_size(egui::vec2(52.0, 32.0), egui::Sense::hover());
        let dim = crate::theme::palette(ui).dim;
        ui.painter().text(
            place.left_center(),
            egui::Align2::LEFT_CENTER,
            key,
            egui::TextStyle::Monospace.resolve(ui.style()),
            dim,
        );
        let mut text = path.to_string_lossy().into_owned();
        let changed = ui.add(controls::field(&mut text, hint).desired_width(f32::INFINITY)).changed();
        if changed {
            *path = std::path::PathBuf::from(text.trim());
        }
        changed
    })
    .inner
}

/// The folders the digit keys sort a picture into.
///
/// Nine rows, all of them shown even when empty: a list that grows as it is
/// filled in would make "which key is free" a question you answer by counting,
/// and the keys are fixed anyway.
///
/// The path is typed rather than picked from a folder dialog. A dialog needs
/// the shell's own picker on a thread that is not the one drawing the picture,
/// which is a version of its own; typing works today, and a path can be pasted
/// from an Explorer window with Ctrl+V.
fn files_section(ui: &mut egui::Ui, sorting: &mut Sorting) -> bool {
    title(ui, "Sorting folders");
    controls::hint(
        ui,
        "Ctrl and a digit move the picture there; add Shift to copy it. The folder is made if it is not there yet.",
    );
    ui.add_space(8.0);

    let mut edited = false;
    for (index, folder) in sorting.folders.iter_mut().enumerate() {
        edited |= path_row(ui, &format!("Ctrl+{}", index + 1), folder, "no folder set");
    }
    edited
}

/// The programs the keys hand the picture to.
///
/// The editor first, because it is the one key that works before anything is
/// filled in: left empty it asks Windows for whatever edits the file, which is
/// what most people want and nobody should have to configure.
///
/// Typed rather than picked, for the same reason the sorting folders are: the
/// shell's picker needs a thread of its own, and a path pastes from Explorer.
fn programs_section(ui: &mut egui::Ui, programs: &mut Programs) -> bool {
    title(ui, "Programs");
    controls::hint(
        ui,
        "What E opens the picture in. Left empty, Windows picks the program registered to edit that kind of file.",
    );
    ui.add_space(4.0);
    let mut edited = path_row(ui, "E", &mut programs.editor, "whatever Windows uses");

    ui.add_space(BLOCK);
    controls::hint(
        ui,
        "Alt and a digit open the picture in one of these, and they are the programs the right-click menu offers.",
    );
    ui.add_space(4.0);
    for (index, program) in programs.commands.iter_mut().enumerate() {
        edited |= path_row(ui, &format!("Alt+{}", index + 1), program, "no program set");
    }
    edited
}

/// How an image arrives, and what the folder does.
fn opening_section(ui: &mut egui::Ui, behaviour: &mut Behaviour, hotkey_text: &mut Option<String>, hotkey_status: Option<&str>) -> bool {
    let mut edited = false;
    title(ui, "Opening");

    edited |= choice(
        ui,
        "Show at",
        &mut behaviour.opening,
        &[(Opening::Fit, "fit to window"), (Opening::Actual, "100%")],
    );
    ui.add_space(BLOCK);

    edited |= controls::check(ui, &mut behaviour.hold_zoom, "Hold the framing across a step").changed();
    controls::hint_under(ui, "What the L key toggles for one session.");
    edited |= controls::check(ui, &mut behaviour.wrap, "Step past the last image to the first").changed();
    ui.add_space(BLOCK);

    // The key alone is asked for here, and the way round it is usually meant
    // comes with it: the row under it turns it over.
    let mut key = behaviour.order.key;
    let keys: Vec<(SortKey, String)> = SortKey::ALL.into_iter().map(|key| (key, key.label().to_lowercase())).collect();
    let keys: Vec<(SortKey, &str)> = keys.iter().map(|(key, label)| (*key, label.as_str())).collect();
    if choice(ui, "Order", &mut key, &keys) {
        behaviour.order = Order::by(key);
        edited = true;
    }
    ui.add_space(BLOCK);
    edited |= choice(ui, "Direction", &mut behaviour.order.descending, &[(false, "ascending"), (true, "descending")]);
    controls::hint(
        ui,
        &format!("{}, in every folder. The count in the status line opens the same choice.", {
            let first = behaviour.order.first();
            format!("{}{}", first[..1].to_uppercase(), &first[1..])
        }),
    );

    edited |= hotkey_field(ui, &mut behaviour.hotkey, hotkey_text, hotkey_status);

    edited
}

/// Whether nitid keeps itself current, and what that means.
///
/// Says everything that leaves the machine, here where the switch is: anyone
/// wondering whether to leave this on is owed that sentence.
fn updates_section(ui: &mut egui::Ui, updates: &mut Updates, status: Option<&str>, resident: Option<&str>, check: &mut bool) -> bool {
    let mut edited = false;
    title(ui, "Updates");

    if let Some(status) = status {
        ui.label(status);
        ui.add_space(8.0);
    }
    if controls::button(ui, "Check for updates").clicked() {
        *check = true;
    }
    ui.add_space(BLOCK);

    let mut automatic = *updates == Updates::Automatic;
    if controls::check(ui, &mut automatic, "Keep nitid up to date").changed() {
        *updates = if automatic { Updates::Automatic } else { Updates::Off };
        edited = true;
    }
    controls::hint_under(
        ui,
        "Once a day nitid asks GitHub whether there is a newer release, and installs it in the background - on a metered connection the download waits for one that is not. GitHub sees that someone asked, and from what address. \
         Nothing else is sent, and no picture or file name ever leaves this machine.",
    );
    ui.add_space(6.0);
    controls::hint_under(
        ui,
        "Off, nitid asks nobody anything until you do: with the button above, or with `nitid update` in a terminal.",
    );

    // The part that does the asking, and that answers Explorer's space bar.
    if let Some(resident) = resident {
        subtitle(ui, "In the background");
        ui.add_space(4.0);
        ui.label(resident);
    }

    edited
}

/// The key that brings the newest picture up from anywhere in Windows.
///
/// Typed rather than pressed: the combinations worth taking globally are the
/// ones Windows and other programs answer before a box here would ever see
/// them, so a box that listened for the press could not be given `Win+Alt`
/// anything. The setting changes only once what is typed reads as a
/// combination; until then the box says why it does not, and the key in use
/// stays the one in use.
fn hotkey_field(ui: &mut egui::Ui, hotkey: &mut Option<crate::hotkey::Hotkey>, text: &mut Option<String>, status: Option<&str>) -> bool {
    let mut edited = false;

    ui.add_space(BLOCK);
    let current = hotkey.map_or_else(|| "off".to_string(), |hotkey| hotkey.to_string());
    let typed = text.get_or_insert_with(|| current.clone());
    let response = ui
        .horizontal(|ui| {
            ui.label(egui::RichText::new("Hotkey").semibold());
            ui.add_space(4.0);
            ui.add(
                controls::field(typed, "Win+Alt+N, or off")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(140.0),
            )
        })
        .inner;
    controls::hint(
        ui,
        "Pressed anywhere in Windows while nitid is open, it brings up the newest picture in the folders on the start screen.",
    );

    let wanted = typed.trim();
    let reading = match wanted.to_ascii_lowercase().as_str() {
        "off" | "" => Ok(None),
        _ => crate::hotkey::Hotkey::parse(wanted).map(Some),
    };
    match reading {
        Ok(chosen) => {
            if response.changed() && chosen != *hotkey {
                *hotkey = chosen;
                edited = true;
            }
            if let Some(status) = status {
                controls::hint(ui, status);
            }
        }
        Err(why) => {
            ui.label(
                egui::RichText::new(format!("Not changed: {why}."))
                    .color(crate::theme::palette(ui).warn)
                    .small(),
            );
        }
    }

    edited
}

/// How a slideshow runs, and where the other display is explained.
fn slideshow_section(ui: &mut egui::Ui, slideshow: &mut crate::config::Slideshow) -> bool {
    let mut edited = false;
    title(ui, "Slideshow");

    dim(ui, "Each picture stays up for");
    // Logarithmic, because the difference between two seconds and four is the
    // difference a person feels, and between eight minutes and ten it is not.
    edited |= controls::slider(
        ui,
        egui::Slider::new(&mut slideshow.interval, crate::slideshow::MIN_INTERVAL..=crate::slideshow::MAX_INTERVAL)
            .logarithmic(true)
            .custom_formatter(|value, _| crate::slideshow::interval_text(value.round() as u32))
            .custom_parser(seconds_from),
    )
    .changed();
    controls::hint(
        ui,
        "S shows the folder in order and Shift+S in a random one. During a show Space pauses, and ↑ ↓ change this.",
    );
    ui.add_space(4.0);
    controls::hint(
        ui,
        "The time starts once a picture is whole on screen, and an animation plays one whole cycle, up to a minute.",
    );

    subtitle(ui, "Another display");
    controls::hint(
        ui,
        "D puts the picture on another display as well — a television, a projector — and leaves this window as it is. D again moves it to the next display, and after the last takes it away.",
    );

    edited
}

/// The desktop's picture: how often a folder changes it, and how it meets the
/// screen.
///
/// What changes it is chosen in the viewer, not here — `Shift+W` with the
/// folder open, narrowed by the pattern on `Ctrl+F` — because a folder is
/// something a person is looking at, and choosing one from a path box would
/// be choosing it blind. This section says what is running and lets it stop.
fn desktop_section(ui: &mut egui::Ui, settings: &mut crate::wallpaper::Settings, status: Option<&str>, stop: &mut bool) -> bool {
    let mut edited = false;
    title(ui, "Desktop picture");

    match status {
        Some(status) => {
            ui.label(status);
            ui.add_space(4.0);
            if controls::button(ui, "Stop changing it").clicked() {
                *stop = true;
            }
        }
        None => {
            ui.label("It does not change on its own.");
        }
    }

    ui.add_space(BLOCK);
    // Every step of the ladder as a choice of its own, wrapped: a drop-down
    // needs frames to open and close, and this viewer lays out only on demand.
    let ladder: Vec<(crate::wallpaper::Every, String)> = crate::wallpaper::Every::LADDER
        .into_iter()
        .map(crate::wallpaper::Every::minutes)
        .map(|every| (every, every.text()))
        .collect();
    let ladder: Vec<_> = ladder.iter().map(|(every, text)| (*every, text.as_str())).collect();
    edited |= choice(ui, "A folder changes it every", &mut settings.every, &ladder);
    if !crate::wallpaper::Every::LADDER.contains(&settings.every.in_minutes()) {
        controls::hint(ui, &format!("Now every {}, as set from the command line.", settings.every.text()));
    }

    ui.add_space(BLOCK);
    edited |= choice(
        ui,
        "The picture is",
        &mut settings.fit,
        &[(crate::fit::Fit::Fill, "filling the screen"), (crate::fit::Fit::Fit, "whole on the screen")],
    );

    ui.add_space(BLOCK);
    controls::hint(
        ui,
        "W puts the picture on screen on the desktop. Shift+W changes it from the open folder instead — only the names Ctrl+F narrowed the walk to, a picture that has just arrived first — and Shift+W again stops it.",
    );
    ui.add_space(4.0);
    controls::hint(
        ui,
        "The desktop gets a copy made for it: in sRGB, upright, and no bigger than the largest display needs. nitid wallpaper does the same from a terminal.",
    );

    edited
}

/// An interval typed into the slider: "45", "45 s", "2 min", "1 min 30 s".
fn seconds_from(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    let mut number = None;
    for word in text.split_whitespace() {
        match word {
            "s" | "sec" => seconds += number.take()?,
            "m" | "min" => seconds += number.take()? * 60.0,
            _ => {
                if number.is_some() {
                    return None;
                }
                number = Some(word.trim_end_matches('s').parse::<f64>().ok()?);
            }
        }
    }
    let total = seconds + number.unwrap_or(0.0);
    (total > 0.0).then_some(total)
}

/// What `Ctrl+Alt+C` makes of a picture before it goes on the clipboard.
fn sending_section(ui: &mut egui::Ui, sending: &mut crate::config::Sending) -> bool {
    let mut edited = false;
    title(ui, "Sending");

    controls::hint(
        ui,
        "Ctrl+Alt+C puts a JPEG on the clipboard alongside the pixels, made to fit here. A size rather than a quality: what a quality weighs depends on the picture, and an attachment limit does not.",
    );
    ui.add_space(BLOCK);

    dim(ui, "At most");
    edited |= controls::slider(ui, egui::Slider::new(&mut sending.budget_kb, 50..=5000).suffix(" KB")).changed();

    ui.add_space(BLOCK);
    dim(ui, "Shrunk so its longest side is at most");
    edited |= controls::slider(ui, egui::Slider::new(&mut sending.width, 0..=8000).suffix(" px")).changed();
    if sending.width == 0 {
        controls::hint(ui, "Zero leaves the size alone and lets the budget do the work.");
    }

    edited
}

/// The colour tools.
fn tools_section(ui: &mut egui::Ui, tools: &mut Tools) -> bool {
    let mut edited = false;
    title(ui, "Colour");

    dim(ui, "Clipping marks a highlight at or above");
    edited |= controls::slider(
        ui,
        egui::Slider::new(&mut tools.clip_high, 0.5..=1.0)
            .custom_formatter(percent)
            .custom_parser(from_percent),
    )
    .changed();

    ui.add_space(6.0);
    dim(ui, "and a shadow at or below");
    edited |= controls::slider(
        ui,
        egui::Slider::new(&mut tools.clip_low, 0.0..=0.5)
            .custom_formatter(percent)
            .custom_parser(from_percent),
    )
    .changed();

    ui.add_space(BLOCK);
    edited |= choice(
        ui,
        "Eyedropper reads in",
        &mut tools.units,
        &[(Units::Bytes, "0–255"), (Units::Percent, "%"), (Units::Hex, "hex")],
    );
    ui.add_space(BLOCK);
    edited |= choice(ui, "A click copies", &mut tools.copies, &[(Copies::Hex, "hex"), (Copies::Channels, "channels")]);
    ui.add_space(BLOCK);
    edited |= controls::check(ui, &mut tools.magnifier, "Show the pixels around the pointer, magnified").changed();

    edited
}

/// A threshold shown as the percentage of full scale a person would say.
fn percent(value: f64, _: std::ops::RangeInclusive<usize>) -> String {
    format!("{:.1}%", value * 100.0)
}

fn from_percent(text: &str) -> Option<f64> {
    text.trim_end_matches('%').parse::<f64>().ok().map(|percent| percent / 100.0)
}

/// One row of mutually exclusive choices, labelled.
///
/// Generic over the value so that every such row in the dialog is the same
/// row: a settings page whose controls each look slightly different reads as
/// several pages that happen to be next to each other.
fn choice<T: PartialEq + Copy>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(T, &str)]) -> bool {
    dim(ui, label);
    controls::segmented(ui, label, value, options)
}

/// When a strip of chrome is shown.
fn chrome_choice(ui: &mut egui::Ui, label: &str, value: &mut Chrome) -> bool {
    choice(
        ui,
        label,
        value,
        &[(Chrome::Hover, "on hover"), (Chrome::Always, "always"), (Chrome::Never, "never")],
    )
}

/// The keys, in the order a person meets them.
///
/// Kept beside the handler it describes rather than in the documentation,
/// where the two drift apart: a test holds this list against the keys the
/// viewer actually answers.
pub const KEYS: &[(&str, &str)] = &[
    ("← →", "previous / next image"),
    ("Home End", "first / last image"),
    ("A", "the next order of the folder: name, date modified, date created, size"),
    ("Shift+A", "the same order, the other way round"),
    ("Space", "pause a slideshow or an animation, the next image, or the end of a look from Explorer"),
    ("Wheel", "zoom around the cursor, or step through the folder"),
    ("Ctrl+Wheel", "whichever of the two the bare wheel is not"),
    ("Drag", "pan"),
    ("Middle click", "toggle fit and 100%"),
    ("Right click", "what can be done with the picture, as a menu"),
    ("0 1", "fit to window / actual size"),
    ("Z", "hold for 100% under the cursor"),
    ("L", "hold the framing across a step"),
    ("R", "turn a quarter clockwise (Shift for the other way)"),
    ("B", "what shows through transparency"),
    ("I", "what the file says about itself"),
    ("H", "what tones the picture is made of"),
    ("G", "mark what the file clipped"),
    ("C", "read the colour under the pointer; click to copy"),
    ("K", "what is happening to this image's colour"),
    ("Shift+K", "copy that, as Markdown"),
    ("P", "keep this one; again to take the mark off"),
    ("X", "reject this one; again to take the mark off"),
    ("U", "take the mark off"),
    ("M", "walk only the pictures that are marked"),
    ("V", "put the next one beside this one to compare; again to stop"),
    ("Shift+V", "compare them by blinking one over the other"),
    ("Enter", "while comparing, pin the right-hand one and move on"),
    ("S", "show the folder one picture after another; again to stop"),
    ("Shift+S", "the same, in a random order"),
    ("↑ ↓", "during a slideshow, longer / shorter on each picture"),
    ("D", "show the picture on another display too; again for the next one or to stop"),
    ("N", "follow the folder: the newest picture now, and each new one as it arrives"),
    ("W", "put this picture on the desktop"),
    ("Shift+W", "change the desktop's picture from this folder on a schedule; again to stop"),
    ("Ctrl+F", "walk only the names that match, such as *.png"),
    ("Ctrl+X", "frame a crop; Enter saves it as a copy, Esc leaves it"),
    ("Ctrl+Drag", "drag the picture into another window"),
    ("Ctrl+C", "copy the picture"),
    ("Ctrl+V", "show the picture on the clipboard"),
    ("Ctrl+Shift+C", "copy the path, quoted for a terminal"),
    ("Ctrl+Alt+C", "copy it as a JPEG small enough to send"),
    ("Del", "send this file to the recycle bin"),
    ("F2", "rename this file"),
    ("Ctrl+1-9", "move this file to the folder set for that key"),
    ("Ctrl+Shift+1-9", "copy it there instead"),
    ("F", "mirror it left to right; Shift+F top to bottom"),
    ("Ctrl+S", "write the turn into the file, without touching its pixels"),
    ("Ctrl+Shift+S", "save as another format, with the colour you see"),
    ("Ctrl+M", "save a copy with the camera, date and place taken out"),
    ("Ctrl+P", "print the picture"),
    ("E", "open this file in the program that edits it"),
    ("Alt+1-9", "open it in the program set for that key"),
    ("+ -", "zoom in / out"),
    ("F11", "full screen"),
    ("O", "the pictures looked at lately, folder by folder; again to go back"),
    ("Ctrl+O", "open a picture"),
    ("Win+Alt+N", "from anywhere in Windows: the newest picture in those folders"),
    (",", "settings"),
    ("?", "this list"),
    (
        "Esc",
        "leave a menu, a crop, the settings, a sheet, a comparison, a slideshow or the other display; otherwise quit",
    ),
];

/// The row of [`KEYS`] that names the hotkey, by the default it is written
/// with. The sheet puts the key in use in its place.
const HOTKEY_ROW: &str = "Win+Alt+N";

/// What the toolbar is, said where a person looking for it would read it.
const TOOLBAR_HINT: &str = "Every one of these is on the toolbar too, which appears when the pointer reaches the top of the window.";

/// How far above the bottom of the window the toasts sit: clear of the status
/// line.
const ABOVE_STATUS: f32 = 48.0;

/// Messages, stacked above the status line — and above `lift` more, where the
/// comparison's strip already is.
fn toast_stack(ui: &mut egui::Ui, toasts: &[Message], lift: f32) {
    if toasts.is_empty() {
        return;
    }

    let window = ui.ctx().content_rect().width();
    area("toasts")
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -ABOVE_STATUS - lift))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            let palette = crate::theme::palette(ui);
            for toast in toasts {
                let faded = |colour| crate::theme::faded(colour, toast.opacity);
                let frame = controls::floating(ui.ctx(), crate::theme::dowel::radius::MD, egui::Margin::symmetric(14, 8));
                let shadow = egui::Shadow {
                    color: faded(frame.shadow.color),
                    ..frame.shadow
                };
                frame
                    .fill(faded(palette.raise))
                    .stroke(egui::Stroke::new(1.0, faded(palette.line_2)))
                    .shadow(shadow)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let text = egui::RichText::new(&toast.text).color(faded(palette.text));
                        match &toast.about {
                            // On more lines where there is no room for one:
                            // the end of it is where the reason is.
                            None => {
                                ui.set_max_width((window - 72.0).clamp(120.0, 640.0));
                                ui.add(egui::Label::new(text).wrap());
                            }
                            Some(about) => {
                                ui.horizontal(|ui| {
                                    let (tick, _) = ui.allocate_exact_size(egui::vec2(16.0, 20.0), egui::Sense::hover());
                                    crate::icons::paint(ui, Icon::Check, 16.0, tick, faded(palette.good));
                                    ui.label(text.semibold());
                                    let font = egui::TextStyle::Monospace.resolve(ui.style());
                                    let measure = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), palette.dim).size().x;
                                    let about = fit_tail(about, (window - 280.0).max(120.0), &measure);
                                    ui.label(monospace(about).color(faded(palette.dim)));
                                });
                            }
                        }
                    });
            }
        });
}

/// As much of the end of `text` as fits, with an ellipsis for what does not: a
/// path is told from its neighbours by its last steps.
fn fit_tail(text: &str, room: f32, measure: &dyn Fn(&str) -> f32) -> String {
    if measure(text) <= room {
        return text.to_string();
    }
    let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let fits = |start: &usize| measure(&format!("…{}", &text[*start..])) <= room;
    let first = starts.partition_point(|start| !fits(start));
    format!("…{}", starts.get(first).map_or("", |start| &text[*start..]))
}

/// What a comparison says about its two pictures: a strip over the status line,
/// which one is where on the first line and how they differ on the second.
///
/// Off the pictures (v0.50). The names used to sit in the corners of the panes
/// and the table of differences over the middle of both, which is to say over
/// the part that was being compared.
///
/// Only what differs is spelled out: two frames of a burst share nearly
/// everything, and a full table would bury the one line that decides between
/// them. What they share is named at the end, so "the same ISO" is still an
/// answer and not a silence. The sizes are beside the names, so they are not
/// said twice.
fn comparison_strip(ui: &mut egui::Ui, status: &Status, compared: &Compared) {
    let panel = egui::Panel::bottom("comparison")
        .exact_size(STRIP_HEIGHT)
        .frame(egui::Frame::new().fill(crate::theme::panel(ui)).inner_margin(egui::Margin::symmetric(12, 6)))
        .show(ui, |ui| {
            crate::theme::over_photograph(ui);
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
            let palette = crate::theme::palette(ui);

            let (first, second) = match (compared.layout, compared.split) {
                (Layout::Blink, _) => ("pinned", "beside"),
                (Layout::Side, Split::Across) => ("left, pinned", "right"),
                (Layout::Side, Split::Down) => ("top, pinned", "bottom"),
            };
            // In a blink the letter that is lit is the picture that is up,
            // which is the only way to tell two nearly identical ones apart —
            // the case a blink is for.
            let up = |which| compared.layout == Layout::Side || compared.showing == which;
            let sides = |ui: &mut egui::Ui, said: Said, name_room: f32| {
                let font = egui::FontId::new(egui::TextStyle::Monospace.resolve(ui.style()).size, crate::theme::strong_family());
                let painter = ui.painter().clone();
                let measure = |text: &str| painter.layout_no_wrap(text.to_owned(), font.clone(), crate::theme::CLEAR).size().x;
                let side = |ui: &mut egui::Ui, letter, lit, place: &str, name: &str, mark: crate::cull::Mark, size: Option<(u32, u32)>, file: Option<u64>| {
                    controls::badge(ui, letter, lit);
                    if said == Said::Everything {
                        ui.label(egui::RichText::new(place).color(palette.faint));
                    }
                    ui.label(monospace(fit_tail(&truncated(name), name_room, &measure)).semibold());
                    if said != Said::Names {
                        let mut facts = size.map(|(width, height)| format!("{width}×{height}")).unwrap_or_default();
                        if let Some(bytes) = file {
                            facts = format!("{facts} · {}", file_size(bytes));
                        }
                        ui.label(monospace(facts).color(palette.dim));
                    }
                    if mark.is_marked() {
                        ui.label(egui::RichText::new(mark.name()).semibold());
                    }
                };
                side(
                    ui,
                    "A",
                    up(Which::Pinned),
                    first,
                    &compared.pinned_name,
                    compared.pinned_mark,
                    Some(compared.pinned_size),
                    compared.pinned_file_size,
                );
                ui.add_space(12.0);
                side(ui, "B", up(Which::Current), second, &status.name, status.mark, status.size, status.file_size);
            };
            ui.horizontal(|ui| {
                let room = ui.available_width();
                let fits = [Said::Everything, Said::NamesAndFacts, Said::Names]
                    .into_iter()
                    .find(|&said| width_of(ui, |ui| sides(ui, said, f32::INFINITY)) <= room);
                match fits {
                    Some(said) => sides(ui, said, f32::INFINITY),
                    // Not even the names: they share what is left once all the
                    // rest is laid out around no names at all.
                    None => {
                        let around = width_of(ui, |ui| sides(ui, Said::Names, 0.0));
                        sides(ui, Said::Names, ((room - around) / 2.0).max(0.0));
                    }
                }
                if compared.layout == Layout::Side && compared.arrangement == Arrangement::Auto {
                    let why = match compared.split {
                        Split::Across => "auto: vertical - the pinned frame is larger this way",
                        Split::Down => "auto: horizontal - the pinned frame is larger this way",
                    };
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let wide = ui.painter().layout_no_wrap(why.to_owned(), font, palette.accent_2).size().x;
                    if ui.available_width() > wide + 12.0 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(why).color(palette.accent_2));
                        });
                    }
                }
            });
            ui.horizontal(|ui| differences_line(ui, &compared.table));
        });
    if !compared.table.rows.is_empty() {
        panel.response.on_hover_ui(|ui| {
            egui::Grid::new("difference-rows").num_columns(4).spacing(egui::vec2(16.0, 3.0)).show(ui, |ui| {
                for row in &compared.table.rows {
                    ui.label(egui::RichText::new(row.label).small().color(crate::theme::palette(ui).faint));
                    ui.label(monospace(&row.pinned));
                    ui.label(monospace(&row.current));
                    ui.label(monospace(row.note.as_deref().unwrap_or_default()));
                    ui.end_row();
                }
            });
        });
    }
}

/// How much of the strip's first line there is room for. The sides go first,
/// since the letters stand for them, and then the sizes, which the table under
/// the pointer has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Said {
    Everything,
    NamesAndFacts,
    Names,
}

/// The fields the strip's first line already says.
const SAID_BESIDE_THE_NAME: [&str; 2] = ["Size", "File"];

/// How two pictures differ, on one line: as many of the differences as there is
/// room for, whole, and then what they share.
fn differences_line(ui: &mut egui::Ui, table: &Table) {
    let palette = crate::theme::palette(ui);
    let rows: Vec<_> = table.rows.iter().filter(|row| !SAID_BESIDE_THE_NAME.contains(&row.label)).collect();
    if rows.is_empty() {
        ui.label(egui::RichText::new("Nothing the files say tells these two apart").color(palette.faint));
    }
    for row in rows {
        // The unit once, as it is written by hand: "1/1600 → 1/2000 s".
        let pinned = match (row.pinned.rsplit_once(' '), row.current.rsplit_once(' ')) {
            (Some((value, unit)), Some((_, same))) if unit == same && !value.contains(' ') => value,
            _ => &row.pinned,
        };
        let words = format!("{pinned} → {}", row.current);
        let note = row.note.as_deref().unwrap_or_default();
        let line = |ui: &mut egui::Ui| {
            ui.label(egui::RichText::new(row.label).color(palette.faint));
            ui.label(monospace(&words));
            if !note.is_empty() {
                ui.label(monospace(note).semibold());
            }
            ui.add_space(8.0);
        };
        if width_of(ui, line) > ui.available_width() {
            ui.label(egui::RichText::new("…").color(palette.faint));
            return;
        }
        line(ui);
    }
    let same: Vec<String> = table
        .same
        .iter()
        .filter(|label| !SAID_BESIDE_THE_NAME.contains(label))
        .map(|label| label.to_lowercase())
        .collect();
    if !same.is_empty() {
        let same = egui::RichText::new(format!("same {}", same.join(", "))).color(palette.faint);
        ui.add(egui::Label::new(same).truncate());
    }
}

/// How near an edge the line between two pictures can be put, as a fraction of
/// the room both have. Nearer, and one of them is a strip nothing can be
/// compared in.
pub const DIVIDES: std::ops::RangeInclusive<f32> = 0.2..=0.8;

/// How far one press of an arrow key moves it.
const NUDGE: f32 = 0.02;

/// The line between two pictures side by side, and the handle that moves it.
fn divider_handle(ui: &mut egui::Ui, compared: &Compared) -> Option<Request> {
    if compared.layout != Layout::Side {
        return None;
    }
    let palette = crate::theme::palette(ui);
    let [first, second] = compared.panes;
    let both = first.union(second);
    let across = compared.split == Split::Across;
    let middle = if across {
        egui::pos2((first.right() + second.left()) / 2.0, both.center().y)
    } else {
        egui::pos2(both.center().x, (first.bottom() + second.top()) / 2.0)
    };
    let line = if across {
        egui::Rect::from_center_size(middle, egui::vec2(2.0, both.height()))
    } else {
        egui::Rect::from_center_size(middle, egui::vec2(both.width(), 2.0))
    };
    ui.painter().rect_filled(line, 0.0, crate::theme::BETWEEN);

    let size = if across { egui::vec2(24.0, 48.0) } else { egui::vec2(48.0, 24.0) };
    let handle = egui::Rect::from_center_size(middle, size);
    area("divider")
        .fixed_pos(handle.min)
        .order(egui::Order::Middle)
        .show(ui.ctx(), |ui| {
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(compared.ratio * 100.0).round(), "Move the divider"));
            let pill = crate::theme::corner(crate::theme::dowel::radius::LG);
            let held = response.dragged() || response.has_focus();
            let edge = if held { palette.accent } else { palette.line_2 };
            let painter = ui.painter();
            painter.add(crate::theme::shadow(ui.ctx(), crate::theme::Lift::Raise).as_shape(rect, pill));
            painter.rect(rect, pill, palette.raise, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
            let grip = if across { egui::vec2(2.0, 20.0) } else { egui::vec2(20.0, 2.0) };
            painter.rect_filled(egui::Rect::from_center_size(rect.center(), grip), 0.0, palette.dim);

            let cursor = if across {
                egui::CursorIcon::ResizeHorizontal
            } else {
                egui::CursorIcon::ResizeVertical
            };
            let response = response.on_hover_cursor(cursor);
            let wanted = if response.double_clicked() {
                Some(0.5)
            } else if response.dragged() {
                response.interact_pointer_pos().map(|at| {
                    if across {
                        (at.x - both.left()) / both.width().max(1.0)
                    } else {
                        (at.y - both.top()) / both.height().max(1.0)
                    }
                })
            } else if response.has_focus() {
                // The arrows are the handle's while it has the keyboard, and
                // not egui's way from one control to the next.
                let arrows = egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                };
                ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, arrows));
                let pressed = |key| ui.input(|input| input.num_presses(key)) as f32;
                let steps = pressed(egui::Key::ArrowRight) + pressed(egui::Key::ArrowDown) - pressed(egui::Key::ArrowLeft) - pressed(egui::Key::ArrowUp);
                (steps != 0.0).then_some(compared.ratio + steps * NUDGE)
            } else {
                None
            };
            wanted
                .map(|ratio| ratio.clamp(*DIVIDES.start(), *DIVIDES.end()))
                .filter(|ratio| (ratio - compared.ratio).abs() > f32::EPSILON)
                .map(Request::Divide)
        })
        .inner
}

/// A name cut to fit a column, keeping its end: a camera's counter and most
/// names a person gives a series put what tells two files apart last.
fn truncated(name: &str) -> String {
    const ROOM: usize = 24;
    let count = name.chars().count();
    if count <= ROOM {
        return name.to_string();
    }
    let tail: String = name.chars().skip(count - (ROOM - 1)).collect();
    format!("…{tail}")
}

/// What the window shows while files are held over it.
///
/// A border rather than a wash over the picture: the answer to "will you take
/// this?" belongs at the edge of the window, which is what the pointer is
/// aiming at, and the photograph underneath stays visible while it is given.
fn drop_invitation(ui: &mut egui::Ui) {
    let screen = ui.ctx().viewport_rect();
    area("drop").fixed_pos(screen.min).interactable(false).show(ui.ctx(), |ui| {
        let accent = crate::theme::palette(ui).accent;
        let painter = ui.painter();
        painter.rect_stroke(
            screen.shrink(3.0),
            crate::theme::PANEL_RADIUS,
            egui::Stroke::new(3.0, accent),
            egui::StrokeKind::Inside,
        );
    });
}

/// An overlay panel, by name.
///
/// With egui's fade-in turned off, like the windows: egui animates a panel's
/// opacity over a fifth of a second and needs a frame for every step, and this
/// viewer lays out only when something asks it to. A fading panel stopped
/// part-transparent until the pointer moved. The owner found it on the settings
/// window in v0.24.0; the test on the eyedropper's cells found it again here,
/// on every `Area`, where the fix for the windows had not reached.
/// The crop box, the dimmed surround, and the bar that names what would be
/// taken.
///
/// Everything outside the box is dimmed rather than the box being outlined
/// alone: the question a person is answering is "what will I be left with",
/// and an outline on a full-brightness picture keeps the discarded parts
/// competing for the eye with the kept one.
fn crop_overlay(ui: &mut egui::Ui, crop: &CropView) -> Option<CropAction> {
    // The whole window, asked of the context rather than of this `Ui`: panels
    // laid out before this one have already taken their strips out of
    // `max_rect`, and the shade has to cover the picture, which is all of it.
    let screen = ui.ctx().viewport_rect();
    let rect = crop.rect;

    area("crop-shade").interactable(false).order(egui::Order::Background).show(ui.ctx(), |ui| {
        let painter = ui.painter();
        let shade = crate::theme::SHADE;
        // Four bands around the box rather than one rectangle with a hole:
        // egui paints convex shapes, and a hole is not one.
        for band in [
            egui::Rect::from_min_max(screen.left_top(), egui::pos2(screen.right(), rect.top())),
            egui::Rect::from_min_max(egui::pos2(screen.left(), rect.bottom()), screen.right_bottom()),
            egui::Rect::from_min_max(egui::pos2(screen.left(), rect.top()), egui::pos2(rect.left(), rect.bottom())),
            egui::Rect::from_min_max(egui::pos2(rect.right(), rect.top()), egui::pos2(screen.right(), rect.bottom())),
        ] {
            if band.is_positive() {
                painter.rect_filled(band, 0.0, shade);
            }
        }

        // The thirds, which is what a person composing to them is looking for.
        // Thin and half-transparent: guides, not furniture.
        let guide = egui::Stroke::new(1.0, crate::theme::MARK_GUIDE);
        for step in 1..3 {
            let fraction = step as f32 / 3.0;
            let x = rect.left() + rect.width() * fraction;
            let y = rect.top() + rect.height() * fraction;
            painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], guide);
            painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], guide);
        }

        painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, crate::theme::MARK), egui::StrokeKind::Inside);

        // The corners, drawn as brackets inside the box: a person has to see
        // where to take hold, and a bracket says "corner" where a dot on the
        // line would read as part of the frame.
        let arm = (rect.width().min(rect.height()) / 5.0).clamp(6.0, 28.0);
        let bracket = egui::Stroke::new(3.0, crate::theme::MARK);
        for (corner, along_x, along_y) in [
            (rect.left_top(), 1.0, 1.0),
            (rect.right_top(), -1.0, 1.0),
            (rect.left_bottom(), 1.0, -1.0),
            (rect.right_bottom(), -1.0, -1.0),
        ] {
            painter.line_segment([corner, egui::pos2(corner.x + arm * along_x, corner.y)], bracket);
            painter.line_segment([corner, egui::pos2(corner.x, corner.y + arm * along_y)], bracket);
        }
    });

    let mut action = None;
    // Held by its bottom, over what the status line has left: the bar has one
    // line under its buttons or two, and an offset from the window's edge
    // guessed for the first case had it standing on the status line in both.
    area("crop-bar")
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(ui.available_rect_before_wrap().left_bottom() + egui::vec2(12.0, -12.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(crate::theme::panel(ui))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .corner_radius(crate::theme::PANEL_RADIUS)
                .show(ui, |ui| {
                    crate::theme::over_photograph(ui);
                    controls::row(ui, |ui| {
                        ui.label(egui::RichText::new(format!("{} × {}", crop.size.0, crop.size.1)).monospace().semibold());
                        controls::divider(ui);

                        let ratios: Vec<_> = crate::crop::Ratio::ALL.iter().map(|ratio| (*ratio, ratio.label())).collect();
                        let mut ratio = crop.ratio;
                        if controls::segmented(ui, "Proportions", &mut ratio, &ratios) {
                            action = Some(CropAction::Ratio(ratio));
                        }

                        controls::divider(ui);
                        if controls::button(ui, "Reset").clicked() {
                            action = Some(CropAction::Reset);
                        }
                        if controls::button(ui, "Crop").clicked() {
                            action = Some(CropAction::Take);
                        }
                        if controls::button(ui, "Cancel").clicked() {
                            action = Some(CropAction::Cancel);
                        }
                    });

                    // What the crop will cost, said before it is taken rather
                    // than reported after — the same rule the save box keeps.
                    match &crop.lossless {
                        Some(lossless) if lossless.exact => {
                            ui.label(egui::RichText::new("Enter: saved as a copy, without re-encoding").weak());
                        }
                        Some(lossless) => {
                            ui.label(
                                egui::RichText::new(format!(
                                    "to avoid re-encoding, the edges move to {} × {}",
                                    lossless.snapped.2, lossless.snapped.3
                                ))
                                .weak(),
                            );
                        }
                        None => {
                            ui.label(egui::RichText::new("saved as a copy; this file has to be re-encoded").weak());
                        }
                    }

                    // Said whichever path the crop takes: the coefficient path
                    // never narrows, so this only ever appears beside the
                    // re-encoding message, but the condition belongs to the
                    // picture rather than to the path.
                    if crop.narrows {
                        ui.label(egui::RichText::new("16 bits per channel become 8").weak());
                    }
                });
        });

    action
}

/// How wide a tile of the start screen is, in points.
///
/// Wide enough that a folder's name and a camera's file name both fit on a
/// line at the size they are read; narrow enough that a laptop window holds
/// four in a row, which is a screen of choices rather than a list to read.
const TILE_WIDTH: f32 = 220.0;

/// How tall a tile's picture is. Four by three of the width inside the
/// padding: the shape of most photographs, so most fill their well and the
/// rest sit in it.
const TILE_PICTURE: f32 = 156.0;

/// The room under the picture for the two lines that name it.
const TILE_TEXT: f32 = 44.0;

/// The space between tiles, and around the picture inside one.
const TILE_GAP: f32 = 14.0;
const TILE_PADDING: f32 = 6.0;

/// The start screen: where the viewer has been, a folder to a tile, newest
/// first.
///
/// It has the whole window, on the line's own ground rather than over the
/// renderer's grey — this is the one screen of the viewer that is not about a
/// photograph, and it reads as the place the program opens on.
fn recent_screen(
    ui: &mut egui::Ui,
    recents: &Recents,
    textures: &mut HashMap<PathBuf, (egui::TextureHandle, usize)>,
    columns: &mut usize,
    revealed: &mut Option<usize>,
) -> Option<RecentAction> {
    let palette = crate::theme::palette(ui);
    // Pictures no tile shows any more go: a folder taken off the list must
    // not keep its picture on the GPU for the rest of the session.
    textures.retain(|path, _| recents.tiles.iter().any(|tile| &tile.path == path));

    let mut action = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(palette.bg).inner_margin(egui::Margin::symmetric(28, 22)))
        .show(ui, |ui| {
            controls::row(ui, |ui| {
                ui.label(egui::RichText::new("Recent").heading());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let open = controls::button(ui, "Open a picture…");
                    if controls::tip(open, "Choose one with Windows' own dialog", "Ctrl+O").clicked() {
                        action = Some(RecentAction::Browse);
                    }
                });
            });
            ui.add_space(2.0);
            let mut said = String::from("Where you were, a folder to a tile. Click to carry on from that picture; O or Esc goes back.");
            if let Some(hotkey) = &recents.hotkey {
                said.push_str(&format!(" {hotkey}, anywhere in Windows, brings up the newest picture in these folders."));
            }
            ui.label(egui::RichText::new(said).color(palette.dim));
            ui.add_space(16.0);

            if recents.tiles.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("Nothing here yet").semibold());
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("Open a picture, or drop one on this window. The folders you look at will wait for you here.").color(palette.dim),
                    );
                });
                return;
            }

            let room = ui.available_width();
            let count = (((room + TILE_GAP) / (TILE_WIDTH + TILE_GAP)).floor() as usize).max(1);
            *columns = count;

            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (row, tiles) in recents.tiles.chunks(count).enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = TILE_GAP;
                        for (offset, tile) in tiles.iter().enumerate() {
                            let index = row * count + offset;
                            let selected = index == recents.selected;
                            let (asked, response) = recent_tile(ui, tile, selected, textures);
                            // Brought into view once, when the keyboard moves
                            // the selection — not on every frame, which would
                            // hold the scroll against the wheel.
                            if selected && *revealed != Some(index) {
                                response.scroll_to_me(None);
                                *revealed = Some(index);
                            }
                            action = action.clone().or(asked);
                        }
                    });
                    ui.add_space(TILE_GAP);
                }
            });
        });
    action
}

/// One tile: the picture last looked at in a folder, the folder's name, and
/// when.
///
/// Returns what was asked of it, and the response to scroll to when the
/// keyboard lands on it.
fn recent_tile(
    ui: &mut egui::Ui,
    tile: &Tile,
    selected: bool,
    textures: &mut HashMap<PathBuf, (egui::TextureHandle, usize)>,
) -> (Option<RecentAction>, egui::Response) {
    let palette = crate::theme::palette(ui);
    let size = egui::vec2(TILE_WIDTH, TILE_PADDING + TILE_PICTURE + TILE_TEXT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        let name = format!("{}, {}, {}", tile.folder, tile.name, tile.ago);
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, name)
    });
    let pointed = response.contains_pointer();
    let corner = crate::theme::corner(crate::theme::dowel::radius::MD);
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, corner, palette.raise);
    let well = egui::Rect::from_min_size(
        rect.min + egui::vec2(TILE_PADDING, TILE_PADDING),
        egui::vec2(TILE_WIDTH - 2.0 * TILE_PADDING, TILE_PICTURE),
    );
    painter.rect_filled(well, crate::theme::corner(crate::theme::dowel::radius::SM), palette.softer);

    match &tile.picture {
        Some(picture) if picture.width > 0 && picture.height > 0 => {
            // Keyed by which picture this is, so the sharp one replacing the
            // embedded thumbnail reaches the GPU and a redraw of the same one
            // does not.
            let key = Arc::as_ptr(picture) as usize;
            let handle = match textures.get(&tile.path) {
                Some((handle, uploaded)) if *uploaded == key => handle.clone(),
                _ => {
                    let image = egui::ColorImage::from_rgb([picture.width as usize, picture.height as usize], &picture.pixels);
                    let handle = ui.ctx().load_texture("recent", image, egui::TextureOptions::LINEAR);
                    textures.insert(tile.path.clone(), (handle.clone(), key));
                    handle
                }
            };
            painter.image(
                handle.id(),
                contained(well, (picture.width as f32, picture.height as f32)),
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                crate::theme::UNTINTED,
            );
        }
        // The empty well says "on its way" by itself; a spinner would ask
        // for a frame on every step of its turn, and this viewer does not
        // spend frames on decoration.
        _ if tile.waiting => {}
        _ => {
            painter.text(
                well.center(),
                egui::Align2::CENTER_CENTER,
                "cannot be shown",
                egui::TextStyle::Small.resolve(ui.style()),
                palette.faint,
            );
        }
    }

    // The names, each held to one line: a long camera file name cut short
    // keeps its tile the same height as its neighbours. When is set apart on
    // the right of the folder's line, so it is never what gets cut: "is this
    // the one from this morning" is the question the line answers first.
    let text = egui::Rect::from_min_max(
        egui::pos2(rect.left() + TILE_PADDING + 2.0, well.bottom() + 6.0),
        egui::pos2(rect.right() - TILE_PADDING - 2.0, rect.bottom() - 2.0),
    );
    let line = egui::TextStyle::Body.resolve(ui.style()).size + 6.0;
    let when = ui
        .painter()
        .layout_no_wrap(tile.ago.clone(), egui::TextStyle::Small.resolve(ui.style()), palette.dim);
    let when_at = egui::pos2(text.right() - when.size().x, text.top() + (line - when.size().y) / 2.0);
    let when_width = when.size().x;
    painter.galley(when_at, when, palette.dim);

    let folder = egui::Rect::from_min_max(text.min, egui::pos2(text.right() - when_width - 8.0, text.top() + line));
    ui.new_child(egui::UiBuilder::new().max_rect(folder).layout(egui::Layout::left_to_right(egui::Align::Center)))
        .add(egui::Label::new(egui::RichText::new(&tile.folder).semibold()).truncate().selectable(false));
    let name = egui::Rect::from_min_max(egui::pos2(text.left(), text.top() + line), text.max);
    ui.new_child(egui::UiBuilder::new().max_rect(name).layout(egui::Layout::top_down(egui::Align::Min)))
        .add(
            egui::Label::new(egui::RichText::new(&tile.name).color(palette.dim).small())
                .truncate()
                .selectable(false),
        );

    if selected {
        painter.rect_stroke(rect, corner, egui::Stroke::new(2.0, palette.accent), egui::StrokeKind::Inside);
    } else if pointed {
        painter.rect_stroke(rect, corner, egui::Stroke::new(1.0, palette.line_2), egui::StrokeKind::Inside);
    }

    // Taking a folder off the list, in the corner of its picture, shown only
    // where the hand or the keyboard is: twenty crosses in a grid would be
    // the loudest thing on the screen.
    let cross = egui::Rect::from_min_size(egui::pos2(well.right() - 26.0, well.top() + 4.0), egui::vec2(22.0, 22.0));
    let forget = ui.interact(cross, response.id.with("forget"), egui::Sense::click());
    forget.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Take {} off the list (Del)", tile.folder)));
    let forget = controls::tip(forget, "Take this folder off the list", "Del");
    if pointed || selected || forget.hovered() {
        painter.rect_filled(cross, crate::theme::corner(crate::theme::dowel::radius::XS), crate::theme::panel(ui));
        crate::icons::paint(ui, Icon::Close, 14.0, cross, if forget.hovered() { palette.text } else { palette.dim });
    }

    let asked = if forget.clicked() {
        Some(RecentAction::Forget(tile.path.clone()))
    } else if response.clicked() {
        Some(RecentAction::Open(tile.path.clone()))
    } else {
        None
    };
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tile.path.display().to_string());
    (asked, response)
}

/// The largest rectangle of `size`'s proportions that fits inside `well`,
/// centred in it.
///
/// Separated from the drawing so the one property a tile's picture has to keep
/// — its shape, whatever the shape of the well — is checkable without a
/// painter.
fn contained(well: egui::Rect, size: (f32, f32)) -> egui::Rect {
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return well;
    }
    let scale = (well.width() / size.0).min(well.height() / size.1);
    egui::Rect::from_center_size(well.center(), egui::vec2(size.0 * scale, size.1 * scale))
}

fn area(name: &'static str) -> egui::Area {
    egui::Area::new(egui::Id::unique(name)).fade_in(false)
}

/// The dot between two facts on a line.
fn separator(ui: &mut egui::Ui) {
    ui.label(egui::RichText::new("·").color(crate::theme::palette(ui).faint));
}

fn monospace(text: impl Into<String>) -> egui::RichText {
    // Monospace for anything measurable, so digits do not jitter as they
    // change — the reference layout's rule.
    egui::RichText::new(text).monospace()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn saving_box(stem: &str, target: crate::export::Target) -> Saving {
        Saving {
            stem: stem.to_string(),
            target,
            bake: false,
            quality: 90,
            losses: Vec::new(),
        }
    }

    /// The format buttons name the file when the name does not.
    #[test]
    fn a_plain_name_takes_the_extension_of_the_chosen_format() {
        let box_ = saving_box("gull", crate::export::Target::WebP);
        assert_eq!(
            box_.committed(),
            Saved::As {
                name: "gull.webp".into(),
                target: crate::export::Target::WebP,
                bake: false,
                quality: 90
            }
        );
    }

    /// An extension typed into the name wins over the buttons: someone who
    /// writes "gull.png" means a PNG, and "gull.png.jpg" would be the viewer
    /// arguing with them.
    #[test]
    fn a_typed_extension_decides_the_format() {
        let box_ = saving_box("gull.png", crate::export::Target::Jpeg);
        assert_eq!(
            box_.committed(),
            Saved::As {
                name: "gull.png".into(),
                target: crate::export::Target::Png,
                bake: false,
                quality: 90
            }
        );
    }

    /// A dot that is not an extension is part of the name, and the chosen
    /// format still supplies the real one.
    #[test]
    fn a_dot_that_names_nothing_is_left_in_the_name() {
        let box_ = saving_box("gull.v2", crate::export::Target::Jpeg);
        assert_eq!(
            box_.committed(),
            Saved::As {
                name: "gull.v2.jpg".into(),
                target: crate::export::Target::Jpeg,
                bake: false,
                quality: 90
            }
        );
    }

    pub(crate) fn status() -> Status {
        Status {
            name: "photo.jpg".into(),
            position: Some((3, 12)),
            order: Some(Order::default()),
            filed: true,
            size: Some((4000, 3000)),
            format: Some(Format::Jpeg),
            depth: Some(Depth::Eight),
            colour: Some("Display P3".into()),
            scale: 0.5,
            fit: FitMode::Fit,
            frame: None,
            crop: None,
            hdr: false,
            locked: false,
            backdrop: None,
            metadata: Metadata::default(),
            path: None,
            file_size: None,
            histogram: None,
            clipping: false,
            picking: false,
            reading: None,
            passport: None,
            hovering: false,
            thumbnail: None,
            visible: (0.0, 0.0, 1.0, 1.0),
            mark: crate::cull::Mark::Unmarked,
            marked: false,
            pattern: None,
            following: false,
            compared: None,
            slideshow: None,
            presenting: false,
            recent: None,
        }
    }

    /// A status carrying a map of a picture, framed on the part named.
    pub(crate) fn mapped(visible: (f32, f32, f32, f32)) -> Status {
        Status {
            thumbnail: Some(Thumbnail {
                width: 8,
                height: 4,
                pixels: vec![128; 8 * 4 * 3],
            }),
            visible,
            ..status()
        }
    }

    /// The proportional family can draw an arrow, with egui's own faces.
    ///
    /// Reported from a hands-on run of v0.27.0: "photo.jpg -> keepers" drew a
    /// box where the arrow should be. egui's proportional family is
    /// Ubuntu-Light and two emoji faces, and U+2192 is in none of them — it is
    /// in Hack, the monospace face, which is why the same arrow in the key
    /// sheet looked right. Windows' Segoe UI has the arrow, but the bundled
    /// faces are still what a machine without it draws in.
    ///
    /// The test asks the font definitions rather than the screen: what went
    /// wrong is a list of family members, and that is a fact this can hold.
    /// It does not prove a glyph is drawn — only that the face carrying it is
    /// reachable from the family that draws ordinary text.
    #[test]
    fn the_proportional_family_falls_back_to_the_face_with_the_arrows() {
        let fonts = crate::typeface::bundled();
        let proportional = fonts.families.get(&egui::FontFamily::Proportional).expect("egui has no proportional family");

        assert!(
            proportional.iter().any(|face| face == "Hack"),
            "the proportional family is {proportional:?}, none of which carries U+2192 — a message with an arrow will draw a box",
        );
        // And the ordinary text face still comes first: Hack is a fallback for
        // what the others lack, not the font the interface is set in.
        assert_eq!(
            proportional.first().map(String::as_str),
            Some("Ubuntu-Light"),
            "the interface changed typeface: {proportional:?}",
        );
    }

    /// The line's faces reach egui at the first layout, not before it.
    ///
    /// Not before, because the interface is made before the window and the
    /// first decode, and a read waited for there is paid by the picture. At
    /// the first layout, because that is the first pass egui builds fonts in:
    /// collected any later, the chrome would be laid out in egui's faces and
    /// laid out again in the line's, and the toolbar measures itself.
    #[test]
    fn the_line_faces_arrive_with_the_first_layout() {
        let status = status();
        let mut interface = Interface::new(Appearance::default());
        assert!(interface.typefaces.pending(), "the interface waited for the faces as it was made");
        settled_at(&mut interface, &status, 1600.0);
        assert!(!interface.typefaces.pending(), "the first layout did not collect the faces");
        // On Windows the text is now set in dowel's face. The CI's Linux
        // runner has no font folder, and draws in egui's faces as before.
        #[cfg(windows)]
        {
            let first = interface
                .context()
                .fonts(|fonts| fonts.definitions().families[&egui::FontFamily::Proportional].first().cloned());
            let sans: Vec<&str> = crate::typeface::sans().iter().map(|face| face.name).collect();
            assert!(
                first.as_deref().is_some_and(|name| sans.contains(&name)),
                "the interface is set in {first:?}, not in dowel's sans ({sans:?})"
            );
        }
    }

    /// The arrow is drawn as an arrow, not as the replacement box.
    ///
    /// The family list is one fact; this is the other, and it is the one the
    /// owner actually saw: a message with a missing glyph and a message with a
    /// box in it are the *same picture*. Since egui 0.37 the font set answers
    /// the question itself. Before that it was asked by laying the arrow out
    /// beside the replacement box and comparing widths, which stopped meaning
    /// anything once both came from Hack - a monospaced face, where every
    /// glyph is the same width.
    ///
    /// A character none of the bundled faces carries is asked about too, so a
    /// font set that answered yes to everything could not pass.
    #[test]
    fn an_arrow_in_ordinary_text_is_not_the_replacement_box() {
        let context = egui::Context::default();
        context.set_fonts(crate::typeface::bundled());
        // Fonts are built lazily, so a frame has to happen before anything can
        // be measured.
        let mut output = context.run_ui(egui::RawInput::default(), |_| {});
        // The frame produced textures nobody is going to upload; epaint panics
        // on a dropped delta, as the layout tests already know.
        output.textures_delta.clear();

        let carried = |character: char| context.fonts_mut(|fonts| fonts.has_glyph(&egui::FontId::proportional(14.0), character));

        assert!(
            carried('\u{2192}'),
            "no face in the proportional family carries the arrow: it is drawn as a box"
        );
        assert!(
            !carried('\u{4E00}'),
            "the font set claims a CJK ideograph, so its answer about the arrow proves nothing"
        );
    }

    /// The channels add rather than cover one another.
    ///
    /// Found by a hands-on run, not by a test: the plot was drawn as three
    /// passes of opaque rectangles, so blue — painted last — covered the other
    /// two and a grey gradient came out solid blue. The counting was right the
    /// whole time; the drawing was the lie.
    #[test]
    fn the_channels_add_where_they_overlap() {
        // All three present is neutral: a grey picture is one grey shape.
        let all = crate::theme::channels([true, true, true]);
        assert_eq!(all.r(), all.g(), "a neutral band came out tinted");
        assert_eq!(all.g(), all.b(), "a neutral band came out tinted");
        assert!(all.r() > 200, "a band with every channel in it is not bright");

        // Two channels make the secondary between them rather than the last
        // one drawn: red and green are yellow, not green.
        let yellow = crate::theme::channels([true, true, false]);
        assert!(yellow.r() > 200 && yellow.g() > 200, "red and green did not add");
        assert!(yellow.b() < 60, "a channel that is not in this band showed up in it");

        // And one channel alone is that channel, still legible against the
        // plot's dark ground.
        let blue = crate::theme::channels([false, false, true]);
        assert!(blue.b() > 200 && blue.r() < 60 && blue.g() < 60);
        assert!(blue.b() > 60, "a lone channel is too dark to read as a column");
    }

    /// Every combination is distinguishable from every other, or two different
    /// mixtures of channels would look the same and the plot would say less
    /// than it appears to.
    #[test]
    fn every_mixture_of_channels_looks_different() {
        let mut seen = Vec::new();
        for red in [false, true] {
            for green in [false, true] {
                for blue in [false, true] {
                    let colour = crate::theme::channels([red, green, blue]);
                    assert!(!seen.contains(&colour), "[{red}, {green}, {blue}] draws the same colour as another mixture",);
                    seen.push(colour);
                }
            }
        }
    }

    /// Where a named area actually landed, measured from what egui laid out.
    ///
    /// The panels decide their own heights from their text and margins, so the
    /// only honest way to ask whether two of them overlap is to lay a frame out
    /// and look at the rectangles that came back.
    fn laid_out_rect(interface: &mut Interface, status: &Status, id: egui::Id, height: f32) -> Option<egui::Rect> {
        // Twice: an `Area` reports the size it was on the previous pass, so the
        // first frame gives the position it took before its contents were
        // measured. The second is where it settles.
        for _ in 0..2 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, height))),
                ..Default::default()
            };
            let (mut output, _, _) = interface.layout(raw, status, &mut Config::default(), Instant::now());
            output.textures_delta.clear();
        }
        interface.context().memory(|memory| memory.area_rect(id))
    }

    /// A histogram with something in it, so the panel lays out at the height it
    /// really draws at.
    pub(crate) fn counted_histogram() -> Histogram {
        let pixels: Vec<u8> = (0..64u32).flat_map(|index| [(index * 4) as u8, 128, 64, 255]).collect();
        Histogram::of(&crate::image_source::DecodedImage {
            width: 8,
            height: 8,
            pixels,
            depth: Depth::Eight,
        })
    }

    /// Where the area left to overlays ends, in a laid-out frame.
    ///
    /// Measured through the same call the panel places itself by, so the test
    /// cannot pass by agreeing with a number the drawing does not use.
    fn free_area_bottom(interface: &mut Interface, status: &Status, height: f32) -> f32 {
        let bottom = std::sync::Arc::new(std::sync::Mutex::new(height));
        let seen = std::sync::Arc::clone(&bottom);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, height))),
            ..Default::default()
        };
        let mut output = interface.context().clone().run_ui(raw, |ui| {
            status_line(ui, status);
            *seen.lock().expect("the probe is poisoned") = ui.available_rect_before_wrap().bottom();
        });
        output.textures_delta.clear();
        *bottom.lock().expect("the probe is poisoned")
    }

    /// The histogram sits above the status line rather than through it.
    ///
    /// Found by a hands-on run: the panel was anchored a guessed distance up
    /// from the bottom of the window, and the guess did not match what the
    /// status line actually occupies — so the axis labels were drawn straight
    /// over the file name. A guess is what this test exists to forbid; the
    /// heights belong to egui and only egui can be asked for them.
    #[test]
    fn the_histogram_does_not_cover_the_status_line() {
        for height in [500.0, 600.0, 900.0] {
            let mut interface = Interface::new(Appearance::default());
            interface.toggle_histogram();
            // A counted histogram, not the "counting…" placeholder: the plot
            // is three times the height of that, and measuring the placeholder
            // is how a first version of this test passed while the panel drew
            // straight through the status line on screen.
            let mut status = status();
            status.histogram = Some(counted_histogram());

            let Some(plot) = laid_out_rect(&mut interface, &status, egui::Id::unique("histogram"), height) else {
                panic!("the histogram laid out nothing at a window height of {height}");
            };
            assert!(
                plot.height() > HISTOGRAM_HEIGHT,
                "the panel measured {} tall, which is the placeholder rather than the plot",
                plot.height(),
            );

            // The status line takes a strip off the bottom, so anything the
            // panels have left ends above it. Asking egui for that is the
            // whole point: the strip's height is its text and its margins.
            let free_bottom = free_area_bottom(&mut interface, &status, height);
            assert!(
                free_bottom < height,
                "the status line took no strip at all, so this test would pass on any placement",
            );
            assert!(
                plot.bottom() <= free_bottom + 0.5,
                "at a window height of {height} the histogram reaches {} and the status line starts at {free_bottom}",
                plot.bottom(),
            );
            // And it is actually on screen, not pushed off the top by a
            // placement that only avoids the status line by leaving the window.
            assert!(plot.top() >= 0.0, "the histogram was pushed off the top of the window");
        }
    }

    /// The interface must not ask for a frame when nothing it shows moved.
    /// This is what keeps a still picture costing nothing.
    #[test]
    fn an_unchanged_status_asks_for_no_redraw() {
        let mut interface = Interface::new(Appearance::default());
        assert!(interface.changed(&status()), "the first frame is always a change");
        assert!(!interface.changed(&status()), "the same status asked for a redraw");
        assert!(!interface.changed(&status()));
    }

    #[test]
    fn every_part_of_the_status_is_noticed_when_it_changes() {
        let mut interface = Interface::new(Appearance::default());
        interface.changed(&status());

        let mut moved = status();
        moved.scale = 0.75;
        assert!(interface.changed(&moved), "a zoom change went unnoticed");

        let mut renamed = moved.clone();
        renamed.name = "other.png".into();
        assert!(interface.changed(&renamed), "a file change went unnoticed");

        let mut animated = renamed.clone();
        animated.frame = Some((2, 30, false));
        assert!(interface.changed(&animated), "an animation frame went unnoticed");

        let mut hdr = animated.clone();
        hdr.hdr = true;
        assert!(interface.changed(&hdr), "the surface changing went unnoticed");
    }

    /// The toolbar appears when the pointer reaches the top of the window and
    /// goes away when it does not — that is the whole of its behaviour, and
    /// the reference layout's rule that the chrome disappears rests on it.
    #[test]
    fn the_toolbar_follows_the_pointer_to_the_top_of_the_window() {
        let mut interface = Interface::new(Appearance::default());
        assert!(!interface.toolbar_shown, "the toolbar was up before the pointer moved");

        // Down over the picture: nothing.
        assert!(!interface.follow_pointer(Some((400.0, 500.0))));
        assert!(!interface.toolbar_shown);

        // Up at the top: it appears, and that is a change worth a frame.
        assert!(interface.follow_pointer(Some((400.0, 10.0))), "reaching the top did not ask for a frame");
        assert!(interface.toolbar_shown);

        // Still up there: no second frame for the same state.
        assert!(!interface.follow_pointer(Some((420.0, 12.0))), "the toolbar asked for a frame for nothing");

        // Back down over the picture: it goes.
        assert!(interface.follow_pointer(Some((400.0, 500.0))));
        assert!(!interface.toolbar_shown);
    }

    /// Moving onto a button must not be what takes the button away. The band
    /// the toolbar hides at is deeper than the one it appears at, so a pointer
    /// resting between the two does not flicker it.
    #[test]
    fn the_toolbar_stays_up_while_the_pointer_is_on_it() {
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        assert!(interface.toolbar_shown);

        // Deeper than the reveal band but still within the toolbar itself.
        let inside = TOOLBAR_REVEAL.max(TOOLBAR_HEIGHT);
        assert!(!interface.follow_pointer(Some((400.0, inside))), "the toolbar hid while the pointer was on it");
        assert!(interface.toolbar_shown);

        // A pixel past it, and it goes.
        assert!(interface.follow_pointer(Some((400.0, inside + 1.0))));
        assert!(!interface.toolbar_shown);
    }

    /// A pointer that has left the window is not reaching for anything.
    #[test]
    fn the_toolbar_goes_when_the_pointer_leaves_the_window() {
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        assert!(interface.toolbar_shown);

        assert!(interface.follow_pointer(None), "the pointer leaving did not ask for a frame");
        assert!(!interface.toolbar_shown, "the toolbar stayed up with the pointer gone");
    }

    /// Pinned open, the toolbar ignores the pointer entirely — including the
    /// pointer leaving the window, which is what takes it away by default.
    #[test]
    fn a_pinned_toolbar_stays_whatever_the_pointer_does() {
        let mut interface = Interface::new(Appearance::default());
        interface.set_chrome(Appearance {
            toolbar: Chrome::Always,
            status_line: Chrome::Hover,
            backdrop: Backdrop::default(),
            ..Appearance::default()
        });
        assert!(interface.toolbar_shown, "pinning it open did not show it");

        interface.follow_pointer(Some((400.0, 600.0)));
        assert!(interface.toolbar_shown, "a pointer far from the top took the pinned toolbar away");
        interface.follow_pointer(None);
        assert!(interface.toolbar_shown, "the pointer leaving took the pinned toolbar away");
    }

    /// A bar that stays has room of its own, and one that comes and goes or is
    /// off takes none: the picture does not move when it appears.
    #[test]
    fn only_a_pinned_bar_takes_room_from_the_picture() {
        let taken = |toolbar, status_line| {
            Interface::new(Appearance {
                toolbar,
                status_line,
                ..Appearance::default()
            })
            .taken_by_pinned()
        };
        assert_eq!(taken(Chrome::Hover, Chrome::Hover), (0.0, 0.0));
        assert_eq!(taken(Chrome::Never, Chrome::Never), (0.0, 0.0));
        assert_eq!(taken(Chrome::Always, Chrome::Hover), (TOOLBAR_HEIGHT, 0.0));
        assert_eq!(taken(Chrome::Hover, Chrome::Always), (0.0, STATUS_HEIGHT));
    }

    /// The rules a person chose are the ones the first frame is drawn by, not
    /// the defaults until the settings are next touched: up to v0.42 a status
    /// line turned off came back with every start, and a pinned toolbar waited
    /// for the pointer to move.
    #[test]
    fn the_chrome_chosen_is_the_chrome_of_the_first_frame() {
        let chosen = Appearance {
            toolbar: Chrome::Always,
            status_line: Chrome::Never,
            minimap: Minimap::Never,
            ..Appearance::default()
        };
        let interface = Interface::new(chosen);
        assert!(interface.toolbar_shown, "a toolbar pinned open was not up before the pointer moved");
        assert_eq!(interface.chrome, chosen, "the interface was built on rules other than the ones given");

        // And the frame itself: laid out by the defaults, the same status
        // differs from what the chosen rules lay out.
        let default = Interface::new(Appearance::default());
        assert_ne!(
            interface.digest(&status()),
            default.digest(&status()),
            "the first frame of the chosen rules is the default one"
        );
    }

    /// Turned off, it stays off even with the pointer in the band that would
    /// otherwise reveal it.
    #[test]
    fn a_toolbar_turned_off_does_not_come_back() {
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        assert!(interface.toolbar_shown);

        interface.set_chrome(Appearance {
            toolbar: Chrome::Never,
            status_line: Chrome::Hover,
            backdrop: Backdrop::default(),
            ..Appearance::default()
        });
        assert!(!interface.toolbar_shown, "turning it off left it on screen");

        interface.follow_pointer(Some((400.0, 10.0)));
        assert!(!interface.toolbar_shown, "the pointer brought back a toolbar that was turned off");
    }

    /// The default rule shows the map exactly when part of the picture is off
    /// screen, and not before: a map of a photograph that is wholly visible
    /// points at all of itself, which is furniture that says nothing.
    #[test]
    fn the_map_arrives_with_the_zoom() {
        assert!(
            !minimap_wanted(Minimap::Zoomed, &mapped((0.0, 0.0, 1.0, 1.0))),
            "a wholly visible picture got a map",
        );
        assert!(minimap_wanted(Minimap::Zoomed, &mapped((0.25, 0.25, 0.5, 0.5))), "a zoomed picture got no map",);
    }

    /// One axis off screen is enough: a panorama in a square window is exactly
    /// the case where "where am I" is hardest to answer.
    #[test]
    fn one_axis_off_screen_is_enough() {
        assert!(minimap_wanted(Minimap::Zoomed, &mapped((0.3, 0.0, 0.4, 1.0))));
    }

    #[test]
    fn the_other_two_rules_do_what_they_say() {
        assert!(minimap_wanted(Minimap::Always, &mapped((0.0, 0.0, 1.0, 1.0))));
        assert!(!minimap_wanted(Minimap::Never, &mapped((0.25, 0.25, 0.5, 0.5))));
    }

    /// No picture, no map — including under `Always`, which is a rule about
    /// zoom rather than an instruction to draw an empty frame.
    #[test]
    fn there_is_no_map_without_a_picture() {
        assert!(!minimap_wanted(Minimap::Always, &status()));
    }

    /// Panning has to reach the digest, or the picture moves under a drag and
    /// the frame stays where it started: the layout is skipped entirely when
    /// the digest is unchanged, so a frame nobody asks for is never drawn.
    ///
    /// This is the failure the project has met before — an action inside the
    /// layout that does not order a frame — and it looks like a minimap that
    /// works until you actually drag.
    #[test]
    fn a_pan_is_a_change() {
        let mut interface = Interface::new(Appearance::default());
        let before = mapped((0.25, 0.25, 0.5, 0.5));
        interface.changed(&before);

        let after = mapped((0.4, 0.25, 0.5, 0.5));
        assert!(interface.changed(&after), "panning did not ask for a frame");
    }

    /// And a framing that has not moved does not ask for one, or the viewer
    /// redraws forever over a still picture.
    #[test]
    fn a_still_framing_is_not_a_change() {
        let mut interface = Interface::new(Appearance::default());
        let status = mapped((0.25, 0.25, 0.5, 0.5));
        interface.changed(&status);

        assert!(!interface.changed(&status), "an unchanged framing asked for a frame");
    }

    /// The map sits in the corner the other panels leave alone. Measured off
    /// the layout rather than reasoned about, the way the histogram's place is.
    #[test]
    fn the_map_does_not_cover_the_histogram() {
        let mut interface = Interface::new(Appearance::default());
        interface.toggle_histogram();
        let status = Status {
            histogram: Some(crate::histogram::Histogram {
                channels: [vec![1; BUCKETS], vec![1; BUCKETS], vec![1; BUCKETS]],
                luma: vec![1; BUCKETS],
                counted: BUCKETS as u32,
            }),
            ..mapped((0.25, 0.25, 0.5, 0.5))
        };

        let histogram = laid_out_rect(&mut interface, &status, egui::Id::unique("histogram"), 700.0);
        let minimap = laid_out_rect(&mut interface, &status, egui::Id::unique("minimap"), 700.0);
        let (Some(histogram), Some(minimap)) = (histogram, minimap) else {
            panic!("a panel that is showing was not laid out: {histogram:?}, {minimap:?}");
        };

        assert!(!histogram.intersects(minimap), "the map covers the histogram: {histogram:?} and {minimap:?}");
    }

    /// The frame points at the part of the picture that is on screen, in the
    /// map's own coordinates. The property the whole panel exists for, checked
    /// against the arithmetic rather than against a screenshot.
    #[test]
    fn the_frame_lands_on_the_part_that_is_visible() {
        let map = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let rect = framed(map, (0.5, 0.25, 0.5, 0.5));

        assert!((rect.left() - 50.0).abs() < 0.01, "left {rect:?}");
        assert!((rect.top() - 25.0).abs() < 0.01, "top {rect:?}");
        assert!((rect.width() - 50.0).abs() < 0.01, "width {rect:?}");
    }

    /// At a deep zoom the visible part is a hair, and a frame drawn to scale
    /// would be thinner than its own outline — invisible exactly when the map
    /// is most needed.
    #[test]
    fn a_tiny_frame_is_still_findable() {
        let map = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let rect = framed(map, (0.5, 0.5, 0.001, 0.001));

        assert!(rect.width() >= MINIMAP_MIN_FRAME, "width {}", rect.width());
        assert!(rect.height() >= MINIMAP_MIN_FRAME, "height {}", rect.height());
        assert!(map.contains_rect(rect), "the widened frame left the map: {rect:?}");
    }

    /// Widened against an edge, it stays on the map rather than hanging off it.
    #[test]
    fn a_frame_in_the_corner_stays_on_the_map() {
        let map = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        for at in [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0), (1.0, 0.0)] {
            let rect = framed(map, (at.0, at.1, 0.001, 0.001));
            assert!(map.contains_rect(rect), "a frame at {at:?} left the map: {rect:?}");
        }
    }

    /// A chrome rule changing has to be drawn, or the setting is chosen and
    /// nothing happens until something else asks for a frame.
    #[test]
    fn a_changed_chrome_rule_is_a_change() {
        let mut interface = Interface::new(Appearance::default());
        interface.changed(&status());

        interface.set_chrome(Appearance {
            toolbar: Chrome::Hover,
            status_line: Chrome::Never,
            backdrop: Backdrop::default(),
            ..Appearance::default()
        });
        assert!(interface.changed(&status()), "hiding the status line went unnoticed");
    }

    /// The toolbar is chrome, so its coming and going has to be drawn.
    #[test]
    fn the_toolbar_appearing_is_a_change() {
        let mut interface = Interface::new(Appearance::default());
        interface.changed(&status());
        interface.follow_pointer(Some((400.0, 10.0)));
        assert!(interface.changed(&status()), "the toolbar appearing went unnoticed");
        interface.follow_pointer(None);
        assert!(interface.changed(&status()), "the toolbar going away went unnoticed");
    }

    #[test]
    fn showing_the_key_sheet_is_a_change() {
        let mut interface = Interface::new(Appearance::default());
        interface.changed(&status());
        interface.toggle_keys();
        assert!(interface.changed(&status()), "opening the key sheet went unnoticed");
        interface.toggle_keys();
        assert!(interface.changed(&status()), "closing the key sheet went unnoticed");
    }

    #[test]
    fn a_toast_fades_and_then_finishes() {
        let now = Instant::now();
        let toast = Toast {
            text: "path copied".into(),
            about: None,
            raised: now,
        };

        assert_eq!(toast.opacity(now), Some(1.0));
        // Still fully opaque well before the fade begins.
        assert_eq!(toast.opacity(now + TOAST_LIFETIME - TOAST_FADE), Some(1.0));

        // Half way through the fade.
        let half = toast.opacity(now + TOAST_LIFETIME - TOAST_FADE / 2).expect("still up");
        assert!((half - 0.5).abs() < 0.05, "half way through the fade the toast was {half}");

        // Finished.
        assert_eq!(toast.opacity(now + TOAST_LIFETIME), None);
        assert_eq!(toast.opacity(now + TOAST_LIFETIME * 2), None);

        // One that has a reason to give is up for as long as that takes to read.
        let refusal = Toast {
            text: "photo.png cannot carry a keep mark: no other program would see one in a PNG".into(),
            ..toast
        };
        assert_eq!(refusal.opacity(now + TOAST_LIFETIME), Some(1.0));
        assert_eq!(refusal.opacity(now + TOAST_LIFETIME * 2), None);
    }

    /// A sentence longer than the window goes on to another line. It used to
    /// run off both sides, and the reason at its end was never seen.
    #[test]
    fn a_long_toast_stays_inside_the_window() {
        let mut interface = Interface::new(Appearance::default());
        let mut heights = Vec::new();
        for text in ["short", &"a photograph with a long name ".repeat(8)] {
            interface.toasts.clear();
            interface.toast(text, Instant::now());
            let there = laid_out_rect(&mut interface, &status(), egui::Id::unique("toasts"), 600.0).expect("the toast is up");
            assert!(there.left() >= 0.0 && there.right() <= 900.0, "{there:?}");
            heights.push(there.height());
        }
        assert!(heights[1] > heights[0], "{heights:?}");
    }

    /// A toast has to be drawn as it fades, so it is the one thing here that
    /// asks the loop to wake. When none is up, it asks for nothing.
    #[test]
    fn only_a_live_toast_asks_for_a_wakeup() {
        let mut interface = Interface::new(Appearance::default());
        let now = Instant::now();

        assert_eq!(interface.tick(now), None, "an idle interface asked to be woken");

        interface.toast("path copied", now);
        let due = interface.tick(now).expect("a live toast asks for a frame");
        assert!(due > now, "the deadline is in the past, so the loop would spin");
        assert_eq!(due, now + TOAST_LIFETIME - TOAST_FADE, "nothing changes before the fade begins");

        // The fade is steps, and the last of them is the end: a frame asked
        // for any later would leave the message up until something else drew.
        let fading = now + TOAST_LIFETIME - TOAST_FADE / 2;
        assert_eq!(interface.tick(fading), Some(fading + FADE_STEP));
        let last = now + TOAST_LIFETIME - FADE_STEP / 2;
        assert_eq!(interface.tick(last), Some(now + TOAST_LIFETIME));

        // Once it has expired it is dropped, and nothing asks again.
        assert_eq!(interface.tick(now + TOAST_LIFETIME), None, "a finished toast still asked to be woken");
    }

    /// Lay out one frame with the pointer where it is, optionally clicking,
    /// and report what the interface asked for.
    ///
    /// This goes through egui's real layout and hit testing: a test that only
    /// read `Action` back from a function I wrote would prove that the enum
    /// exists, not that a button can be pressed.
    fn press(interface: &mut Interface, at: egui::Pos2, click: bool) -> Option<Action> {
        press_showing(interface, at, click, &status())
    }

    /// The same, with the status the toolbar is laid out against spelled out:
    /// what a button does depends on what is being shown.
    fn press_showing(interface: &mut Interface, at: egui::Pos2, click: bool, status: &Status) -> Option<Action> {
        let mut events = vec![egui::Event::PointerMoved(at)];
        if click {
            events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
            events,
            ..Default::default()
        };
        let (mut output, action, _) = interface.layout(raw, status, &mut Config::default(), Instant::now());
        // egui insists its texture deltas are acknowledged rather than
        // dropped, the same as the renderer does with them for real.
        output.textures_delta.clear();
        action
    }

    /// Where a toolbar button ends up in the window `press` lays out: where a
    /// screen reader is told it is, since what it shows is a drawing.
    fn find_button(interface: &mut Interface, wanted: Action) -> egui::Pos2 {
        let name = tool_for(&status(), wanted).name();
        let seen = settled_at(interface, &status(), 900.0);
        seen.on_bar(&name).unwrap_or_else(|| panic!("{name:?} is not on the bar")).rect.center()
    }

    #[test]
    fn a_trail_is_the_folders_and_then_the_file() {
        let path = std::path::Path::new("/photos/2026/iceland/falls.jpg");
        assert_eq!(trail(path), ["photos", "2026", "iceland", "falls.jpg"]);
    }

    #[test]
    fn a_narrow_trail_gives_up_the_far_folders_first() {
        // One point per character, so the arithmetic is readable.
        let measure = |text: &str| text.chars().count() as f32;
        let steps: Vec<String> = ["photos", "2026", "iceland", "falls.jpg"].map(String::from).to_vec();
        let whole: f32 = 6.0 + 4.0 + 7.0 + 9.0 + 3.0 * 5.0;
        assert_eq!(fit_trail(&steps, whole, &measure), &steps[..], "everything fits in exactly its own width");
        // Short by one: the farthest folder goes, and the ellipsis takes a
        // little of what it freed.
        assert_eq!(fit_trail(&steps, whole - 1.0, &measure), &steps[1..]);
        // Room for nothing: the file is still there.
        assert_eq!(fit_trail(&steps, 0.0, &measure), &steps[3..]);
    }

    #[test]
    fn the_nearest_folder_is_the_last_to_go() {
        let measure = |text: &str| text.chars().count() as f32;
        let steps: Vec<String> = ["photos", "2026", "iceland", "falls.jpg"].map(String::from).to_vec();
        // The file, its folder, and the ellipsis before them.
        let room = 9.0 + 5.0 + 7.0 + 1.0 + 5.0;
        assert_eq!(fit_trail(&steps, room, &measure), &steps[2..]);
    }

    /// The measurement the toolbar exists for: a button can be pressed, and
    /// pressing it asks for the thing it is labelled with.
    #[test]
    fn a_toolbar_button_can_actually_be_pressed() {
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));

        let at = find_button(&mut interface, Action::Next);

        // Moving over it without pressing asks for nothing.
        assert_eq!(press(&mut interface, at, false), None, "hovering a button acted on it");
        // And pressing it asks for exactly one thing.
        assert_eq!(press(&mut interface, at, true), Some(Action::Next));
    }

    /// A press must reach the toolbar even though it changes no status.
    ///
    /// This is the defect that shipped in v0.17.0 and was found by hand, not
    /// by the suite: the interface was laid out only when its own digest
    /// changed, and a click on a button changes nothing in the digest — the
    /// file, the zoom, the mode are all what they were. So the frame carrying
    /// the press was never laid out and the button did nothing. The viewer
    /// asks egui whether it wants a frame now; this holds the property that
    /// made the answer necessary.
    #[test]
    fn a_press_changes_no_status_and_must_still_be_seen() {
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        let at = find_button(&mut interface, Action::Next);

        // Settle: lay out until the digest stops moving, which is the state
        // the viewer is in while someone reaches for a button.
        press(&mut interface, at, false);
        interface.changed(&status());
        assert!(!interface.changed(&status()), "the fixture never settled, so this proves nothing");

        // The press itself still has to be answered.
        assert_eq!(press(&mut interface, at, true), Some(Action::Next), "a press was lost on a settled interface");
    }

    /// Lay out one frame with the Info panel up, and report what it copied.
    fn info_frame(interface: &mut Interface, status: &Status, click: Option<egui::Pos2>) -> Vec<String> {
        let mut events = Vec::new();
        if let Some(at) = click {
            events.push(egui::Event::PointerMoved(at));
            events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0))),
            events,
            ..Default::default()
        };
        let (mut output, _, _) = interface.layout(raw, status, &mut Config::default(), Instant::now());
        output.textures_delta.clear();
        output
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// A status with the metadata a camera writes.
    pub(crate) fn photographed() -> Status {
        let mut status = status();
        status.metadata = Metadata {
            shot: crate::metadata::Shot {
                camera: Some("NITID Probe One".into()),
                iso: Some(400),
                ..Default::default()
            },
            location: Some(crate::metadata::Location {
                latitude: -25.2637,
                longitude: -57.5759,
            }),
        };
        status.file_size = Some(3_500_000);
        status
    }

    /// Clicking a row copies its value. That is what makes the panel useful
    /// rather than only readable: a coordinate or a lens name is nearly always
    /// wanted somewhere else, and reading it off the screen to type it back in
    /// is the part that wastes it.
    #[test]
    fn a_row_of_the_panel_copies_what_it_shows() {
        let mut interface = Interface::new(Appearance::default());
        interface.toggle_info();
        let status = photographed();

        // Settle, then walk the panel's own column looking for the row that
        // copies the coordinates.
        info_frame(&mut interface, &status, None);
        let wanted = crate::metadata::Location {
            latitude: -25.2637,
            longitude: -57.5759,
        }
        .as_text();

        let mut copied = Vec::new();
        for y in 20..680 {
            // The panel is 300 points wide at the right-hand edge of a 900
            // point window, so its values sit near the right.
            let at = egui::pos2(760.0, y as f32);
            info_frame(&mut interface, &status, None);
            copied.extend(info_frame(&mut interface, &status, Some(at)));
            if copied.contains(&wanted) {
                break;
            }
        }

        assert!(copied.contains(&wanted), "no row copied the coordinates; what was copied: {copied:?}",);
    }

    /// A panel that is not up copies nothing, whatever is clicked.
    #[test]
    fn a_hidden_panel_copies_nothing() {
        let mut interface = Interface::new(Appearance::default());
        let status = photographed();
        info_frame(&mut interface, &status, None);

        let mut copied = Vec::new();
        for y in (20..680).step_by(7) {
            copied.extend(info_frame(&mut interface, &status, Some(egui::pos2(760.0, y as f32))));
        }
        assert!(copied.is_empty(), "a hidden panel copied {copied:?}");
    }

    /// A reading taken from a real picture through a real conversion, so what
    /// the panel paints can be told from the file's own numbers: every pixel is
    /// its own colour, and its display colour is not its file colour.
    pub(crate) fn converted_reading() -> Reading {
        let transform = crate::color::ColorTransform::new(&moxcms::ColorProfile::new_display_p3(), &moxcms::ColorProfile::new_srgb());
        let side = NEIGHBOURHOOD_SIDE as u32;
        let mut pixels = Vec::new();
        for y in 0..side {
            for x in 0..side {
                pixels.extend_from_slice(&[(200 - x * 10) as u8, (60 + y * 10) as u8, 60, 255]);
            }
        }
        let image = crate::image_source::DecodedImage {
            width: side,
            height: side,
            pixels,
            depth: Depth::Eight,
        };
        let centre = NEIGHBOURHOOD_RADIUS as u32;
        let reading =
            crate::eyedropper::read(&image, crate::image_source::Orientation::Normal, &transform, (centre, centre)).expect("the centre is inside the picture");
        assert!(
            reading.converted(),
            "the fixture does not convert, so the test could not tell file from display"
        );
        reading
    }

    /// Every rectangle's fill in one laid-out frame.
    fn painted_fills(interface: &mut Interface, status: &Status, config: &mut Config) -> Vec<egui::Color32> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
            ..Default::default()
        };
        let (mut output, _, _) = interface.layout(raw, status, config, Instant::now());
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => Some(rect.fill),
                _ => None,
            })
            .collect()
    }

    /// With the magnifier on, the eyedropper paints every pixel of the
    /// neighbourhood in the display's colour; with it off, only the one being
    /// read. A grid computed and never drawn, or drawn in the file's numbers,
    /// would pass every test in `eyedropper.rs` and show the person nothing.
    #[test]
    fn the_eyedropper_paints_the_pixels_around_the_pointer() {
        let reading = converted_reading();
        let mut status = status();
        status.picking = true;
        status.reading = Some(reading);
        let mut interface = Interface::new(Appearance::default());
        let mut config = Config::default();
        assert!(config.tools.magnifier, "the magnifier is meant to be on by default");

        // Settle first: an `Area` places itself on the frame after it measures.
        painted_fills(&mut interface, &status, &mut config);
        let fills = painted_fills(&mut interface, &status, &mut config);
        for row in 0..NEIGHBOURHOOD_SIDE {
            for column in 0..NEIGHBOURHOOD_SIDE {
                let [r, g, b] = reading.around.cell(column, row).expect("every cell of a centred reading is inside");
                assert!(
                    fills.contains(&egui::Color32::from_rgb(r, g, b)),
                    "cell ({column}, {row}) of the neighbourhood, {:?}, was not painted",
                    [r, g, b],
                );
            }
        }

        config.tools.magnifier = false;
        painted_fills(&mut interface, &status, &mut config);
        let fills = painted_fills(&mut interface, &status, &mut config);
        let [r, g, b] = reading.display;
        assert!(
            fills.contains(&egui::Color32::from_rgb(r, g, b)),
            "with the magnifier off the swatch was not painted"
        );
        for row in 0..NEIGHBOURHOOD_SIDE {
            for column in 0..NEIGHBOURHOOD_SIDE {
                if (column, row) == (NEIGHBOURHOOD_RADIUS, NEIGHBOURHOOD_RADIUS) {
                    continue;
                }
                let [r, g, b] = reading.around.cell(column, row).expect("inside");
                assert!(
                    !fills.contains(&egui::Color32::from_rgb(r, g, b)),
                    "with the magnifier off, neighbour ({column}, {row}) was still painted",
                );
            }
        }
    }

    /// Turning the magnifier on or off is a change worth a frame: nothing else
    /// in the status moves when the setting does.
    #[test]
    fn switching_the_magnifier_is_a_change() {
        let mut status = status();
        status.picking = true;
        status.reading = Some(converted_reading());
        let mut interface = Interface::new(Appearance::default());
        let mut config = Config::default();

        painted_fills(&mut interface, &status, &mut config);
        interface.changed(&status);
        assert!(!interface.changed(&status), "an unchanged panel asked for a frame");

        config.tools.magnifier = false;
        painted_fills(&mut interface, &status, &mut config);
        assert!(interface.changed(&status), "turning the magnifier off went unnoticed");
    }

    /// The panel opening and closing is a change worth drawing.
    #[test]
    fn opening_the_panel_is_a_change() {
        let mut interface = Interface::new(Appearance::default());
        interface.changed(&status());
        interface.toggle_info();
        assert!(interface.changed(&status()), "opening the panel went unnoticed");
        interface.toggle_info();
        assert!(interface.changed(&status()), "closing the panel went unnoticed");
    }

    /// The settings, open at a section, over settings that are kept.
    struct Settings {
        interface: Interface,
        config: Config,
        size: egui::Vec2,
    }

    impl Settings {
        fn open(section: Section) -> Self {
            let mut interface = Interface::new(Appearance::default());
            interface.toggle_settings();
            interface.section = section;
            let mut settings = Self {
                interface,
                config: Config::default(),
                size: egui::vec2(900.0, 700.0),
            };
            // egui places a window on the frame after it first lays it out, so
            // a click on the very first frame would land where nothing is yet.
            settings.look();
            settings.interface.take_owed_frame();
            settings
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Seen {
            frame_with(&mut self.interface, &status(), &mut self.config, self.size, events)
        }

        /// The dialog as it settles.
        fn look(&mut self) -> Seen {
            self.frame(Vec::new());
            self.frame(Vec::new())
        }

        fn click(&mut self, at: egui::Pos2) -> Seen {
            self.frame(vec![egui::Event::PointerMoved(at)]);
            self.frame(vec![egui::Event::PointerMoved(at), button_event(at, true), button_event(at, false)])
        }

        /// Press the control a screen reader is told of by this name.
        fn press(&mut self, name: &str) -> Seen {
            let seen = self.look();
            let place = seen
                .control(name)
                .unwrap_or_else(|| {
                    panic!(
                        "the settings have no {name:?}: {:?}",
                        seen.controls.iter().map(|told| &told.name).collect::<Vec<_>>()
                    )
                })
                .rect;
            self.click(place.center())
        }
    }

    /// The dialog is reachable and its controls change the settings: a
    /// settings page whose switches are painted but wired to nothing would
    /// pass every test that only asked whether it rendered. Every section has
    /// something in it that is pressed here and comes out in the settings.
    #[test]
    fn a_control_in_every_section_changes_its_setting() {
        type Changed = fn(&Config) -> bool;
        let pressed: [(Section, &str, Changed); 7] = [
            (Section::Gestures, "next image", |config| {
                config.gestures.wheel != Config::default().gestures.wheel
            }),
            (Section::Appearance, "always", |config| config.appearance.toolbar == Chrome::Always),
            (Section::Opening, "size", |config| config.behaviour.order.key == SortKey::Size),
            (Section::Tools, "hex", |config| config.tools.units != Config::default().tools.units),
            (Section::Updates, "Keep nitid up to date", |config| config.updates == Updates::Off),
            (Section::Opening, "descending", |config| config.behaviour.order.descending),
            (Section::Appearance, "never", |config| config.appearance.toolbar == Chrome::Never),
        ];
        for (section, control, changed) in pressed {
            let mut settings = Settings::open(section);
            assert!(!changed(&settings.config), "{control:?} is set to begin with, so this proves nothing");
            let seen = settings.press(control);
            assert!(seen.edited, "pressing {control:?} in {section:?} reported no change");
            assert!(changed(&settings.config), "pressing {control:?} in {section:?} changed something else");
        }
    }

    /// The Updates page's one switch flips the one setting. A switch for
    /// reaching the network that was painted and wired to nothing would be
    /// worse than having none.
    #[test]
    fn the_updates_page_switches_updates() {
        let mut settings = Settings::open(Section::Updates);
        assert_eq!(settings.config.updates, Updates::Automatic);
        // The words answer as much as the box beside them does.
        let words = settings.look().says("Keep nitid up to date").expect("the page shows no switch");

        assert!(settings.click(words.center()).edited, "clicking the switch reported no change");
        assert_eq!(settings.config.updates, Updates::Off, "the switch did not switch updates off");
        let mut back = settings.config.clone();
        back.updates = Updates::Automatic;
        assert_eq!(back, Config::default(), "the switch changed something else as well");

        settings.click(words.center());
        assert_eq!(settings.config.updates, Updates::Automatic, "the switch did not switch updates back on");
    }

    /// The button beside it asks once, and changes no setting.
    #[test]
    fn the_updates_page_can_be_asked_to_look_now() {
        let mut settings = Settings::open(Section::Updates);
        assert!(!settings.interface.take_check_updates());
        assert!(!settings.press("Check for updates").edited);
        assert!(settings.interface.take_check_updates(), "the button asked for nothing");
        assert!(!settings.interface.take_check_updates(), "one press asked twice");
        assert_eq!(settings.config, Config::default());
    }

    /// The sentences that say what leaves the machine are no use cut off, so
    /// they and the longest status there is stay inside the dialog, and the
    /// dialog inside the window. Measured from what was laid out, at the
    /// smallest window the viewer can reasonably be.
    #[test]
    fn the_updates_page_fits() {
        let mut settings = Settings::open(Section::Updates);
        settings.interface.set_update_status(Some(
            "This is v0.42.0. The last update did not go through: the new copy did not work there, and the old one was put back".to_string(),
        ));
        settings.interface.set_resident_status(Some(
            "nitid is not in the background, so Space in Explorer does nothing: it was told to quit from its icon 12 minutes ago. It is back when you next sign in, or at once with `nitid install`."
                .to_string(),
        ));
        settings.size = egui::vec2(800.0, 600.0);
        settings.look();
        let seen = settings.look();
        let dialog = settings
            .interface
            .context()
            .memory(|memory| memory.area_rect(egui::Id::unique("settings")))
            .expect("the dialog is up");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, settings.size);
        assert!(screen.contains_rect(dialog), "the dialog {dialog:?} leaves the window");

        // The page's own words: the status line behind the dialog is not its
        // to keep inside.
        for words in [
            "Keep nitid up to date",
            "no picture or file name ever leaves this machine",
            "nitid asks nobody anything until you do",
            "did not go through",
            "In the background",
            "told to quit from its icon",
        ] {
            let bounds = seen.says(words).unwrap_or_else(|| panic!("the page does not say `{words}`"));
            assert!(dialog.expand(1.0).contains_rect(bounds), "`{words}` at {bounds:?} leaves the dialog {dialog:?}");
        }
    }

    /// The settings fit whatever window they are opened in: smaller than they
    /// would like, they are as large as the window lets them be, with the list
    /// of sections and the cross still in it.
    #[test]
    fn the_settings_fit_a_small_window() {
        for size in [egui::vec2(900.0, 700.0), egui::vec2(640.0, 480.0), egui::vec2(560.0, 360.0)] {
            let mut settings = Settings::open(Section::Opening);
            settings.size = size;
            settings.look();
            let seen = settings.look();
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for name in ["Close settings (Esc)", "Gestures", "Files"] {
                let place = seen.control(name).unwrap_or_else(|| panic!("no {name:?} in a window of {size:?}")).rect;
                assert!(window.contains_rect(place), "{name:?} at {place:?} is off a window of {size:?}");
            }
        }
    }

    /// With the dialog closed, the same clicks change nothing: the settings
    /// are only editable while they are on screen.
    #[test]
    fn a_closed_settings_dialog_changes_nothing() {
        let mut settings = Settings::open(Section::Opening);
        let controls = settings.look().controls;
        settings.interface.close_settings();
        settings.look();
        assert!(controls.len() > 20, "only {} places to click were found", controls.len());
        for told in controls {
            settings.click(told.rect.center());
        }
        assert_eq!(settings.config, Config::default(), "a closed dialog changed the settings");
    }

    /// The cross in the title bar puts the dialog away. Esc is not the only
    /// way out: a dialog whose only exit is a key is one people hunt for an
    /// exit from, which is what the owner found on the first cut.
    ///
    /// And pressing it leaves a frame owed. The press happens inside the
    /// layout that still draws the dialog, so the frame without it has to be
    /// asked for. Without this the window stayed on screen until the pointer
    /// moved — the owner found it, and the key path did not show it because a
    /// keypress asks for a frame anyway.
    #[test]
    fn the_cross_puts_the_settings_away_and_asks_for_the_frame_without_them() {
        let mut settings = Settings::open(Section::Gestures);
        assert!(settings.interface.settings_shown(), "the dialog was not up to begin with");
        settings.look();
        settings.interface.take_owed_frame();

        settings.press("Close settings (Esc)");
        assert!(!settings.interface.settings_shown(), "the cross did not close the settings");
        assert!(
            settings.interface.take_owed_frame(),
            "the cross closed the dialog without asking for the frame that leaves it out, so it would \
             stay on screen until something else woke the loop"
        );
    }

    /// Every other box and sheet has a cross too, and it puts away what it is
    /// on.
    #[test]
    fn every_sheet_has_a_cross_that_works() {
        let mut keys = Interface::new(Appearance::default());
        keys.toggle_keys();
        let mut passport = Interface::new(Appearance::default());
        passport.toggle_passport();
        let mut asking = Interface::new(Appearance::default());
        asking.begin_rename("photo.jpg");
        let mut saving = Interface::new(Appearance::default());
        saving.begin_save("photo.jpg", false, false);
        let mut explained = status();
        explained.passport = Some(Passport {
            source: Some("Display P3".into()),
            display: Some("sRGB".into()),
            converting: true,
            distance: 0.1,
            caveat: None,
            codes: None,
        });

        type Shown = fn(&Interface) -> bool;
        let sheets: [(&str, Interface, Shown); 4] = [
            ("Close the list (Esc)", keys, |interface| interface.keys_shown),
            ("Close (Esc)", passport, Interface::passport_shown),
            ("Close and change nothing (Esc)", asking, Interface::typing),
            ("Close without saving (Esc)", saving, Interface::saving),
        ];
        for (cross, mut interface, shown) in sheets {
            let status = if cross == "Close (Esc)" { &explained } else { &status() };
            let seen = settled_at(&mut interface, status, 900.0);
            let place = seen.control(cross).unwrap_or_else(|| panic!("no {cross:?}")).rect;
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
            assert!(window.contains_rect(place), "{cross:?} is off the window, at {place:?}");
            assert!(shown(&interface), "{cross:?} is on nothing");
            click_at(&mut interface, status, 900.0, place.center());
            assert!(!shown(&interface), "{cross:?} at {place:?} closed nothing");
        }
    }

    /// A window is fully drawn on the frame it appears, not faded in over
    /// several.
    ///
    /// egui fades a window's opacity in over a fifth of a second, and an
    /// animation needs a frame for every step. This viewer lays out only when
    /// something asks it to, so a faded window stopped half-transparent until
    /// the pointer moved — which is how the owner found it.
    ///
    /// Judged by comparing the window's own first frame against its settled
    /// one: a fading window paints its second frame more strongly than its
    /// first, and one that is simply there paints both the same. Reading a
    /// single frame's strongest alpha does not work — the toolbar and status
    /// line are painted at 220 in the same frame and drown the window out.
    #[test]
    fn a_window_is_opaque_on_the_frame_it_appears() {
        let painted = |shown: fn(&mut Interface), status: Status, name: &str| {
            let mut interface = Interface::new(Appearance::default());
            shown(&mut interface);
            let mut config = Config::default();

            let mut frame = || {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
                    ..Default::default()
                };
                let (mut output, _, _) = interface.layout(raw, &status, &mut config, Instant::now());
                output.textures_delta.clear();
                // How much colour the frame carries altogether. A window
                // drawn at a fraction of its opacity contributes less of it.
                output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Rect(rect) => Some(u32::from(rect.fill.a())),
                        _ => None,
                    })
                    .sum::<u32>()
            };

            // The first frame measures the window without placing it, so the
            // second is the one it first appears on. That much is egui's
            // design and is answered by asking for the second frame; what
            // must not happen is the *third* being stronger than the second,
            // which is a fade still running.
            frame();
            let appeared = frame();
            // Several more, so any animation has certainly finished.
            let settled = (0..8).map(|_| frame()).next_back().unwrap_or(0);

            assert_eq!(
                appeared, settled,
                "the {name} window painted {appeared} on the frame it appeared and {settled} once settled, so it           was fading in and would stall part-way until something else asked for a frame"
            );
        };

        painted(Interface::toggle_settings, status(), "settings");
        painted(Interface::toggle_keys, status(), "keys");

        // The overlay panels are `Area`s rather than `Window`s, and egui fades
        // those in too. The fix for the windows in v0.24.0 did not reach them,
        // and the eyedropper's cells were the first thing measured closely
        // enough to show it: the frame they appeared on carried a quarter of
        // their colour.
        let mut counted = status();
        counted.histogram = Some(counted_histogram());
        painted(Interface::toggle_histogram, counted, "histogram");

        let mut picking = status();
        picking.picking = true;
        picking.reading = Some(converted_reading());
        painted(|_| {}, picking, "eyedropper");
    }

    /// A panel opened by a toolbar button is drawn in full without any further
    /// input, and egui is the one that says how many frames that takes.
    ///
    /// The defect this holds shut, reported twice from hands-on runs (v0.27.0
    /// and again after the v0.27.1 fix): click the gear on a freshly started
    /// viewer and the settings never appear, until the pointer moves or a key
    /// is pressed — after which they behave for the rest of the session.
    ///
    /// The reason a fix missed it once is worth keeping. A window egui has
    /// just been told to show needs **two** more layouts, not one: the first
    /// measures it, the second places it. v0.27.1 granted exactly one, so the
    /// panel stayed measured but unplaced. Counting frames on our side is the
    /// mistake; the number belongs to egui, which reports it by asking for an
    /// immediate repaint until it has nothing left to finish.
    ///
    /// So this walks the real sequence and stops the way the viewer does —
    /// laying out only while egui asks — then insists the panel is fully
    /// drawn at the end. A viewer that stopped one frame early fails here.
    #[test]
    fn a_panel_opened_by_a_button_finishes_without_further_input() {
        let mut interface = Interface::new(Appearance::default());
        let mut config = Config::default();
        interface.toolbar_shown = true;

        // A frame with nothing open, to settle the toolbar. Its size is what
        // "the panel is not up" looks like, for the comparison at the end.
        let quiet = layout_shapes(&mut interface, &mut config);

        // The gear is answered inside a layout, which is what makes this
        // defect possible: `act` opens the panel between frames.
        interface.toggle_settings();

        // From here nothing else may reach the viewer — no pointer, no key.
        // The loop runs exactly while egui says it is not finished, with a
        // ceiling so a genuine spin fails the test rather than hanging it.
        let mut frames = 0;
        let shapes;
        loop {
            let (drawn, unfinished) = layout_asking(&mut interface, &mut config);
            frames += 1;
            assert!(frames < 20, "egui never stopped asking for frames: this would spin the loop");
            if !unfinished {
                shapes = drawn;
                break;
            }
        }

        assert!(
            frames >= 2,
            "the panel settled in {frames} frame(s); if egui no longer needs two, this test has stopped describing it",
        );
        assert!(
            shapes > quiet,
            "the settings were opened but the last frame drew no more than the closed viewer ({shapes} shapes against {quiet}), so the panel never made it onto the screen",
        );
    }

    /// A status with the crop box up, framing `rect` of the window.
    pub(crate) fn status_cropping(rect: egui::Rect, lossless: Option<Lossless>) -> Status {
        Status {
            crop: Some(CropView {
                rect,
                size: (800, 600),
                ratio: crate::crop::Ratio::Free,
                lossless,
                narrows: false,
            }),
            ..status()
        }
    }

    /// Lay out one frame over a window of a known size, and hand back what was
    /// drawn.
    fn layout_over(interface: &mut Interface, config: &mut Config, status: &Status, window: egui::Vec2) -> Vec<egui::ClippedPrimitive> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, window)),
            events: Vec::new(),
            ..Default::default()
        };
        // Two frames, for the reason written on `owed_frame` above: egui has no
        // size for an `Area` it has just been told to show, so the frame that
        // introduces it measures it and the next one places it. The
        // application asks for that second frame; a test has to as well, or it
        // measures the frame where the overlay has not been positioned yet and
        // concludes it was never drawn.
        let (mut first, _, _) = interface.layout(raw.clone(), status, config, Instant::now());
        first.textures_delta.clear();
        drop(interface.context().tessellate(first.shapes, 1.0));

        let (mut output, _, _) = interface.layout(raw, status, config, Instant::now());
        // egui hands back a texture delta that a real frame would upload, and
        // panics on drop if nobody did. Nothing here draws to a device.
        output.textures_delta.clear();
        interface.context().tessellate(output.shapes, 1.0)
    }

    /// The clean-copy box says what the file carries, rather than asking for
    /// trust.
    ///
    /// The one thing about this feature a person can actually check before they
    /// press the button is what the box tells them, so it is checked here — by
    /// laying the box out and reading the text off the shapes, which is as close
    /// to looking at the screen as a test gets.
    ///
    /// Each case names something different, and the differences are the point:
    /// a box that said the same thing whatever the file held would be a box that
    /// had stopped answering.
    #[test]
    fn the_clean_box_names_what_the_file_carries() {
        /// Lay the box out over `found` and read back every word on screen.
        fn shown(found: crate::scrub::Found, turn: Option<&str>, bakeable: bool) -> String {
            let mut interface = Interface::new(Appearance::default());
            let mut config = Config::default();
            interface.begin_clean("photograph.jpg", found, turn.map(str::to_string), bakeable);

            let mut said = String::new();
            for frame in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
                    events: Vec::new(),
                    ..Default::default()
                };
                let (mut output, _, _) = interface.layout(raw, &status(), &mut config, Instant::now());
                output.textures_delta.clear();
                if frame == 1 {
                    for shape in &output.shapes {
                        collect_text(&shape.shape, &mut said);
                    }
                }
                drop(interface.context().tessellate(output.shapes, 1.0));
            }
            said
        }

        let carrying = crate::scrub::Found {
            exif: true,
            xmp: true,
            iptc: false,
            profile: true,
            bytes: 4096,
        };

        // A photograph from a phone held sideways: the box names what is there,
        // says which way the pixels would turn, and says the profile stays.
        let said = shown(carrying, Some("a quarter clockwise"), true);
        assert!(said.contains("photograph.jpg"), "the box does not say which file it is about: {said}");
        assert!(said.contains("EXIF, XMP"), "the box does not name what is carried: {said}");
        assert!(said.contains("4.0 kB"), "the box does not say how much: {said}");
        assert!(said.contains("a quarter clockwise"), "the box does not say which way the pixels turn: {said}");
        assert!(said.contains("Save a copy"), "the box has no way to say yes: {said}");
        assert!(said.contains("Cancel"), "the box has no way out: {said}");
        // The claim the whole feature rests on, said where the choice is made.
        assert!(
            said.contains("no encoder runs"),
            "the box does not say the picture is not re-compressed: {said}"
        );

        // A file whose pixels cannot take the turn says so instead of quietly
        // doing one thing or the other.
        let refused = shown(carrying, Some("half round"), false);
        assert!(
            refused.contains("cannot be turned without re-compressing"),
            "the box does not say the turn will be kept as a tag: {refused}"
        );
        assert!(
            refused.contains("Everything else still goes"),
            "the box does not say the rest is still removed: {refused}"
        );

        // And one that carries nothing says that, rather than an empty list.
        let empty = shown(crate::scrub::Found::default(), None, false);
        assert!(empty.contains("nothing to strip"), "an empty file is not described as empty: {empty}");
    }

    /// No sentence the viewer shows has a hole in the middle of it.
    ///
    /// A guard against a defect that is invisible to every other test here: a
    /// Rust string broken across source lines with a trailing `\` keeps the
    /// next line's indentation unless the continuation is written exactly
    /// right, and `cargo fmt` will happily re-indent it into a run of twenty
    /// spaces. The text still says the right words, so a test that asks whether
    /// a phrase is present passes — and the box shows "a picture without one is
    /// not                      anonymous".
    ///
    /// Found by reading the output of a failing assertion, which is the only
    /// reason it was noticed at all.
    #[test]
    fn nothing_the_viewer_says_has_a_gap_in_it() {
        let carrying = crate::scrub::Found {
            exif: true,
            xmp: true,
            iptc: true,
            profile: true,
            bytes: 4096,
        };

        // Every box that shows prose, laid out and read back.
        for (name, said) in [
            ("the clean-copy box", {
                let mut interface = Interface::new(Appearance::default());
                let mut config = Config::default();
                interface.begin_clean("photograph.jpg", carrying, Some("half round".to_string()), false);
                let mut said = String::new();
                for frame in 0..2 {
                    let raw = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
                        events: Vec::new(),
                        ..Default::default()
                    };
                    let (mut output, _, _) = interface.layout(raw, &status(), &mut config, Instant::now());
                    output.textures_delta.clear();
                    if frame == 1 {
                        for shape in &output.shapes {
                            collect_text(&shape.shape, &mut said);
                        }
                    }
                    drop(interface.context().tessellate(output.shapes, 1.0));
                }
                said
            }),
            ("the key sheet", KEYS.iter().map(|(_, what)| *what).collect::<Vec<_>>().join(" | ")),
        ] {
            assert!(!said.contains("  "), "{name} shows a run of spaces in the middle of a sentence: {said:?}");
        }
    }

    /// The crop overlay draws, and draws where the box is.
    ///
    /// The box is worked out by the application in image coordinates and
    /// handed over already mapped to the screen, so what this can check is the
    /// half that lives here: that the overlay is actually painted, and that
    /// moving the box moves what is painted. A layout that drew nothing — an
    /// `Area` behind the picture, a shade with no positive rectangle — would
    /// look exactly like a working one from the application's side.
    #[test]
    fn the_crop_overlay_is_drawn_where_the_box_is() {
        let mut interface = Interface::new(Appearance::default());
        let mut config = Config::default();
        let window = egui::vec2(900.0, 600.0);

        let quiet = layout_over(&mut interface, &mut config, &status(), window)
            .iter()
            .map(|primitive| match &primitive.primitive {
                egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                _ => 0,
            })
            .sum::<usize>();

        let cropping = layout_over(
            &mut interface,
            &mut config,
            &status_cropping(egui::Rect::from_min_max(egui::pos2(200.0, 150.0), egui::pos2(700.0, 450.0)), None),
            window,
        );
        let drawn: usize = cropping
            .iter()
            .map(|primitive| match &primitive.primitive {
                egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                _ => 0,
            })
            .sum();
        assert!(drawn > quiet, "the crop overlay drew nothing: {drawn} vertices against {quiet} without it");

        // Where it drew. The shade is four bands around the box, so the
        // painted area reaches the edges of the window; the box itself is
        // outlined, so there are vertices along its sides.
        let mut leftmost = f32::MAX;
        let mut rightmost = f32::MIN;
        for primitive in &cropping {
            if let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive {
                for vertex in &mesh.vertices {
                    leftmost = leftmost.min(vertex.pos.x);
                    rightmost = rightmost.max(vertex.pos.x);
                }
            }
        }
        assert!(leftmost <= 0.5, "the shade does not reach the left of the window: {leftmost}");
        assert!(rightmost >= window.x - 0.5, "the shade does not reach the right of the window: {rightmost}");
    }

    /// The bar says what the crop will cost, and says a different thing for
    /// each of the three cases.
    ///
    /// Read out of the shapes before they are tessellated, where the text is
    /// still text. The first version of this counted vertices, and two of the
    /// three cases happened to tessellate to exactly 984 — a measure that
    /// cannot tell "different words" from "words of the same length", and that
    /// would have passed a bar which said the same thing twice.
    #[test]
    fn the_crop_bar_says_which_crop_this_would_be() {
        let rect = egui::Rect::from_min_max(egui::pos2(200.0, 150.0), egui::pos2(700.0, 450.0));

        let exact = words_on_screen(&status_cropping(
            rect,
            Some(Lossless {
                snapped: (0, 0, 800, 600),
                exact: true,
            }),
        ));
        let snapping = words_on_screen(&status_cropping(
            rect,
            Some(Lossless {
                snapped: (16, 16, 768, 576),
                exact: false,
            }),
        ));
        let re_encoding = words_on_screen(&status_cropping(rect, None));

        // Each case says something, and says its own thing.
        for (name, said) in [("exact", &exact), ("snapping", &snapping), ("re-encoding", &re_encoding)] {
            assert!(
                said.contains("crop") || said.contains("copy") || said.contains("encod"),
                "the {name} case says nothing about the crop: {said:?}"
            );
        }
        assert_ne!(exact, snapping, "the bar cannot tell an exact crop from a snapped one");
        assert_ne!(snapping, re_encoding, "the bar cannot tell a snapped crop from a re-encoded one");
        assert_ne!(exact, re_encoding, "the bar cannot tell a lossless crop from a re-encoded one");

        // The snapped case names the size the edges would move to, which is
        // the whole reason that case exists rather than being folded into the
        // other two.
        assert!(
            snapping.contains("768") && snapping.contains("576"),
            "the bar does not say where the edges would move: {snapping:?}"
        );
    }

    /// A sixteen-bit source is told it will lose its extra precision.
    ///
    /// The save box names this loss on its own path, and a crop that stayed
    /// quiet about it would leave the "say what it costs" promise holding
    /// everywhere but here.
    #[test]
    fn the_crop_bar_says_when_the_extra_precision_goes() {
        let rect = egui::Rect::from_min_max(egui::pos2(200.0, 150.0), egui::pos2(700.0, 450.0));

        let eight = words_on_screen(&status_cropping(rect, None));
        let sixteen = words_on_screen(&Status {
            crop: Some(CropView {
                narrows: true,
                ..status_cropping(rect, None).crop.expect("a crop")
            }),
            ..status_cropping(rect, None)
        });

        assert!(!eight.contains("16 bits"), "an eight-bit picture was warned about precision it does not have");
        assert!(
            sixteen.contains("16 bits"),
            "a sixteen-bit picture was not told it loses its extra precision: {sixteen:?}"
        );
    }

    /// Every word the interface laid out this frame, in order.
    ///
    /// Taken from the shapes rather than from the tessellated mesh, where the
    /// text has already become triangles. This is what lets a test assert what
    /// the interface *says* rather than how much it drew.
    fn words_on_screen(status: &Status) -> String {
        let mut interface = Interface::new(Appearance::default());
        let mut config = Config::default();
        let mut said = String::new();

        // Two frames, as `layout_over` explains: the first measures the areas
        // and the second places them.
        for frame in 0..2 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
                events: Vec::new(),
                ..Default::default()
            };
            let (mut output, _, _) = interface.layout(raw, status, &mut config, Instant::now());
            output.textures_delta.clear();
            if frame == 1 {
                for shape in &output.shapes {
                    collect_text(&shape.shape, &mut said);
                }
            }
            drop(interface.context().tessellate(output.shapes, 1.0));
        }
        said
    }

    /// Walk a shape and append the text in it.
    fn collect_text(shape: &egui::Shape, into: &mut String) {
        match shape {
            egui::Shape::Text(text) => {
                into.push_str(text.galley.text());
                into.push(' ');
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text(shape, into);
                }
            }
            _ => {}
        }
    }

    /// Lay out one frame with no input, and say how much was drawn.
    fn layout_shapes(interface: &mut Interface, config: &mut Config) -> usize {
        layout_asking(interface, config).0
    }

    /// Lay out one frame with no input: what was drawn, and whether egui says
    /// it still owes a frame.
    fn layout_asking(interface: &mut Interface, config: &mut Config) -> (usize, bool) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
            events: Vec::new(),
            ..Default::default()
        };
        let (mut output, _, _) = interface.layout(raw, &status(), config, Instant::now());
        output.textures_delta.clear();
        let unfinished = output.viewport_output.values().any(|viewport| viewport.repaint_delay.is_zero());
        (output.shapes.len(), unfinished)
    }

    /// Every section of the dialog is reachable by clicking its name, and
    /// picking one leaves a frame owed.
    ///
    /// The list down the left is the only way between sections, so a section
    /// whose name does not select it is a section nobody can open. And the
    /// frame that carries the click is painted half-way: the list was drawn
    /// before the click landed and still lights the old name, while the new
    /// section's controls are already on the right. A live screenshot showed
    /// exactly that, stuck until the pointer moved; the frame that agrees with
    /// itself has to be asked for.
    #[test]
    fn every_section_can_be_reached_from_the_list() {
        for section in Section::ALL {
            let elsewhere = if section == Section::Tools { Section::Updates } else { Section::Tools };
            let mut settings = Settings::open(elsewhere);
            settings.press(section.name());
            assert_eq!(settings.interface.section, section, "{section:?} was not reached from the list");
            assert!(
                settings.interface.take_owed_frame(),
                "choosing {section:?} in the list did not ask for the frame that lights it, so the old name would stay lit until something else woke the loop"
            );
            let row = settings.look().control(section.name()).cloned().expect("the list is up");
            assert_eq!((row.role, row.on), (egui::Role::Tab, Some(true)), "{section:?} is not said to be the one shown");
        }
    }

    /// Choosing a section is a change worth drawing, or the click does
    /// nothing until something else wakes the loop.
    #[test]
    fn choosing_a_section_is_a_change() {
        let mut interface = Interface::new(Appearance::default());
        interface.toggle_settings();
        interface.changed(&status());

        interface.section = Section::Tools;
        assert!(interface.changed(&status()), "picking a section went unnoticed");
    }

    /// The dialog opening and closing is a change worth drawing.
    #[test]
    fn opening_the_settings_is_a_change() {
        let mut interface = Interface::new(Appearance::default());
        interface.changed(&status());
        interface.toggle_settings();
        assert!(interface.changed(&status()), "opening the settings went unnoticed");
        interface.close_settings();
        assert!(interface.changed(&status()), "closing the settings went unnoticed");
    }

    /// A file size is read by a person, not by a machine.
    #[test]
    fn a_file_size_is_written_the_way_it_is_read() {
        assert_eq!(file_size(0), "0 bytes");
        assert_eq!(file_size(512), "512 bytes");
        assert_eq!(file_size(2048), "2.0 kB");
        assert_eq!(file_size(3_500_000), "3.3 MB");
    }

    /// A hidden toolbar has no buttons to hit, whatever the pointer does.
    #[test]
    fn a_hidden_toolbar_cannot_be_pressed() {
        let mut interface = Interface::new(Appearance::default());
        // The pointer is at the top, but `follow_pointer` was never told, so
        // the toolbar is not laid out at all.
        let at = egui::pos2(20.0, TOOLBAR_HEIGHT / 2.0);
        press(&mut interface, at, false);
        assert_eq!(press(&mut interface, at, true), None, "a hidden toolbar answered a click");
    }

    /// The window the toolbar was found too narrow for: 1280 pixels at 150%,
    /// the laptop of the line, is 853 logical points across.
    const NARROW: f32 = 853.0;

    /// A control as a screen reader is told of it: what it is called, what it
    /// is, where it is and how it stands. It is also how a test finds one, now
    /// that what a button shows is a drawing.
    #[derive(Clone, Debug)]
    struct Told {
        name: String,
        role: egui::Role,
        rect: egui::Rect,
        enabled: bool,
        on: Option<bool>,
    }

    /// One frame: the controls in it, the words, and what it asked for.
    struct Seen {
        controls: Vec<Told>,
        texts: Vec<(String, egui::Rect)>,
        action: Option<Action>,
        request: Option<Request>,
        /// Whether a setting was changed.
        edited: bool,
        /// What the control that has the keyboard is called.
        focused: Option<String>,
        /// Whether egui wants another frame at once, as the viewer asks it.
        unfinished: bool,
    }

    impl Seen {
        fn control(&self, name: &str) -> Option<&Told> {
            use egui::Role::{Label, TextRun};
            self.controls.iter().find(|told| told.name == name && !matches!(told.role, Label | TextRun))
        }

        /// A button on the bar, if it is there.
        fn on_bar(&self, name: &str) -> Option<&Told> {
            self.control(name).filter(|told| told.rect.center().y < TOOLBAR_HEIGHT)
        }

        /// A line of whatever menu is open.
        fn in_menu(&self, name: &str) -> Option<&Told> {
            use egui::Role::{MenuItem, MenuItemCheckBox, MenuItemRadio};
            self.controls
                .iter()
                .find(|told| told.name == name && matches!(told.role, MenuItem | MenuItemCheckBox | MenuItemRadio))
        }

        /// Where the words are, if they are on screen.
        fn says(&self, words: &str) -> Option<egui::Rect> {
            self.texts.iter().find(|(text, _)| text.contains(words)).map(|(_, rect)| *rect)
        }
    }

    /// One frame `width` points across, with these events.
    fn frame_at(interface: &mut Interface, status: &Status, width: f32, events: Vec<egui::Event>) -> Seen {
        frame_with(interface, status, &mut Config::default(), egui::vec2(width, 600.0), events)
    }

    /// The same, over settings that are kept and in a window of any size.
    fn frame_with(interface: &mut Interface, status: &Status, config: &mut Config, size: egui::Vec2, events: Vec<egui::Event>) -> Seen {
        interface.context().enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let (mut output, action, edited) = interface.layout(raw, status, config, Instant::now());
        let unfinished = output.viewport_output.values().any(|viewport| viewport.repaint_delay.is_zero());
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_rects(&clipped.shape, &mut texts);
        }
        let update = output
            .platform_output
            .accesskit_update
            .take()
            .expect("the frame said nothing to a screen reader");
        let focused = update
            .nodes
            .iter()
            .find(|(id, _)| *id == update.focus)
            .and_then(|(_, node)| node.label().map(str::to_string));
        let controls = told(&update);
        drop(interface.context().tessellate(output.shapes, 1.0));
        Seen {
            controls,
            texts,
            action,
            request: interface.take_request(),
            edited,
            focused,
            unfinished,
        }
    }

    /// The middle of the control called `name`, by what a frame tells a
    /// screen reader.
    #[cfg(windows)]
    pub(crate) fn centre_of(update: &egui::accesskit::TreeUpdate, name: &str) -> Option<egui::Pos2> {
        told(update).iter().find(|told| told.name == name).map(|told| told.rect.center())
    }

    /// The controls of the tree a frame hands to a screen reader.
    ///
    /// In reading order: egui hands them over in none, and of two choices with
    /// one word on them a test means the first.
    fn told(update: &egui::accesskit::TreeUpdate) -> Vec<Told> {
        let mut told: Vec<Told> = update
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                let bounds = node.bounds()?;
                Some(Told {
                    name: node.label().or(node.value())?.to_string(),
                    role: node.role(),
                    rect: egui::Rect::from_min_max(egui::pos2(bounds.x0 as f32, bounds.y0 as f32), egui::pos2(bounds.x1 as f32, bounds.y1 as f32)),
                    enabled: !node.is_disabled(),
                    on: node.toggled().map(|toggled| toggled == egui::accesskit::Toggled::True),
                })
            })
            .collect();
        told.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()).then(a.rect.left().total_cmp(&b.rect.left())));
        told
    }

    fn collect_rects(shape: &egui::Shape, into: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => into.push((text.galley.text().to_string(), text.visual_bounding_rect())),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect_rects(shape, into)),
            _ => {}
        }
    }

    /// The window as it settles at `width`, with egui's pointer over the
    /// picture so that nothing on the bar is hovered.
    fn settled_at(interface: &mut Interface, status: &Status, width: f32) -> Seen {
        let away = vec![egui::Event::PointerMoved(egui::pos2(width / 2.0, 300.0))];
        let mut seen = frame_at(interface, status, width, away);
        // As many frames as egui asks for, which is how the viewer decides.
        for _ in 0..8 {
            if !seen.unfinished {
                break;
            }
            seen = frame_at(interface, status, width, Vec::new());
        }
        seen
    }

    fn button_event(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A click at `at`, with the pointer arriving a frame ahead of the press
    /// the way a hand does: egui answers a click on a widget it already has
    /// under the pointer.
    fn click_at(interface: &mut Interface, status: &Status, width: f32, at: egui::Pos2) -> Seen {
        frame_at(interface, status, width, vec![egui::Event::PointerMoved(at)]);
        let click = vec![egui::Event::PointerMoved(at), button_event(at, true), button_event(at, false)];
        frame_at(interface, status, width, click)
    }

    /// The bar's button for an action.
    fn tool_for(status: &Status, wanted: Action) -> Tool {
        toolbar_groups(status, false, false)
            .into_iter()
            .flat_map(|group| group.tools)
            .find(|tool| tool.asks == Asked::Action(wanted))
            .unwrap_or_else(|| panic!("the toolbar has no button for {wanted:?}"))
    }

    /// What every button of the bar says it does, and what it asks for: for
    /// the test that holds the key in the words against the key of the action.
    pub(crate) fn hints() -> Vec<(&'static str, Action)> {
        written(&status())
            .iter()
            .filter_map(|tool| match tool.asks {
                Asked::Action(action) => Some((tool.hint, action)),
                Asked::Request(_) => None,
            })
            .collect()
    }

    /// Every button the bar is written with.
    fn written(status: &Status) -> Vec<Tool> {
        toolbar_groups(status, false, false).into_iter().flat_map(|group| group.tools).collect()
    }

    /// An interface with its bar down.
    fn with_the_bar() -> Interface {
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        interface
    }

    /// How a button was reached.
    #[derive(Debug, PartialEq)]
    enum Reached {
        Bar,
        Menu,
    }

    /// Press the button for `wanted` the way a hand would at `width`: on the
    /// bar if it is there, through the menu if it is not.
    fn reach(status: &Status, width: f32, wanted: Action) -> Reached {
        let tool = tool_for(status, wanted);
        let mut interface = with_the_bar();
        let seen = settled_at(&mut interface, status, width);

        if let Some(button) = seen.on_bar(&tool.name()) {
            assert_eq!(
                click_at(&mut interface, status, width, button.rect.center()).action,
                Some(wanted),
                "{:?} is drawn on the bar, but pressing it did not ask for {wanted:?}",
                tool.label
            );
            return Reached::Bar;
        }

        let more = seen
            .on_bar(MORE)
            .unwrap_or_else(|| panic!("{:?} is not on the bar, and there is no menu to look for it in", tool.label));
        assert_eq!(
            click_at(&mut interface, status, width, more.rect.center()).action,
            None,
            "opening the menu asked for something"
        );
        assert!(interface.menu_open(), "pressing {MORE:?} did not open the menu");
        // Measured on the frame it opens, placed on the next.
        let seen = frame_at(&mut interface, status, width, Vec::new());
        let item = seen
            .in_menu(tool.label)
            .unwrap_or_else(|| panic!("{:?} is neither on the bar nor in its menu", tool.label));
        assert_eq!(
            click_at(&mut interface, status, width, item.rect.center()).action,
            Some(wanted),
            "{:?} is in the menu, but choosing it did not ask for {wanted:?}",
            tool.label
        );
        assert!(!interface.menu_open(), "the menu stayed open after {:?} was chosen from it", tool.label);
        Reached::Menu
    }

    /// Every action the toolbar offers must be reachable by pressing it — a
    /// button that lays out under another one, or off the end of the strip,
    /// is a feature nobody has. Measured on the narrow window the bar ran out
    /// of room on (v0.46), not on a comfortable one: at 900 points the old
    /// bar still fitted, and the test passed on a window nobody had.
    ///
    /// The actions are read from the bar's own list, so a button added to it
    /// is walked without anyone remembering to add it here.
    #[test]
    fn every_toolbar_action_is_reachable() {
        let status = status();
        let actions: Vec<Action> = written(&status)
            .iter()
            .map(|tool| match tool.asks {
                Asked::Action(action) => action,
                Asked::Request(request) => panic!("{request:?} is on the bar of one picture"),
            })
            .collect();
        for wanted in [Action::Slideshow, Action::Shuffle, Action::Display, Action::Print] {
            assert!(actions.contains(&wanted), "the toolbar has no button for {wanted:?}");
        }

        let mut on_the_bar = 0;
        let mut in_the_menu = 0;
        for wanted in actions {
            match reach(&status, NARROW, wanted) {
                Reached::Bar => on_the_bar += 1,
                Reached::Menu => in_the_menu += 1,
            }
        }
        // Both ways were walked, or this proves less than it says: a bar that
        // fitted would never open the menu, and one that put everything
        // behind it would never press a button on the bar.
        assert!(
            on_the_bar > 0 && in_the_menu > 0,
            "{on_the_bar} on the bar and {in_the_menu} in the menu at {NARROW} points"
        );
    }

    /// No button runs on under the mark and the name, however narrow the
    /// window — the defect the menu exists for: at 853 points the back button
    /// was already past the left edge. And the window's own controls are on
    /// the bar at every width, since they are where a lost person goes next.
    #[test]
    fn no_button_runs_under_the_name() {
        let mut status = status();
        status.path = Some(PathBuf::from("/photos/2026/iceland/falls-at-dawn.jpg"));
        let names: Vec<String> = written(&status).iter().map(Tool::name).chain([MORE.to_string()]).collect();
        let groups = toolbar_groups(&status, false, false);
        let pinned: Vec<String> = groups.last().expect("the window's controls").tools.iter().map(Tool::name).collect();
        for width in [360.0, 480.0, 640.0, NARROW, 1024.0, 1280.0, 1600.0] {
            let mut interface = with_the_bar();
            let seen = settled_at(&mut interface, &status, width);

            let (_, name) = seen
                .texts
                .iter()
                .find(|(text, rect)| text == "nitid" && rect.top() < TOOLBAR_HEIGHT)
                .unwrap_or_else(|| panic!("no name on the bar at {width} points"));
            assert!(name.left() >= 0.0, "at {width} points the name was pushed off the window, to {}", name.left());
            let buttons: Vec<&Told> = names.iter().filter_map(|name| seen.on_bar(name)).collect();
            let leftmost = buttons.iter().map(|told| told.rect.left()).fold(f32::INFINITY, f32::min);
            let rightmost = buttons.iter().map(|told| told.rect.right()).fold(0.0, f32::max);
            assert!(rightmost <= width, "at {width} points a button ends at {rightmost}, off the window");
            assert!(
                leftmost >= name.right(),
                "at {width} points a button starts at {leftmost}, under the name, which ends at {}",
                name.right()
            );
            // The trail gives way to the buttons rather than running on under
            // them, and on a wide window it is there to give way at all.
            let trail: Vec<&(String, egui::Rect)> = seen
                .texts
                .iter()
                .filter(|(text, rect)| (rect.center().y - name.center().y).abs() < name.height() && text.contains("falls-at-dawn"))
                .collect();
            for (text, rect) in &trail {
                assert!(
                    rect.right() <= leftmost,
                    "at {width} points the trail {text:?} ends at {}, under a button starting at {leftmost}",
                    rect.right()
                );
            }
            if width >= 1600.0 {
                assert!(!trail.is_empty(), "no trail at {width} points, where there is room for one");
            }
            for name in &pinned {
                assert!(seen.on_bar(name).is_some(), "at {width} points {name:?} left the bar");
            }
        }
    }

    /// However narrow the window, the trail is beside the name and clear of the
    /// buttons, or not there.
    #[test]
    fn the_trail_is_never_drawn_over_the_bar() {
        let mut status = status();
        status.path = Some(["Photos", "Kennedy birds", "white-ibis.jpg"].iter().collect());
        let mut interface = with_the_bar();
        let mut trails = 0;
        for width in (300..1700).step_by(20) {
            let width = width as f32;
            let seen = settled_at(&mut interface, &status, width);
            let words: Vec<_> = seen.texts.iter().filter(|(_, rect)| rect.bottom() < TOOLBAR_HEIGHT).collect();
            let Some((trail, at)) = words.iter().find(|(word, _)| word.contains("ibis") || word.contains('…')) else {
                continue;
            };
            trails += 1;
            for (word, rect) in words.iter().filter(|(word, _)| word != trail) {
                assert!(!at.shrink(0.5).intersects(*rect), "{trail:?} is drawn over {word:?} in a window {width} wide");
            }
            for told in seen
                .controls
                .iter()
                .filter(|told| told.role == egui::Role::Button && told.rect.bottom() < TOOLBAR_HEIGHT)
            {
                assert!(
                    !at.shrink(0.5).intersects(told.rect),
                    "{trail:?} is drawn over {:?} in a window {width} wide",
                    told.name
                );
            }
        }
        assert!(trails > 10, "the trail was hardly ever there: {trails}");
    }

    /// However narrow the window, no word along the bottom of it is drawn over
    /// another or past the window's edge: what does not fit is left out.
    #[test]
    fn nothing_along_the_bottom_is_drawn_over_anything_else() {
        let mut status = comparing(Layout::Side, Which::Current);
        status.name = "a-morning-over-the-ridge-0413.jpg".into();
        (status.locked, status.following, status.hdr) = (true, true, true);
        status.colour = Some("Display P3".into());
        let mut interface = Interface::new(Appearance::default());
        let mut shown = Vec::new();
        for width in (300..1500).step_by(60) {
            let width = width as f32;
            let seen = settled_at(&mut interface, &status, width);
            let bottom = 600.0 - STATUS_HEIGHT - STRIP_HEIGHT;
            let words: Vec<_> = seen.texts.iter().filter(|(_, rect)| rect.center().y > bottom).collect();
            for (index, (word, rect)) in words.iter().enumerate() {
                assert!(
                    rect.left() >= 0.0 && rect.right() <= width,
                    "{word:?} runs out of a window {width} wide: {rect}"
                );
                for (other, beside) in &words[index + 1..] {
                    let over = rect.shrink(0.5).intersect(beside.shrink(0.5));
                    assert!(!over.is_positive(), "{word:?} is drawn over {other:?} in a window {width} wide");
                }
            }
            let line = |word: &str| words.iter().any(|(said, rect)| rect.center().y > 600.0 - STATUS_HEIGHT && said.contains(word));
            assert!(
                line("0413.jpg") && line("%"),
                "a window {width} wide does not say what is open and how large: {words:?}"
            );
            shown.push(words.len());
        }
        assert!(shown.first() < shown.last(), "a wide window says no more than a narrow one: {shown:?}");
        assert!(shown.is_sorted(), "a wider window said less: {shown:?}");
    }

    /// The settings are never wider than the window: their own cross was past
    /// the edge of a narrow one.
    #[test]
    fn the_settings_fit_a_narrow_window() {
        for section in Section::ALL {
            let mut settings = Settings::open(section);
            for width in [400.0, 480.0, 560.0, 640.0, 900.0] {
                settings.size = egui::vec2(width, 420.0);
                settings.look();
                let seen = settings.look();
                assert!(seen.control("Close settings (Esc)").is_some(), "{} has no cross at {width}", section.name());
                // An empty field has a text with nothing in it, which is nowhere.
                for (word, rect) in seen.texts.iter().filter(|(word, _)| !word.is_empty()) {
                    assert!(
                        rect.left() >= 0.0 && rect.right() <= width,
                        "{}: {word:?} runs out of a window {width} wide: {rect}",
                        section.name()
                    );
                }
            }
        }
    }

    /// A window wide enough for everything shows everything, and no menu.
    #[test]
    fn a_wide_window_has_no_menu() {
        let status = status();
        for width in [1280.0, 1600.0] {
            let seen = settled_at(&mut with_the_bar(), &status, width);
            assert!(seen.on_bar(MORE).is_none(), "a menu at {width} points, where everything fits");
            for tool in written(&status) {
                assert!(seen.on_bar(&tool.name()).is_some(), "{:?} is not on a bar {width} wide", tool.label);
            }
        }
    }

    /// A button that is a drawing says what it is to somebody who cannot see
    /// it, whether it can be pressed, and whether what it stands for is on.
    #[test]
    fn a_screen_reader_is_told_what_every_button_is_and_how_it_stands() {
        let mut status = status();
        status.locked = true;
        let seen = settled_at(&mut with_the_bar(), &status, 1600.0);
        for tool in written(&status) {
            let told = seen.on_bar(&tool.name()).unwrap_or_else(|| panic!("{:?} is not told of", tool.label));
            assert_eq!(
                (told.role, told.enabled, told.on),
                (egui::Role::Button, tool.enabled, tool.on),
                "{:?}",
                tool.label
            );
        }
        let on = |name: &str| seen.on_bar(name).and_then(|told| told.on);
        assert_eq!(on("Hold the framing across a step (L)"), Some(true), "the lock that is on is not said to be");
        assert_eq!(on("Keep this one; again to take the mark off (P)"), Some(false));

        // With one picture there is nowhere to step, and that is said too.
        status.position = None;
        let seen = settled_at(&mut with_the_bar(), &status, 1600.0);
        assert!(!seen.on_bar("Next image (→)").expect("the step button").enabled);
        // The mark is the way home, and a picture on its own is not a name.
        assert_eq!(seen.on_bar("The pictures looked at lately (O)").map(|told| told.role), Some(egui::Role::Button));
    }

    /// Groups leave the bar whole and from the end, the menu takes their
    /// place, and the window's controls stay.
    #[test]
    fn groups_leave_whole_from_the_end_and_the_last_stays() {
        // Four groups and the window's controls, a separator of 2 points and a
        // menu button of 5.
        let widths = [10.0, 10.0, 30.0, 10.0, 8.0];
        let whole = 10.0 + 10.0 + 30.0 + 10.0 + 8.0 + 2.0 * 4.0;
        assert_eq!(groups_that_fit(&widths, 2.0, 5.0, whole), 4, "everything fits in exactly its own width");
        // A point short, and the last group gives way to the menu: the
        // controls, the menu and three groups with their separators make 71.
        assert_eq!(groups_that_fit(&widths, 2.0, 5.0, whole - 1.0), 3);
        // Room for the first two and the small fourth, but not the wide third:
        // the fourth goes too, or the bar would read out of its order.
        assert_eq!(groups_that_fit(&widths, 2.0, 5.0, 52.0), 2);
        // No room at all: everything but the controls is in the menu.
        assert_eq!(groups_that_fit(&widths, 2.0, 5.0, 0.0), 0);
        assert_eq!(groups_that_fit(&[], 2.0, 5.0, 100.0), 0, "an empty bar keeps nothing");
    }

    /// The bar does not move under the pointer whatever is switched on: a
    /// state is a colour, and never a longer word.
    #[test]
    fn the_bar_keeps_its_shape_whatever_is_on() {
        let places = |status: &Status| -> Vec<egui::Rect> {
            let seen = settled_at(&mut with_the_bar(), status, 1600.0);
            written(status)
                .iter()
                .map(|tool| seen.on_bar(&tool.name()).expect("a wide bar holds it").rect)
                .collect()
        };
        let plain = places(&status());
        for backdrop in ["checker", "black", "white"] {
            let changed = Status {
                backdrop: Some(backdrop),
                locked: true,
                mark: crate::cull::Mark::Keep,
                ..status()
            };
            assert_eq!(places(&changed), plain, "the bar moved when the backdrop became {backdrop}");
        }
    }

    /// The menu hangs from the bar, so the bar stays while the hand is down
    /// in it; `Esc` puts it away and says so, once.
    #[test]
    fn the_toolbar_stays_while_its_menu_is_open() {
        let status = status();
        let mut interface = with_the_bar();
        let more = settled_at(&mut interface, &status, NARROW).on_bar(MORE).expect("a menu at 853 points").rect;
        click_at(&mut interface, &status, NARROW, more.center());
        assert!(interface.menu_open(), "pressing {MORE:?} did not open the menu");

        // The hand goes down into the menu, well below where the bar hides.
        interface.follow_pointer(Some((more.center().x, 300.0)));
        assert!(interface.toolbar_shown, "reaching into the menu took the toolbar away, and the menu with it");

        // Closing it says it was open — which is what keeps the viewer from
        // taking that `Esc` as a request to quit — and only once, or the
        // viewer could never be quit with the key at all.
        assert!(interface.close_menu(), "Esc found no menu to close");
        assert!(!interface.menu_open());
        // And the bar goes at once, with the hand still where it was: found
        // live, where it stayed down over the picture until the pointer moved.
        assert!(!interface.toolbar_shown, "the toolbar stayed down after its menu was put away");
        assert!(!interface.close_menu(), "a menu that is gone still swallowed Esc");
    }

    /// An item chosen low in the menu lets the bar go at once, rather than
    /// leaving it down over the picture until the hand moves again.
    #[test]
    fn the_bar_goes_when_its_menu_closes_below_it() {
        let status = status();
        let mut interface = with_the_bar();
        let more = settled_at(&mut interface, &status, NARROW).on_bar(MORE).expect("a menu at 853 points").rect;
        click_at(&mut interface, &status, NARROW, more.center());
        let seen = frame_at(&mut interface, &status, NARROW, Vec::new());
        let print = seen.in_menu("Print").expect("printing is in the menu at 853 points").rect;
        assert!(print.center().y > TOOLBAR_REVEAL, "the item is not below the bar, so this proves nothing");

        interface.follow_pointer(Some((print.center().x, print.center().y)));
        assert!(interface.toolbar_shown, "the bar went while the hand was in its menu");
        interface.take_owed_frame();
        assert_eq!(click_at(&mut interface, &status, NARROW, print.center()).action, Some(Action::Print));
        assert!(!interface.toolbar_shown, "the bar stayed down over the picture after the menu closed");
        assert!(interface.take_owed_frame(), "the frame without the menu was not asked for");
    }

    /// The menu writes each button's key from the hint, the one place it is
    /// written.
    #[test]
    fn the_menu_reads_the_key_from_the_hint() {
        assert_eq!(key_of("A slideshow in a shuffled order; again to stop  (Shift+S)"), "Shift+S");
        assert_eq!(key_of("Print the picture  (Ctrl+P)"), "Ctrl+P");
        assert_eq!(key_of("Nothing to press"), "");
    }

    /// With one file open there is nowhere to step to, and the buttons that
    /// would say otherwise are dead. A button that looks live and does nothing
    /// is worse than no button.
    #[test]
    fn stepping_is_dead_when_there_is_only_one_image() {
        let mut alone = status();
        alone.position = None;

        // Find where the step buttons are while a folder is open...
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        let next = find_button(&mut interface, Action::Next);
        let previous = find_button(&mut interface, Action::Previous);

        // ...then press the same places with a single file open.
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        for at in [next, previous] {
            press_showing(&mut interface, at, false, &alone);
            assert_eq!(
                press_showing(&mut interface, at, true, &alone),
                None,
                "a step button answered with only one image open",
            );
        }

        // The rest of the strip is still live, or this would pass by drawing
        // no toolbar at all.
        let mut interface = Interface::new(Appearance::default());
        interface.follow_pointer(Some((400.0, 10.0)));
        let fit = find_button(&mut interface, Action::Fit);
        press_showing(&mut interface, fit, false, &alone);
        assert_eq!(
            press_showing(&mut interface, fit, true, &alone),
            Some(Action::Fit),
            "the whole toolbar went dead, not just the step buttons",
        );
    }

    #[test]
    fn the_key_sheet_lists_the_keys_that_exist() {
        // A cheap guard against the sheet and the handler drifting apart: the
        // characters the viewer answers must all appear.
        let listed: String = KEYS.iter().map(|(key, _)| *key).collect::<Vec<_>>().join(" ");
        for key in ["←", "→", "Home", "End", "Space", "F11", "Esc", "0", "1", "+", "-", "?"] {
            assert!(listed.contains(key), "the key sheet does not mention {key}");
        }
    }

    /// The toolbar reads in the order it is written: each group left to
    /// right as listed, and the groups themselves in their listed order.
    /// Written as a chain of calls into a right-to-left layout, every group
    /// came out backwards — "Marked · Reject · Keep" under a comment
    /// promising the order a hand meets them — and nothing noticed, because
    /// every button still worked.
    #[test]
    fn the_toolbar_reads_in_the_order_it_is_written() {
        let status = status();
        let seen = settled_at(&mut with_the_bar(), &status, 1400.0);
        let written = written(&status);
        assert!(written.len() >= 20, "only {} buttons were read from the list", written.len());
        for pair in written.windows(2) {
            let [first, second] = [&pair[0], &pair[1]].map(|tool| seen.on_bar(&tool.name()).expect("a wide bar holds it").rect);
            assert!(
                first.right() <= second.left(),
                "{:?} is written before {:?} but does not end before it starts",
                pair[0].label,
                pair[1].label
            );
        }
    }

    /// A press must not move the bar under the pointer. The separators were
    /// drawn only while no button to their left had been pressed, so in the
    /// frame of a click they vanished and every button shifted by their width.
    #[test]
    fn nothing_moves_on_the_frame_a_button_is_pressed() {
        let status = status();
        let mut interface = with_the_bar();
        let places = |seen: &Seen| -> Vec<egui::Rect> {
            written(&status)
                .iter()
                .map(|tool| seen.on_bar(&tool.name()).expect("a wide bar holds it").rect)
                .collect()
        };
        let before = places(&settled_at(&mut interface, &status, 1400.0));
        // The first button, so everything else is drawn after the press.
        let pressed = click_at(&mut interface, &status, 1400.0, before[0].center());
        assert_eq!(pressed.action, Some(Action::Previous), "the press did not land, so this proves nothing");
        assert_eq!(places(&pressed), before, "the frame carrying a press drew the bar elsewhere");
    }

    /// Open the menu of the picture at the middle of the window, as the right
    /// button does, and show it settled.
    fn picture_menu(interface: &mut Interface, status: &Status) -> Seen {
        interface.open_context_menu((100.0, 100.0));
        frame_at(interface, status, 900.0, Vec::new());
        frame_at(interface, status, 900.0, Vec::new())
    }

    /// Every line of the picture's menu asks for what it says, and puts the
    /// menu away.
    #[test]
    fn a_line_of_the_pictures_menu_does_what_it_says() {
        let status = status();
        for (line, action, request) in [
            ("Show in Explorer", None, Some(Request::ShowInExplorer)),
            ("Copy image", None, Some(Request::CopyPicture)),
            ("Copy as path", None, Some(Request::CopyPath)),
            ("Compare with next", Some(Action::Compare), None),
            ("Set as desktop picture", None, Some(Request::Wallpaper)),
            ("Delete", None, Some(Request::Delete)),
        ] {
            let mut interface = Interface::new(Appearance::default());
            let seen = picture_menu(&mut interface, &status);
            let place = seen.in_menu(line).unwrap_or_else(|| panic!("the menu has no {line:?}")).rect;
            let asked = click_at(&mut interface, &status, 900.0, place.center());
            assert_eq!((asked.action, asked.request), (action, request), "{line:?}");
            assert!(!interface.menu_open(), "the menu stayed after {line:?}");
        }
    }

    /// The two lines that open a menu of their own hold what they promise: the
    /// programs that are set, by name, and the orders.
    #[test]
    fn the_pictures_menu_opens_the_programs_and_the_orders() {
        let status = status();
        let mut interface = Interface::new(Appearance::default());
        for (line, inside, asked) in [
            ("Open with", "Choose a program…", Request::ChooseProgram),
            ("Sort order", "Size", Request::Sort(Order::by(SortKey::Size))),
        ] {
            let place = picture_menu(&mut interface, &status).in_menu(line).expect(line).rect;
            click_at(&mut interface, &status, 900.0, place.center());
            let seen = frame_at(&mut interface, &status, 900.0, Vec::new());
            let item = seen.in_menu(inside).unwrap_or_else(|| panic!("{line:?} did not open on {inside:?}")).rect;
            assert!(item.left() > place.left(), "the menu of {line:?} opened over the one it came from");
            assert_eq!(click_at(&mut interface, &status, 900.0, item.center()).request, Some(asked));
            assert!(!interface.menu_open(), "choosing {inside:?} left the menu up");
        }
    }

    /// A picture that is not a file has nothing to show in Explorer or to
    /// delete, and a picture alone in its folder nothing to sort or compare.
    /// The lines are there and dead, so the menu keeps its shape.
    #[test]
    fn the_pictures_menu_greys_what_cannot_be_done() {
        let live = |status: &Status, line: &str| {
            let seen = picture_menu(&mut Interface::new(Appearance::default()), status);
            seen.in_menu(line).unwrap_or_else(|| panic!("the menu has no {line:?}")).enabled
        };
        let pasted = Status {
            filed: false,
            position: None,
            order: None,
            ..status()
        };
        for line in ["Open with", "Show in Explorer", "Copy as path", "Delete", "Sort order", "Compare with next"] {
            assert!(live(&status(), line), "{line:?} is dead over a file in a folder");
            assert!(!live(&pasted, line), "{line:?} is live over a picture that was pasted");
        }
        assert!(live(&pasted, "Copy image"), "a pasted picture can still be copied");
    }

    /// The count opens the order, with the one in use ticked; choosing another
    /// asks for it the way round a person expects of it, and the box stays for
    /// the next thought.
    #[test]
    fn the_count_opens_the_order_of_the_pictures() {
        let mut status = status();
        let mut interface = Interface::new(Appearance::default());
        let count = settled_at(&mut interface, &status, 900.0)
            .control("3 of 12. Sort order (A)")
            .expect("the count")
            .rect;
        click_at(&mut interface, &status, 900.0, count.center());
        assert!(interface.menu_open(), "pressing the count opened nothing");
        let seen = frame_at(&mut interface, &status, 900.0, Vec::new());
        let ticked = |seen: &Seen| -> Vec<String> {
            seen.controls
                .iter()
                .filter(|told| told.role == egui::Role::MenuItemRadio && told.on == Some(true))
                .map(|told| told.name.clone())
                .collect()
        };
        assert_eq!(ticked(&seen), [Order::default().key.label()]);

        let line = seen.in_menu("Date modified").expect("the order by date").rect;
        let wanted = Order::by(SortKey::Modified);
        assert_eq!(click_at(&mut interface, &status, 900.0, line.center()).request, Some(Request::Sort(wanted)));
        assert!(interface.menu_open(), "the box went before the direction could be chosen");

        status.order = Some(wanted);
        let seen = frame_at(&mut interface, &status, 900.0, Vec::new());
        assert_eq!(ticked(&seen), ["Date modified"], "the box does not show the order that was chosen");
        let other = if wanted.descending { "Ascending" } else { "Descending" };
        let way = seen.control(other).expect("the other way round").rect;
        assert_eq!(
            click_at(&mut interface, &status, 900.0, way.center()).request,
            Some(Request::Sort(wanted.reversed()))
        );
        // A line that is taken already asks for nothing.
        let line = frame_at(&mut interface, &status, 900.0, Vec::new())
            .in_menu("Date modified")
            .expect("still up")
            .rect;
        assert_eq!(click_at(&mut interface, &status, 900.0, line.center()).request, None);
    }

    /// The pointer is the interface's over the bars and a menu, and the
    /// picture's elsewhere: the viewer asks before it takes a press or the
    /// wheel for the picture.
    #[test]
    fn a_press_on_the_bars_is_the_interfaces_and_on_the_picture_is_not() {
        let status = status();
        let mut interface = with_the_bar();
        let mut claimed = |at| {
            frame_at(&mut interface, &status, 900.0, vec![egui::Event::PointerMoved(at)]);
            frame_at(&mut interface, &status, 900.0, Vec::new());
            interface.context().egui_wants_pointer_input()
        };
        assert!(claimed(egui::pos2(300.0, 20.0)), "the toolbar let a press through to the picture");
        assert!(claimed(egui::pos2(300.0, 590.0)), "the status line let a press through to the picture");
        assert!(!claimed(egui::pos2(300.0, 300.0)), "a press on the picture was taken from it");
    }

    /// A status with a comparison up: two frames of a burst, the right one a
    /// stop darker.
    fn comparing(layout: Layout, showing: Which) -> Status {
        let mut status = status();
        status.name = "burst-0413.jpg".into();
        status.compared = Some(Compared {
            layout,
            panes: [
                egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(448.0, 476.0)),
                egui::Rect::from_min_size(egui::pos2(452.0, 40.0), egui::vec2(448.0, 476.0)),
            ],
            showing,
            pinned_name: "burst-0412.jpg".into(),
            pinned_mark: crate::cull::Mark::Keep,
            pinned_size: (4000, 3000),
            pinned_file_size: Some(3_500_000),
            arrangement: Arrangement::Auto,
            split: Split::Across,
            ratio: 0.5,
            table: Table {
                rows: vec![crate::compare::Row {
                    label: "Exposure",
                    pinned: "1/250 s".into(),
                    current: "1/500 s".into(),
                    note: Some("\u{2212}1 EV".into()),
                }],
                same: vec!["Camera", "ISO", "Size"],
            },
        });
        status
    }

    /// Side by side, both pictures are named and the pinned one says so; the
    /// line under them says what differs, by how much, and what is shared —
    /// but not twice what is beside the names already.
    #[test]
    fn a_comparison_names_both_pictures_and_what_tells_them_apart() {
        let status = comparing(Layout::Side, Which::Current);
        let seen = settled_at(&mut Interface::new(Appearance::default()), &status, 1400.0);
        for expected in [
            "left, pinned",
            "burst-0412.jpg",
            "4000×3000 · 3.3 MB",
            "right",
            "burst-0413.jpg",
            "side by side",
            "Exposure",
            "1/250 → 1/500 s",
            "\u{2212}1 EV",
            "same camera, iso",
            "auto: vertical - the pinned frame is larger this way",
            crate::cull::Mark::Keep.name(),
        ] {
            assert!(seen.says(expected).is_some(), "the comparison did not show {expected:?}: {:?}", seen.texts);
        }
        assert!(seen.says("same camera, iso, size").is_none(), "the size is said beside the names and again");
    }

    /// Nothing is said over the pictures: every word of a comparison is in the
    /// bars around them, whichever way they are split.
    #[test]
    fn a_comparison_says_nothing_over_the_pictures() {
        for split in [Split::Across, Split::Down] {
            let mut status = comparing(Layout::Side, Which::Current);
            let compared = status.compared.as_mut().expect("a comparison");
            compared.split = split;
            let pictures = compared.panes[0].union(compared.panes[1]);
            let mut interface = Interface::new(Appearance::default());
            interface.hold_toolbar(true);
            let (top, bottom) = interface.taken_by_comparison();
            assert_eq!(
                (pictures.top(), pictures.bottom()),
                (top, 600.0 - bottom),
                "the panes of the fixture are not where the viewer puts them"
            );
            for (text, place) in settled_at(&mut interface, &status, 900.0).texts {
                assert!(!place.intersects(pictures.shrink(1.0)), "{text:?} is over the pictures, at {place:?}");
            }
        }
    }

    /// A blink shows one picture at a time, and the letter that is lit follows
    /// it: two nearly identical frames can only be told apart by it.
    #[test]
    fn a_blink_lights_the_letter_of_the_picture_that_is_up() {
        let lit = |showing| {
            let status = comparing(Layout::Blink, showing);
            let mut interface = Interface::new(Appearance::default());
            settled_at(&mut interface, &status, 900.0);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
                ..Default::default()
            };
            let (mut output, _, _) = interface.layout(raw, &status, &mut Config::default(), Instant::now());
            output.textures_delta.clear();
            let accent = crate::theme::palette_of(interface.context()).accent_2;
            let letters: Vec<String> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.job.sections.iter().any(|section| section.format.color == accent) => {
                        Some(text.galley.text().to_string())
                    }
                    _ => None,
                })
                .filter(|text| ["A", "B"].contains(&text.as_str()))
                .collect();
            drop(interface.context().tessellate(output.shapes, 1.0));
            letters
        };
        assert_eq!(lit(Which::Pinned), ["A"]);
        assert_eq!(lit(Which::Current), ["B"]);

        let said = words_on_screen(&comparing(Layout::Blink, Which::Pinned));
        assert!(said.contains("blinking"), "the status line did not say it is blinking: {said}");
    }

    /// Side by side, the bar offers the ways to split, says which one is in
    /// use, and asks for another when it is pressed. One picture has no such
    /// question, and neither has a blink.
    #[test]
    fn the_bar_offers_the_ways_to_split() {
        let offered = [
            ("Split: vertical, side by side", Arrangement::Vertical),
            ("Split: horizontal, one above the other", Arrangement::Horizontal),
            ("Split: whichever way shows the pictures larger", Arrangement::Auto),
        ];
        let status = comparing(Layout::Side, Which::Current);
        for (name, arrangement) in offered {
            let mut interface = with_the_bar();
            let seen = settled_at(&mut interface, &status, 1600.0);
            let choice = seen.on_bar(name).unwrap_or_else(|| panic!("no {name:?} on the bar"));
            assert_eq!(
                (choice.role, choice.on),
                (egui::Role::RadioButton, Some(arrangement == Arrangement::Auto)),
                "{name:?}"
            );
            let asked = click_at(&mut interface, &status, 1600.0, choice.rect.center()).request;
            assert_eq!(asked, (arrangement != Arrangement::Auto).then_some(Request::Arrange(arrangement)), "{name:?}");
        }
        for other in [super::tests::status(), comparing(Layout::Blink, Which::Current)] {
            let seen = settled_at(&mut with_the_bar(), &other, 1600.0);
            assert!(seen.on_bar(offered[0].0).is_none(), "a split was offered where nothing is split");
        }
    }

    /// The line between the two is moved by hand, by the arrows, and put back
    /// by a double click; and never so near an edge that one of the pictures
    /// is gone.
    #[test]
    fn the_line_between_two_pictures_can_be_moved() {
        let mut status = comparing(Layout::Side, Which::Current);
        let mut interface = Interface::new(Appearance::default());
        let handle = settled_at(&mut interface, &status, 900.0).control("Move the divider").expect("a handle").rect;
        assert!((handle.center().x - 450.0).abs() < 1.0, "the handle is not on the line: {handle:?}");

        // Dragged a third of the way across, then past the edge.
        frame_at(&mut interface, &status, 900.0, vec![egui::Event::PointerMoved(handle.center())]);
        frame_at(&mut interface, &status, 900.0, vec![button_event(handle.center(), true)]);
        let mut drag = |x| frame_at(&mut interface, &status, 900.0, vec![egui::Event::PointerMoved(egui::pos2(x, 300.0))]).request;
        match drag(300.0) {
            Some(Request::Divide(ratio)) => assert!((ratio - 1.0 / 3.0).abs() < 0.01, "a third of the way across gave {ratio}"),
            other => panic!("dragging the handle asked for {other:?}"),
        }
        assert_eq!(drag(5.0), Some(Request::Divide(*DIVIDES.start())), "the line went off the edge");
        frame_at(&mut interface, &status, 900.0, vec![button_event(egui::pos2(5.0, 300.0), false)]);

        // By the arrows, once it has the keyboard.
        let tab = |interface: &mut Interface, status: &Status| {
            frame_at(interface, status, 900.0, vec![key_event(egui::Key::Tab)]);
            frame_at(interface, status, 900.0, Vec::new())
        };
        let mut held = false;
        for _ in 0..12 {
            let seen = tab(&mut interface, &status);
            if seen.focused.as_deref() == Some("Move the divider") {
                held = true;
                break;
            }
        }
        assert!(held, "the keyboard never reached the handle");
        match frame_at(&mut interface, &status, 900.0, vec![key_event(egui::Key::ArrowRight)]).request {
            Some(Request::Divide(ratio)) => assert!((ratio - 0.52).abs() < 0.001, "one press moved the line to {ratio}"),
            other => panic!("an arrow on the handle asked for {other:?}"),
        }

        // And back to the middle.
        status.compared.as_mut().expect("a comparison").ratio = 0.3;
        frame_at(&mut interface, &status, 900.0, vec![egui::Event::PointerMoved(handle.center())]);
        let twice = [true, false, true, false].map(|pressed| button_event(handle.center(), pressed)).to_vec();
        assert_eq!(frame_at(&mut interface, &status, 900.0, twice).request, Some(Request::Divide(0.5)));
    }

    fn key_event(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A flip of the blink has to reach the screen, and a still comparison
    /// must not ask for frames.
    #[test]
    fn a_blink_flipping_is_a_change_and_a_still_comparison_is_not() {
        let mut interface = Interface::new(Appearance::default());
        assert!(interface.changed(&comparing(Layout::Blink, Which::Current)));
        assert!(
            !interface.changed(&comparing(Layout::Blink, Which::Current)),
            "an unchanged comparison asked for a frame"
        );
        assert!(interface.changed(&comparing(Layout::Blink, Which::Pinned)), "the flip was not seen");
    }

    /// What a person types into the interval box is read the way they would
    /// say it.
    #[test]
    fn an_interval_is_read_the_way_it_is_written() {
        assert_eq!(seconds_from("45"), Some(45.0));
        assert_eq!(seconds_from("45 s"), Some(45.0));
        assert_eq!(seconds_from("45s"), Some(45.0));
        assert_eq!(seconds_from("2 min"), Some(120.0));
        assert_eq!(seconds_from("1 min 30 s"), Some(90.0));
        assert_eq!(seconds_from("soon"), None);
        assert_eq!(seconds_from(""), None);
        // What the slider writes, it reads back.
        for seconds in crate::slideshow::INTERVALS {
            assert_eq!(seconds_from(&crate::slideshow::interval_text(seconds)), Some(f64::from(seconds)));
        }
    }

    /// A show and the other display are said in the status line, and each
    /// change to them is a change worth drawing.
    #[test]
    fn a_slideshow_and_the_other_display_are_noticed() {
        let mut interface = Interface::new(Appearance::default());
        let mut showing = status();
        interface.changed(&showing);

        showing.slideshow = Some(Showing {
            shuffled: false,
            paused: false,
            interval: 5,
        });
        assert!(interface.changed(&showing), "a show starting went unnoticed");
        showing.slideshow = Some(Showing {
            shuffled: false,
            paused: true,
            interval: 5,
        });
        assert!(interface.changed(&showing), "a pause went unnoticed");
        showing.slideshow = Some(Showing {
            shuffled: false,
            paused: true,
            interval: 7,
        });
        assert!(interface.changed(&showing), "a new pace went unnoticed");
        showing.presenting = true;
        assert!(interface.changed(&showing), "the other display went unnoticed");

        let words = words_on_screen(&showing);
        assert!(words.contains("slideshow paused"), "the status line did not say the show is paused: {words}");
        assert!(
            words.contains("on the other display"),
            "the status line did not say where else the picture is: {words}"
        );
    }

    /// A start screen of `count` folders, the first two with their pictures
    /// made and the rest still waiting.
    pub(crate) fn start_screen(count: usize) -> Status {
        let tiles = (0..count)
            .map(|index| Tile {
                path: PathBuf::from(format!("/pictures/folder{index}/picture{index}.jpg")),
                folder: format!("folder{index}"),
                name: format!("picture{index}.jpg"),
                ago: "2 h ago".into(),
                picture: (index < 2).then(|| {
                    Arc::new(Thumbnail {
                        width: 8,
                        height: 6,
                        pixels: vec![100; 8 * 6 * 3],
                    })
                }),
                waiting: index >= 2,
            })
            .collect();
        Status {
            recent: Some(Recents {
                tiles,
                selected: 0,
                version: 1,
                hotkey: Some("Win+Alt+N".into()),
            }),
            ..status()
        }
    }

    /// Lay out the start screen with the pointer at `at`, clicking or not, and
    /// say what it asked for.
    fn on_start(interface: &mut Interface, status: &Status, at: egui::Pos2, click: bool) -> Option<RecentAction> {
        // A move first, so the widget under the pointer is known to the frame
        // the click lands in — the way a hand reaches before it presses.
        press_showing(interface, at, false, status);
        press_showing(interface, at, click, status);
        interface.take_recent()
    }

    /// Where the first tile begins, found by walking down its middle rather
    /// than assuming the height of the heading: egui decides that.
    fn first_tile_top(interface: &mut Interface, status: &Status) -> f32 {
        let x = 28.0 + TILE_WIDTH / 2.0;
        for y in 0..600 {
            let at = egui::pos2(x, y as f32);
            if on_start(interface, status, at, true).is_some() {
                return y as f32;
            }
        }
        panic!("no tile on the start screen answered a click");
    }

    /// The screen's whole purpose: a click on a tile goes back to the picture
    /// it shows, and a click on another tile to that one.
    #[test]
    fn a_click_on_a_tile_opens_its_picture() {
        let mut interface = Interface::new(Appearance::default());
        let status = start_screen(5);
        let top = first_tile_top(&mut interface, &status);
        let middle = top + TILE_PICTURE / 2.0;

        let first = egui::pos2(28.0 + TILE_WIDTH / 2.0, middle);
        assert_eq!(on_start(&mut interface, &status, first, false), None, "hovering a tile acted on it");
        assert_eq!(
            on_start(&mut interface, &status, first, true),
            Some(RecentAction::Open(PathBuf::from("/pictures/folder0/picture0.jpg")))
        );

        let second = egui::pos2(28.0 + TILE_WIDTH + TILE_GAP + TILE_WIDTH / 2.0, middle);
        assert_eq!(
            on_start(&mut interface, &status, second, true),
            Some(RecentAction::Open(PathBuf::from("/pictures/folder1/picture1.jpg"))),
            "the second tile opened something else"
        );

        // The gap between them is not a tile.
        let gap = egui::pos2(28.0 + TILE_WIDTH + TILE_GAP / 2.0, middle);
        assert_eq!(on_start(&mut interface, &status, gap, true), None, "the gap between two tiles opened one");
    }

    /// The cross takes the folder off the list, and only that: a click on it
    /// must not also open the picture under it.
    #[test]
    fn the_cross_forgets_the_folder_rather_than_opening_it() {
        let mut interface = Interface::new(Appearance::default());
        let status = start_screen(3);
        let top = first_tile_top(&mut interface, &status);
        let cross = egui::pos2(28.0 + TILE_WIDTH - TILE_PADDING - 15.0, top + TILE_PADDING + 15.0);

        assert_eq!(
            on_start(&mut interface, &status, cross, true),
            Some(RecentAction::Forget(PathBuf::from("/pictures/folder0/picture0.jpg")))
        );
    }

    /// The rows follow the window: a narrow one holds fewer tiles, and the
    /// arrow keys move by what is actually in a row.
    #[test]
    fn a_row_holds_what_the_window_has_room_for() {
        let mut interface = Interface::new(Appearance::default());
        let status = start_screen(8);
        press_showing(&mut interface, egui::pos2(1.0, 1.0), false, &status);
        // 900 points, less the margins: three tiles of 220 with their gaps.
        assert_eq!(interface.recent_columns(), 3);
    }

    /// With nothing remembered, the screen says what to do rather than
    /// showing an empty grid, and the way to a picture is still there.
    #[test]
    fn an_empty_list_still_offers_a_way_to_a_picture() {
        let mut interface = Interface::new(Appearance::default());
        let status = start_screen(0);
        let mut found = None;
        'search: for y in 0..90 {
            for x in (600..900).step_by(4) {
                if let Some(asked) = on_start(&mut interface, &status, egui::pos2(x as f32, y as f32), true) {
                    found = Some(asked);
                    break 'search;
                }
            }
        }
        assert_eq!(found, Some(RecentAction::Browse), "the open button could not be found or pressed");
    }

    /// A tile's picture fills its well in its own shape: a portrait is not
    /// stretched to the well's landscape.
    #[test]
    fn a_tile_picture_keeps_its_shape() {
        let well = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 150.0));
        let portrait = contained(well, (300.0, 600.0));
        assert!(
            (portrait.height() - 150.0).abs() < 0.01 && (portrait.width() - 75.0).abs() < 0.01,
            "{portrait:?}"
        );
        assert!((portrait.center() - well.center()).length() < 0.01, "not centred: {portrait:?}");
        let wide = contained(well, (1600.0, 400.0));
        assert!((wide.width() - 200.0).abs() < 0.01 && (wide.height() - 50.0).abs() < 0.01, "{wide:?}");
        assert_eq!(contained(well, (0.0, 10.0)), well);
    }

    /// The key sheet's hotkey row is the default the list is written with;
    /// the sheet swaps in the key in use, which it can only do if the row
    /// it looks for is there to find.
    #[test]
    fn the_hotkey_row_is_the_default_combination() {
        assert_eq!(crate::hotkey::Hotkey::default().to_string(), HOTKEY_ROW);
        assert!(KEYS.iter().any(|(key, _)| *key == HOTKEY_ROW), "the key sheet has no row for the hotkey");
    }
}
