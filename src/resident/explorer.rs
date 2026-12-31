//! What Explorer has selected, in the window in front.
//!
//! Explorer answers this through the shell's own automation: every folder
//! window it has open is listed by `ShellWindows`, and each one hands out its
//! view of files (`IFolderView`), which knows the selection as shell items.
//! The desktop is a folder view of the same kind, found the same way. No
//! window is read from the outside — no list-view messages into another
//! process, no guessing from the screen.
//!
//! And Explorer is what starts the viewer for a look. The window in front is
//! the only one Windows lets come forward on its own say, and a program it
//! starts inherits that right — which is how a double-click's viewer gets in
//! front, and how it hands the right on to a window already open (ADR 0016).
//! A program started by the resident, which is never in front, would open
//! behind Explorer with its taskbar button flashing; measured, on a machine
//! whose foreground lock never times out, even the press-of-Alt trick winit
//! keeps for this cannot get past it. So the resident asks the window in front
//! to start the viewer, through the shell object behind its view
//! (`IShellDispatch2::ShellExecute`), and Explorer starts it as its own.
//!
//! The question is asked only when the keyboard is in the view of files
//! itself. A space typed while renaming a file, in the address bar or in the
//! search box is a space in a name, and Explorer's tree of folders on the left
//! is not a selection of pictures.
//!
//! Windows 11 draws the view in one of two ways: a folder by the old list,
//! whose boxes for typing are windows with a class of their own, and Home and
//! Gallery by XAML in a single window, where a box for typing is told from a
//! file only by asking UI Automation what has the keyboard.
//!
//! Those two pages also do something of their own with the space bar: it
//! selects the file under the keyboard, or takes it out of the selection. By
//! the time the page is asked, the picture just pressed on may be the one no
//! longer selected - so it is asked for the file under the keyboard as well.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_HasKeyboardFocusPropertyId,
    UIA_ListItemControlTypeId, UIA_NamePropertyId, UIA_PositionInSetPropertyId, UIA_SizeOfSetPropertyId,
};
use windows::Win32::UI::Shell::{
    _SVGIO, CSIDL_DESKTOP, IFolderView, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellItem, IShellItemArray, IShellView, IShellWindows,
    IWebBrowserApp, SID_STopLevelBrowser, SIGDN, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, SVGIO_ALLVIEW, SVGIO_BACKGROUND, SVGIO_FLAG_VIEWORDER,
    SVGIO_SELECTION, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GA_PARENT, GUITHREADINFO, GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
};
use windows::core::{BSTR, Interface, w};

/// Which of Explorer's windows is in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Front {
    /// A folder window.
    Folder,
    /// The desktop, whose icons are a folder view too.
    Desktop,
}

/// Tell Explorer's windows from everyone else's by their class.
///
/// `CabinetWClass` is a folder window. The desktop is `Progman`, or one of the
/// `WorkerW` windows Windows puts in front of it while the wallpaper changes
/// or after `Win+D` — a desktop clicked on can be either.
pub fn front_of(class: &str) -> Option<Front> {
    match class {
        "CabinetWClass" => Some(Front::Folder),
        "Progman" | "WorkerW" => Some(Front::Desktop),
        _ => None,
    }
}

/// Where in Explorer's window the keyboard is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In the list of files.
    Files,
    /// In a page of files XAML draws, whose boxes for typing are not windows
    /// and have to be asked about.
    Page,
    /// Anywhere else.
    Elsewhere,
}

/// Where the keyboard is, from the class of the window that has it outwards.
///
/// The files themselves are drawn by a `DirectUIHWND` in a folder window and
/// a `SysListView32` on the desktop, and both sit inside the shell's view
/// window, `SHELLDLL_DefView`. A rename is an `Edit` on top of them; the tree
/// of folders is a `SysTreeView32` outside the view; the address bar and the
/// search box are neither — so the focused window has to be the list *and*
/// be inside the view.
///
/// Home and Gallery are drawn by XAML in an `InputSiteWindowClass`, inside the
/// view like any other list. The toolbar and the address bar of Windows 11 are XAML in a
/// window of the same class, outside it.
pub fn place_of(chain: &[String]) -> Place {
    let in_view = chain.iter().skip(1).any(|class| class == "SHELLDLL_DefView");
    match chain.first().map(String::as_str) {
        Some("DirectUIHWND" | "SysListView32") if in_view => Place::Files,
        Some("InputSiteWindowClass") if in_view => Place::Page,
        _ => Place::Elsewhere,
    }
}

/// Why a press of the space bar found nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Miss {
    /// Another program is in front, and the space bar is its own.
    NotExplorer,
    /// The window the key was pressed in front of is not in front any more.
    Moved,
    /// The keyboard is in Explorer but not in the files: the classes of the
    /// windows it is in, innermost first.
    Elsewhere(Vec<String>),
    /// The keyboard is in a box for typing among the files.
    Typing,
    /// Explorer would not hand out the view in front.
    NoView,
    /// No file on disk is selected.
    Nothing,
}

/// What is selected in Explorer's window in front, and the view it is
/// selected in — which is how that window is asked to start the viewer.
pub struct Selection {
    pub paths: Vec<PathBuf>,
    view: IShellView,
}

/// The files selected in `front`, the window that was in front when the space
/// bar went down.
///
/// Asked of that window and no other. The press that ends a look is heard here
/// as well, and by the time this looks the viewer may have gone and left
/// Explorer in front, its file still selected: the look would come straight
/// back.
///
/// Nothing selected is a file on disk in a library, a zip, "This PC". The
/// order is the view's.
pub fn selected_in(front: HWND) -> Result<Selection, Miss> {
    let kind = front_of(&class_of(front)).ok_or(Miss::NotExplorer)?;
    if unsafe { GetForegroundWindow() } != front {
        return Err(Miss::Moved);
    }
    let focus = focus_in(front);
    let chain = chain_from(focus);
    let page = match place_of(&chain) {
        Place::Files => None,
        Place::Page => Some(focus),
        Place::Elsewhere => return Err(Miss::Elsewhere(chain)),
    };
    let view = match kind {
        Front::Folder => folder_view(front),
        Front::Desktop => desktop_view(),
    }
    .ok_or(Miss::NoView)?;
    let files = files_of(&view).ok_or(Miss::NoView)?;
    let paths = match page {
        None => selection(&files),
        Some(page) => match under_the_keyboard(page, &files) {
            Under::Typing => return Err(Miss::Typing),
            Under::File(file) => with_first(file, selection(&files)),
            Under::Unknown => selection(&files),
        },
    };
    if paths.is_empty() {
        return Err(Miss::Nothing);
    }
    Ok(Selection { paths, view })
}

/// What has the keyboard in a page XAML draws.
#[derive(Debug, PartialEq, Eq)]
enum Under {
    /// A box for typing.
    Typing,
    /// This file.
    File(PathBuf),
    /// Something else, or a file that could not be told from another. What is
    /// selected still answers.
    Unknown,
}

/// Ask UI Automation what has the keyboard in `page`, and `files` which file
/// that is.
///
/// Nothing in a row says which file it is but its name, and Home, which gathers
/// files from every folder, may well show two of one name. The row is matched
/// by its place: Gallery numbers its rows; Home does not, and there the rows of
/// that name are counted instead.
fn under_the_keyboard(page: HWND, files: &IFolderView) -> Under {
    let asked = || -> windows::core::Result<Under> {
        unsafe {
            let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let root = automation.ElementFromHandle(page)?;
            let focused = automation.CreatePropertyCondition(UIA_HasKeyboardFocusPropertyId, &VARIANT::from(true))?;
            let row = root.FindFirst(TreeScope_Descendants, &focused)?;
            let kind = row.CurrentControlType()?;
            if kind == UIA_EditControlTypeId {
                return Ok(Under::Typing);
            }
            if kind != UIA_ListItemControlTypeId {
                return Ok(Under::Unknown);
            }
            let name = row.CurrentName()?;
            let items: IShellItemArray = files.Items(_SVGIO(SVGIO_ALLVIEW.0 | SVGIO_FLAG_VIEWORDER.0))?;
            let count = items.GetCount()?;

            let number = |property| -> Option<u32> { u32::try_from(i32::try_from(&row.GetCurrentPropertyValue(property).ok()?).ok()?).ok() };
            if let (Some(place), Some(of)) = (number(UIA_PositionInSetPropertyId), number(UIA_SizeOfSetPropertyId))
                && of == count
                && (1..=count).contains(&place)
            {
                let item = items.GetItemAt(place - 1)?;
                if text_of(&item, SIGDN_NORMALDISPLAY).is_some_and(|there| name == there) {
                    return Ok(text_of(&item, SIGDN_FILESYSPATH).map_or(Under::Unknown, |path| Under::File(path.into())));
                }
            }
            if count > MOST_COUNTED {
                return Ok(Under::Unknown);
            }

            let same_name = automation.CreateAndCondition(
                &automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ListItemControlTypeId.0))?,
                &automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name.clone()))?,
            )?;
            let rows = root.FindAll(TreeScope_Descendants, &same_name)?;
            let rows = (0..rows.Length()?).map(|at| rows.GetElement(at)).collect::<windows::core::Result<Vec<_>>>()?;
            let at = rows
                .iter()
                .position(|other| automation.CompareElements(&row, other).is_ok_and(|same| same.as_bool()));
            let named: Vec<IShellItem> = (0..count)
                .filter_map(|at| items.GetItemAt(at).ok())
                .filter(|item| text_of(item, SIGDN_NORMALDISPLAY).is_some_and(|there| name == there))
                .collect();
            Ok(which_of(at, rows.len(), named.len())
                .and_then(|at| text_of(&named[at], SIGDN_FILESYSPATH))
                .map_or(Under::Unknown, |path| Under::File(path.into())))
        }
    };
    asked().unwrap_or(Under::Unknown)
}

/// The most files whose names are read to find one. Each is a question to
/// Explorer; Home shows a few dozen.
const MOST_COUNTED: u32 = 500;

/// Which of `files` files of one name a row is: the `at`th of the `rows` rows
/// with that name. A page that has not drawn all its rows cannot say, unless
/// there is only one file it can be.
fn which_of(at: Option<usize>, rows: usize, files: usize) -> Option<usize> {
    if files == 1 {
        return Some(0);
    }
    at.filter(|_| rows == files)
}

/// The file under the keyboard, then whatever else is selected.
///
/// It goes first whether or not it is still among the selected ones, so that
/// the answer does not depend on whether the page has heard the space bar yet.
fn with_first(file: PathBuf, selected: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut paths = vec![file];
    for path in selected {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

impl Selection {
    /// Have the Explorer that owns this view start `exe` with `arguments`,
    /// as a double-click in it would.
    pub fn start(&self, exe: &Path, arguments: &str) -> Result<()> {
        start_from(&self.view, exe, arguments, SW_SHOWNORMAL.0)
    }
}

/// Have the Explorer that is the desktop start a program nobody is waiting to
/// see. Called on a thread that has not entered COM.
pub fn start_from_the_desktop(exe: &Path, arguments: &str) -> Result<()> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().context("entering COM")?;
    let started = desktop_view()
        .context("there is no desktop to start it from")
        .and_then(|view| start_from(&view, exe, arguments, SW_SHOWNORMAL.0));
    unsafe { CoUninitialize() };
    started
}

/// Have the Explorer behind `view` start a program, shown as `show` says.
fn start_from(view: &IShellView, exe: &Path, arguments: &str, show: i32) -> Result<()> {
    // Asked for as a dispatch object and only then for the dual interface:
    // asked for the dual interface directly, the view answers that it has
    // none (measured, `E_NOINTERFACE`).
    let background: IShellFolderViewDual = unsafe { view.GetItemObject::<windows::Win32::System::Com::IDispatch>(SVGIO_BACKGROUND) }
        .context("asking the view for its folder")?
        .cast()
        .context("the view's folder is not a shell folder view")?;
    let shell: IShellDispatch2 = unsafe { background.Application() }
        .context("asking the view for its shell")?
        .cast()
        .context("the view's shell cannot start programs")?;
    unsafe {
        shell.ShellExecute(
            &BSTR::from(exe.as_os_str().to_string_lossy().as_ref()),
            &VARIANT::from(BSTR::from(arguments)),
            &VARIANT::default(),
            &VARIANT::from(BSTR::from("open")),
            &VARIANT::from(show),
        )
    }
    .with_context(|| format!("asking Explorer to start {}", exe.display()))
}

/// A window's class name.
fn class_of(window: HWND) -> String {
    let mut name = [0u16; 128];
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

/// The window with the keyboard in `front`'s thread, which may be none.
fn focus_in(front: HWND) -> HWND {
    let thread = unsafe { GetWindowThreadProcessId(front, None) };
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    match unsafe { GetGUIThreadInfo(thread, &mut info) } {
        Ok(()) => info.hwndFocus,
        Err(_) => HWND::default(),
    }
}

/// The classes from `window` out to the top, its own first.
fn chain_from(mut window: HWND) -> Vec<String> {
    let mut chain = Vec::new();
    // Bounded: a chain of windows is a handful deep, and a loop that trusted
    // another process's window tree to end would be a loop that might not.
    for _ in 0..32 {
        if window.is_invalid() {
            break;
        }
        chain.push(class_of(window));
        window = unsafe { GetAncestor(window, GA_PARENT) };
    }
    chain
}

/// The view of files of the folder window `front`, in the tab that is
/// showing.
///
/// Windows 11 puts several tabs in one folder window, and `ShellWindows` lists
/// each tab on its own with the same window. The tab showing is the first
/// `ShellTabWindowClass` child, the one on top; its browser is the one whose
/// window is that tab.
fn folder_view(front: HWND) -> Option<IShellView> {
    let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
    let tab = unsafe { FindWindowExW(Some(front), None, w!("ShellTabWindowClass"), None) }.ok();
    let count = unsafe { windows.Count() }.ok()?;
    for index in 0..count {
        let Ok(item) = (unsafe { windows.Item(&VARIANT::from(index)) }) else {
            continue;
        };
        let Ok(app) = item.cast::<IWebBrowserApp>() else {
            continue;
        };
        if unsafe { app.HWND() }.ok().map(|handle| handle.0) != Some(front.0 as isize) {
            continue;
        }
        let Some(browser) = browser_of(&app) else {
            continue;
        };
        if let Some(tab) = tab
            && unsafe { browser.GetWindow() }.ok() != Some(tab)
        {
            continue;
        }
        return view_of(&browser);
    }
    None
}

/// The desktop's view of files.
fn desktop_view() -> Option<IShellView> {
    let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
    let location = VARIANT::from(CSIDL_DESKTOP as i32);
    let root = VARIANT::default();
    let mut handle = 0i32;
    let dispatch = unsafe { windows.FindWindowSW(&location, &root, SWC_DESKTOP, &mut handle, SWFO_NEEDDISPATCH) }.ok()?;
    view_of(&browser_of(&dispatch)?)
}

/// The browser behind one of `ShellWindows`' entries.
fn browser_of(entry: &impl Interface) -> Option<IShellBrowser> {
    let provider: IServiceProvider = entry.cast().ok()?;
    unsafe { provider.QueryService(&SID_STopLevelBrowser) }.ok()
}

fn view_of(browser: &IShellBrowser) -> Option<IShellView> {
    unsafe { browser.QueryActiveShellView() }.ok()
}

/// The view as a list of files, which is what knows the selection.
fn files_of(view: &IShellView) -> Option<IFolderView> {
    view.cast().ok()
}

/// The selection, as the paths of the files behind it.
///
/// An item with no path on disk — a shortcut into a library, a file inside a
/// zip — is left out rather than refused with the rest.
fn selection(view: &IFolderView) -> Vec<PathBuf> {
    let Ok(items) = (unsafe { view.Items::<IShellItemArray>(SVGIO_SELECTION) }) else {
        return Vec::new();
    };
    let count = unsafe { items.GetCount() }.unwrap_or(0);
    (0..count)
        .filter_map(|index| {
            let item = unsafe { items.GetItemAt(index) }.ok()?;
            text_of(&item, SIGDN_FILESYSPATH).map(PathBuf::from)
        })
        .collect()
}

/// One of an item's names.
fn text_of(item: &IShellItem, which: SIGDN) -> Option<String> {
    let name = unsafe { item.GetDisplayName(which) }.ok()?;
    let text = unsafe { name.to_string() }.ok();
    // The shell allocated the name; the caller frees it.
    unsafe { CoTaskMemFree(Some(name.0 as *const _)) };
    text
}

/// The folder window showing `file`, its view, and where `file` is in it:
/// for the live test, which opens one and cannot rely on it being in front.
#[cfg(test)]
fn window_showing(file: &std::path::Path) -> Option<(IShellView, IWebBrowserApp, i32)> {
    use windows::Win32::UI::Shell::{SVGIO_ALLVIEW, SVGIO_FLAG_VIEWORDER};

    let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
    let count = unsafe { windows.Count() }.ok()?;
    for index in 0..count {
        let Ok(item) = (unsafe { windows.Item(&VARIANT::from(index)) }) else {
            continue;
        };
        let Some(shell_view) = browser_of(&item).as_ref().and_then(view_of) else {
            continue;
        };
        let Some(view) = files_of(&shell_view) else {
            continue;
        };
        // In the view's own order, so a position here is a position to
        // select by.
        let Ok(items) = (unsafe { view.Items::<IShellItemArray>(SVGIO_ALLVIEW | SVGIO_FLAG_VIEWORDER) }) else {
            continue;
        };
        let at = (0..unsafe { items.GetCount() }.unwrap_or(0)).find(|&at| {
            let Ok(shell_item) = (unsafe { items.GetItemAt(at) }) else {
                return false;
            };
            let Ok(name) = (unsafe { shell_item.GetDisplayName(SIGDN_FILESYSPATH) }) else {
                return false;
            };
            let path = unsafe { name.to_string() }.ok();
            unsafe { CoTaskMemFree(Some(name.0 as *const _)) };
            path.as_deref().map(std::path::Path::new) == Some(file)
        });
        if let (Some(at), Ok(app)) = (at, item.cast::<IWebBrowserApp>()) {
            return Some((shell_view, app, at as i32));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(classes: &[&str]) -> Vec<String> {
        classes.iter().map(|class| class.to_string()).collect()
    }

    /// The two places files are selected: Explorer's list and the desktop's.
    #[test]
    fn the_list_of_files_is_a_view_of_files() {
        let folder = chain(&[
            "DirectUIHWND",
            "SHELLDLL_DefView",
            "DUIViewWndClassName",
            "ShellTabWindowClass",
            "CabinetWClass",
        ]);
        assert_eq!(place_of(&folder), Place::Files);
        let desktop = chain(&["SysListView32", "SHELLDLL_DefView", "Progman"]);
        assert_eq!(place_of(&desktop), Place::Files);
    }

    /// Home, as Windows 11 26300 draws it: the window with the keyboard is a
    /// XAML page's, inside the view of files. The address bar's window has the
    /// same class and is outside it.
    #[test]
    fn home_is_a_page_of_files_and_the_address_bar_is_not() {
        let home = chain(&[
            "InputSiteWindowClass",
            "Microsoft.UI.Content.DesktopChildSiteBridge",
            "FileExplorer_FolderViewIsland",
            "SHELLDLL_DefView",
            "CtrlNotifySink",
            "DirectUIHWND",
            "DUIViewWndClassName",
            "ShellTabWindowClass",
            "CabinetWClass",
        ]);
        assert_eq!(place_of(&home), Place::Page, "the space bar does nothing on Home");
        let address_bar = chain(&["InputSiteWindowClass", "Microsoft.UI.Content.DesktopChildSiteBridge", "CabinetWClass"]);
        assert_eq!(place_of(&address_bar), Place::Elsewhere, "a space in the address bar was taken for a look");
    }

    /// A space typed into a name — a rename, the address bar, the search
    /// box — and the tree of folders beside the files are not the files.
    #[test]
    fn a_box_for_typing_and_the_tree_are_not() {
        let rename = chain(&["Edit", "DirectUIHWND", "SHELLDLL_DefView", "CabinetWClass"]);
        assert_eq!(place_of(&rename), Place::Elsewhere, "a space in a rename was taken for a look");
        let tree = chain(&["SysTreeView32", "NamespaceTreeControl", "CabinetWClass"]);
        assert_eq!(place_of(&tree), Place::Elsewhere);
        // The ribbon and the details pane are drawn by DirectUI as well, but
        // outside the view of files.
        let elsewhere = chain(&["DirectUIHWND", "CtrlNotifySink", "CabinetWClass"]);
        assert_eq!(place_of(&elsewhere), Place::Elsewhere);
        assert_eq!(place_of(&[]), Place::Elsewhere);
    }

    /// A folder window on a temporary folder, its view, and where `name` is
    /// in it.
    fn open_folder_window(dir: &std::path::Path, name: &str) -> (IShellView, IWebBrowserApp, i32) {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().expect("entering COM");
        for each in ["a.png", "b.png"] {
            std::fs::write(dir.join(each), b"placeholder").expect("writing a temporary file");
        }
        // Waited for: this `explorer.exe` hands the folder to the Explorer
        // already running and exits, with a code that means nothing.
        let _ = std::process::Command::new("explorer.exe").arg(dir).status().expect("starting Explorer");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Some(found) = window_showing(&dir.join(name)) {
                return found;
            }
            assert!(std::time::Instant::now() < deadline, "no folder window came up showing the file");
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }

    fn select(view: &IShellView, at: i32) {
        use windows::Win32::UI::Shell::{SVSI_DESELECTOTHERS, SVSI_FOCUSED, SVSI_SELECT};
        let how = (SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0) as u32;
        unsafe { files_of(view).expect("a list of files").SelectItem(at, how) }.expect("selecting the file");
    }

    /// Explorer itself, asked: a folder window with a file selected says so
    /// through the shell's automation, with the file's path; and it starts a
    /// program when asked through that view, with its arguments whole — the
    /// way a look is started.
    ///
    /// The file is selected through the same automation rather than by
    /// `explorer /select`, which on Windows 11 opens the folder with the file
    /// focused but, measured, nothing selected.
    ///
    /// Run by hand (`cargo test explorer -- --ignored`) and in the live run:
    /// it opens a window on the screen.
    #[test]
    #[ignore = "opens an Explorer window on the screen"]
    fn explorer_says_what_it_has_selected_and_starts_what_it_is_asked_to() {
        use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

        let dir = tempfile::tempdir().expect("a temporary folder");
        let chosen = dir.path().join("b.png");
        let (view, window, at) = open_folder_window(dir.path(), "b.png");
        select(&view, at);
        let selected = selection(&files_of(&view).expect("a list of files"));

        // A program Explorer starts writes where it was told to: the path,
        // with its space, arrives as one argument.
        let written = dir.path().join("started by explorer.txt");
        let arguments = format!("/c echo started> \"{}\"", written.display());
        let started = start_from(&view, std::path::Path::new(r"C:\Windows\System32\cmd.exe"), &arguments, SW_HIDE.0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !written.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = unsafe { window.Quit() };

        assert_eq!(selected, vec![chosen]);
        started.expect("Explorer would not start a program");
        assert!(written.exists(), "Explorer said it started the program, and nothing ran");
    }

    /// The window in front, with the keyboard in its list, answers what the
    /// resident asks when the space bar goes down.
    ///
    /// Needs a desktop someone is at: the window is brought in front by a
    /// click on its title bar — measured, nothing short of input gets past
    /// the foreground lock — and a locked screen takes no input at all.
    #[test]
    #[ignore = "clicks an Explorer window on an unlocked screen"]
    fn the_window_in_front_answers_as_the_resident_asks() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let chosen = dir.path().join("b.png");
        let (view, window, at) = open_folder_window(dir.path(), "b.png");

        let opened = HWND(unsafe { window.HWND() }.map(|handle| handle.0).unwrap_or_default() as *mut _);
        click_title_of(opened);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while unsafe { GetForegroundWindow() } != opened && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        select(&view, at);
        let in_front = selected_in(opened).map(|selection| selection.paths);
        let _ = unsafe { window.Quit() };

        assert_eq!(in_front, Ok(vec![chosen]), "the window in front did not answer as the resident asks it");
    }

    /// A row is told from others of its name by its place among them, and by
    /// nothing when the page has drawn only some of them.
    #[test]
    fn a_row_is_one_file_or_none() {
        assert_eq!(which_of(Some(0), 1, 1), Some(0));
        assert_eq!(which_of(Some(1), 2, 2), Some(1), "the second file of a name was taken for the first");
        assert_eq!(which_of(Some(0), 1, 2), None, "a file was guessed at");
        assert_eq!(which_of(None, 2, 2), None);
        // Drawn twice, as a favourite and among the recent: the same file.
        assert_eq!(which_of(Some(1), 2, 1), Some(0));
        assert_eq!(which_of(Some(0), 1, 0), None);
    }

    /// The page selects and lets go of a file on the space bar by itself, so
    /// the answer is the same with the file in the selection and out of it.
    #[test]
    fn the_file_under_the_keyboard_is_looked_at_first() {
        let [a, b, c] = ["a", "b", "c"].map(PathBuf::from);
        assert_eq!(with_first(b.clone(), vec![]), vec![b.clone()]);
        assert_eq!(with_first(b.clone(), vec![b.clone()]), vec![b.clone()]);
        let several = [b.clone(), a.clone(), c.clone()];
        assert_eq!(with_first(b.clone(), vec![a.clone(), b.clone(), c.clone()]), several);
        assert_eq!(with_first(b, vec![a, c]), several);
    }

    /// Explorer's own Home and Gallery, on the machine this runs on: a row
    /// given the keyboard is found among the files, before the page hears the
    /// space bar and after.
    ///
    /// Says how it went without naming a file: they are somebody's.
    #[test]
    #[ignore = "opens Home and Gallery on the screen"]
    fn the_pages_say_which_file_has_the_keyboard() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_KEYUP};

        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().expect("entering COM");
        let mut short = Vec::new();
        for (page, address) in [
            ("Home", "shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"),
            ("Gallery", "shell:::{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}"),
        ] {
            let before = folder_windows();
            let _ = std::process::Command::new("explorer.exe").arg(address).status().expect("starting Explorer");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let window = loop {
                if let Some(new) = folder_windows().into_iter().find(|(at, _)| !before.iter().any(|(was, _)| was == at)) {
                    break new;
                }
                assert!(std::time::Instant::now() < deadline, "{page} did not open");
                std::thread::sleep(std::time::Duration::from_millis(200));
            };
            // The page is filled a moment after its window is there.
            std::thread::sleep(std::time::Duration::from_secs(3));

            let front = HWND(window.0 as *mut _);
            let asked = || -> Option<(usize, usize, std::time::Duration)> {
                let files = files_of(&folder_view(front)?)?;
                let items: IShellItemArray = unsafe { files.Items(_SVGIO(SVGIO_ALLVIEW.0 | SVGIO_FLAG_VIEWORDER.0)) }.ok()?;
                let island = focus_in(front);
                let automation: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
                let rows = unsafe {
                    let row = automation
                        .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ListItemControlTypeId.0))
                        .ok()?;
                    automation.ElementFromHandle(front).ok()?.FindAll(TreeScope_Descendants, &row).ok()?
                };
                let (mut right, mut tried, mut longest) = (0, 0, std::time::Duration::ZERO);
                for at in 0..unsafe { rows.Length() }.ok()?.min(12) {
                    unsafe { rows.GetElement(at).ok()?.SetFocus() }.ok()?;
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    let island = if island.is_invalid() { focus_in(front) } else { island };
                    let there = text_of(&unsafe { items.GetItemAt(at as u32) }.ok()?, SIGDN_FILESYSPATH).map(PathBuf::from);
                    for press in [false, true] {
                        if press {
                            for (message, bits) in [(WM_KEYDOWN, 0x0039_0001u32), (WM_KEYUP, 0xC039_0001)] {
                                let _ = unsafe {
                                    PostMessageW(
                                        Some(island),
                                        message,
                                        windows::Win32::Foundation::WPARAM(0x20),
                                        windows::Win32::Foundation::LPARAM(bits as isize),
                                    )
                                };
                            }
                            std::thread::sleep(std::time::Duration::from_millis(150));
                        }
                        let started = std::time::Instant::now();
                        let said = under_the_keyboard(island, &files);
                        longest = longest.max(started.elapsed());
                        tried += 1;
                        right += usize::from(match &there {
                            Some(path) => said == Under::File(path.clone()),
                            None => said == Under::Unknown,
                        });
                    }
                }
                Some((right, tried, longest))
            };
            let found = asked();
            let _ = unsafe { window.1.Quit() };
            eprintln!("{page}: {found:?}");
            if !found.is_some_and(|(right, tried, _)| tried > 0 && right == tried) {
                short.push(page);
            }
        }
        assert!(short.is_empty(), "rows were not matched with their files on {short:?}");
    }

    /// The folder windows there are, each with what closes it.
    fn folder_windows() -> Vec<(isize, IWebBrowserApp)> {
        let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.expect("the shell's windows");
        let count = unsafe { windows.Count() }.unwrap_or(0);
        (0..count)
            .filter_map(|at| {
                let window: IWebBrowserApp = unsafe { windows.Item(&VARIANT::from(at)) }.ok()?.cast().ok()?;
                Some((unsafe { window.HWND() }.ok()?.0 as isize, window))
            })
            .collect()
    }

    /// Click the empty part of a window's title bar, left of its buttons,
    /// and put the pointer back where it was.
    fn click_title_of(window: HWND) {
        use windows::Win32::Foundation::{POINT, RECT};
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, SendInput,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect, SetCursorPos};

        let mut frame = RECT::default();
        let mut was = POINT::default();
        unsafe {
            let _ = GetWindowRect(window, &mut frame);
            let _ = GetCursorPos(&mut was);
        }
        let button = |flags: MOUSE_EVENT_FLAGS| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        unsafe {
            let _ = SetCursorPos(frame.right - 220, frame.top + 12);
            SendInput(&[button(MOUSEEVENTF_LEFTDOWN), button(MOUSEEVENTF_LEFTUP)], std::mem::size_of::<INPUT>() as i32);
            std::thread::sleep(std::time::Duration::from_millis(300));
            let _ = SetCursorPos(was.x, was.y);
        }
    }

    #[test]
    fn explorers_windows_are_told_from_the_rest() {
        assert_eq!(front_of("CabinetWClass"), Some(Front::Folder));
        assert_eq!(front_of("Progman"), Some(Front::Desktop));
        assert_eq!(front_of("WorkerW"), Some(Front::Desktop));
        assert_eq!(front_of("Notepad"), None);
        // The viewer itself: a space there is the viewer's.
        assert_eq!(front_of("Window Class"), None);
    }
}
