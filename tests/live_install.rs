//! The release gate for uninstalling: **is nothing left, whatever was running?**
//!
//! Uninstalling is asked of the installed copy more often than not, and Windows
//! does not delete a program that runs. Up to v0.50 the copy asked was renamed
//! where it stood and left there for good, under a line that said "Removed"; a
//! viewer open beside it stopped the uninstall half way.
//!
//! Every process here has a tag of its own, which keeps what it registers out
//! of the real registry (see `install::sandboxed`), and files of its own.

#![cfg(windows)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
use windows::core::HSTRING;
use windows_registry::CURRENT_USER;

/// A machine of the test's own, as far as installing is concerned.
struct Machine {
    dir: TempDir,
    tag: String,
}

impl Machine {
    fn new(name: &str) -> Self {
        Self {
            dir: tempfile::tempdir().expect("a scratch directory"),
            tag: format!("install{}{name}", std::process::id()),
        }
    }

    fn with_nitid(name: &str) -> Self {
        let machine = Self::new(name);
        machine.install();
        machine
    }

    /// Install this build, and what it said.
    fn install(&self) -> String {
        let said = self.run(Path::new(env!("CARGO_BIN_EXE_nitid")), "install");
        assert!(said.status.success(), "{}", text(&said));
        // It starts the resident and does not wait for it, and one that is not
        // up yet does not hear the uninstall.
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.resident_running() {
            assert!(Instant::now() < deadline, "install did not start the resident");
            std::thread::sleep(Duration::from_millis(50));
        }
        text(&said)
    }

    fn resident_running(&self) -> bool {
        unsafe { FindWindowW(&HSTRING::from(format!("lacodda.nitid.resident{}", self.tag)), None) }.is_ok()
    }

    /// This machine's corner of the registry.
    fn hive(&self) -> String {
        format!(r"Software\lacodda\nitid-test\{}", self.tag)
    }

    fn value(&self, key: &str, name: &str) -> Option<String> {
        CURRENT_USER.open(format!(r"{}\{key}", self.hive())).and_then(|key| key.get_string(name)).ok()
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        // What is in use is moved to the temporary folder: to one that goes
        // with the test.
        common::keep_data_in(&mut command, self.dir.path())
            .env("NITID_INSTANCE_ID", &self.tag)
            .env("NITID_UPDATE_FEED", "http://127.0.0.1:9")
            .env("NITID_WINDOWS_DRAWS", "")
            .env("TEMP", self.temporary())
            .env("TMP", self.temporary())
            .stdin(Stdio::null());
        command
    }

    fn run(&self, program: &Path, argument: &str) -> Output {
        std::fs::create_dir_all(self.temporary()).expect("a temporary folder");
        self.command(program).arg(argument).output().expect("running nitid")
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join(r"Programs\nitid")
    }

    fn temporary(&self) -> PathBuf {
        self.dir.path().join("temporary")
    }

    /// The names of what an uninstall put aside.
    fn aside(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.temporary())
            .expect("the temporary folder")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("nitid-removed-"))
            .collect();
        names.sort();
        names
    }
}

/// Nothing of it outlives the test: an install starts nitid in the background,
/// and a test that does not uninstall would leave it running for good.
impl Drop for Machine {
    fn drop(&mut self) {
        if self.program().exists() {
            let _ = self.command(Path::new(env!("CARGO_BIN_EXE_nitid"))).arg("uninstall").output();
        }
        let _ = CURRENT_USER.remove_tree(self.hive());
    }
}

fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// The copy that is asked to uninstall runs from the folder it removes.
#[test]
fn the_installed_copy_uninstalls_itself() {
    let machine = Machine::with_nitid("itself");
    let said = machine.run(&machine.program().join("nitid.exe"), "uninstall");
    assert!(said.status.success(), "{}", text(&said));
    assert!(!machine.program().exists(), "the folder is still there: {}", text(&said));
    let aside = machine.aside();
    assert!(aside.len() == 1 && aside[0].ends_with("-nitid.exe"), "{aside:?}");
}

/// Ended however the test ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A viewer somebody has open goes on, and is not what the uninstall stops at.
#[test]
fn a_viewer_left_open_does_not_stop_it() {
    let machine = Machine::with_nitid("open");
    let picture = machine.dir.path().join("picture.png");
    image::RgbImage::from_pixel(64, 48, image::Rgb([90, 120, 30]))
        .save(&picture)
        .expect("writing a picture");
    let mut viewer = Running(
        machine
            .command(&machine.program().join("nitidw.exe"))
            .arg(&picture)
            .env("NITID_NO_SINGLE_INSTANCE", "1")
            .spawn()
            .expect("starting the viewer"),
    );
    // Its settings are read and its window is up before the files go.
    std::thread::sleep(Duration::from_millis(1500));

    let said = machine.run(Path::new(env!("CARGO_BIN_EXE_nitid")), "uninstall");
    assert!(said.status.success(), "{}", text(&said));
    assert!(!machine.program().exists(), "the folder is still there: {}", text(&said));
    assert!(viewer.0.try_wait().expect("asking about the viewer").is_none(), "the viewer was closed");
    let aside = machine.aside();
    assert!(aside.len() == 1 && aside[0].ends_with("-nitidw.exe"), "{aside:?}");

    // Only the viewer kept it: with that gone, whoever clears the temporary
    // folder can.
    drop(viewer);
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::remove_file(machine.temporary().join(&aside[0])).is_err() {
        assert!(Instant::now() < deadline, "the file is held by something else");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Each format, the type Windows is given for it, and its icon's number. Written
/// out here: these are names on machines nobody can reach.
const TYPES: [(&str, &[&str], u16); 10] = [
    ("jpg", &["jpg", "jpeg", "jpe", "jfif"], 101),
    ("png", &["png"], 102),
    ("webp", &["webp"], 103),
    ("jxl", &["jxl"], 104),
    ("heic", &["heic", "heif", "hif"], 105),
    ("avif", &["avif"], 106),
    ("svg", &["svg"], 107),
    ("gif", &["gif"], 108),
    ("bmp", &["bmp"], 109),
    ("tif", &["tif", "tiff"], 110),
];

/// The names under `Software\Classes` that are nitid's, wherever they stand.
fn types_registered(machine: &Machine) -> Vec<String> {
    let classes = CURRENT_USER.open(format!(r"{}\Software\Classes", machine.hive())).expect("the classes");
    let mut found: Vec<String> = classes.keys().expect("its keys").filter(|name| name.starts_with("lacodda.nitid")).collect();
    for key in classes.keys().expect("its keys").filter(|name| name.starts_with('.')) {
        if let Ok(list) = classes.open(format!(r"{key}\OpenWithProgids")) {
            found.extend(
                list.values()
                    .expect("its values")
                    .map(|(name, _)| name)
                    .filter(|name| name.starts_with("lacodda.nitid"))
                    .map(|name| format!("{key} {name}")),
            );
        }
    }
    found.sort();
    found
}

/// Explorer draws a file with the icon of the type it goes by, so each format is
/// one, with the icon of its own number; and all of them go when nitid does.
#[test]
fn each_format_is_a_file_type_with_its_own_icon() {
    let machine = Machine::with_nitid("types");
    let program = machine.program().join("nitidw.exe").display().to_string();
    for (name, extensions, number) in TYPES {
        let progid = format!("lacodda.nitid.{name}");
        let class = format!(r"Software\Classes\{progid}");
        let icon = format!("\"{program}\",-{number}");
        assert_eq!(machine.value(&format!(r"{class}\DefaultIcon"), ""), Some(icon.clone()), "{name}");
        assert_eq!(machine.value(&class, "TypeOverlay"), Some(icon), "{name}");
        assert!(machine.value(&class, "").is_some_and(|title| title.ends_with(" image")), "{name}");
        assert_eq!(
            machine.value(&format!(r"{class}\shell\open\command"), ""),
            Some(format!("\"{program}\" \"%1\"")),
            "{name}"
        );
        for extension in extensions {
            let list = format!(r"Software\Classes\.{extension}\OpenWithProgids");
            assert!(machine.value(&list, &progid).is_some(), ".{extension} is not offered {progid}");
            let settings = r"Software\lacodda\nitid\Capabilities\FileAssociations";
            assert_eq!(machine.value(settings, &format!(".{extension}")), Some(progid.clone()));
        }
    }
    // Ten types, and one line on the list of each extension: nothing of the
    // type they all were before, on a machine that never had it.
    let extensions: usize = TYPES.iter().map(|(_, extensions, _)| extensions.len()).sum();
    assert_eq!(types_registered(&machine).len(), TYPES.len() + extensions, "{:?}", types_registered(&machine));

    // And with that one there too, as an update leaves it.
    let one = format!(r"{}\Software\Classes\lacodda.nitid.image", machine.hive());
    CURRENT_USER.create(one).and_then(|key| key.set_string("", "Image")).expect("the old type");
    let said = machine.run(Path::new(env!("CARGO_BIN_EXE_nitid")), "uninstall");
    assert!(said.status.success(), "{}", text(&said));
    assert_eq!(types_registered(&machine), Vec::<String>::new(), "uninstalling left types behind");
}

/// Somebody who chose nitid while every format was one type is told how to get
/// the formats' icons, and for which files; nobody else is.
#[test]
fn only_an_earlier_choice_is_mentioned() {
    let machine = Machine::new("chosen");
    let choose = |extension: &str, place: &str, progid: &str| {
        CURRENT_USER
            .create(format!(
                r"{}\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{extension}\{place}",
                machine.hive()
            ))
            .and_then(|key| key.set_string("ProgId", progid))
            .expect("planting a choice");
    };
    choose("png", r"UserChoiceLatest\ProgId", "lacodda.nitid.image");
    // The place Windows kept it in before, and one it no longer goes by.
    choose("svg", "UserChoice", "lacodda.nitid.image");
    choose("gif", r"UserChoiceLatest\ProgId", "Another.Program");
    choose("gif", "UserChoice", "lacodda.nitid.image");
    let said = machine.install();
    assert!(said.contains("way: png, svg\n") || said.contains("way: png, svg\r\n"), "{said}");

    for extension in ["png", "svg"] {
        choose(extension, r"UserChoiceLatest\ProgId", &format!("lacodda.nitid.{extension}"));
    }
    let said = machine.install();
    assert!(!said.contains("icon of its own"), "{said}");
}

/// What the registry names by number is in the program, each picture where its
/// number says, byte for byte.
#[test]
fn the_program_carries_every_icon_under_its_number() {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LoadLibraryExW, LoadResource, LockResource, SizeofResource};
    use windows::core::{HSTRING, PCWSTR};

    fn resource(module: HMODULE, kind: u16, number: u16) -> Vec<u8> {
        // SAFETY: a number in place of a name is how Windows takes one; the
        // bytes stay mapped for as long as the module does, and are copied.
        unsafe {
            let found = FindResourceW(Some(module), PCWSTR(number as usize as *const u16), PCWSTR(kind as usize as *const u16));
            assert!(!found.is_invalid(), "there is no resource {number} of kind {kind}");
            let size = SizeofResource(Some(module), found) as usize;
            let at = LockResource(LoadResource(Some(module), found).expect("loading a resource"));
            std::slice::from_raw_parts(at.cast::<u8>(), size).to_vec()
        }
    }
    const ICON: u16 = 3;
    const GROUP: u16 = 14;
    let word = |bytes: &[u8], at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let long = |bytes: &[u8], at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize;

    let program = HSTRING::from(env!("CARGO_BIN_EXE_nitidw"));
    // SAFETY: mapped as data, so nothing of it runs.
    let module = unsafe { LoadLibraryExW(&program, None, LOAD_LIBRARY_AS_DATAFILE) }.expect("opening the program");
    for (name, _, number) in TYPES {
        let file = std::fs::read(format!("{}/assets/file-icons/{name}.ico", env!("CARGO_MANIFEST_DIR"))).expect("the icon");
        let group = resource(module, GROUP, number);
        let count = word(&group, 4) as usize;
        assert_eq!(count, word(&file, 4) as usize, "{name}");
        for index in 0..count {
            // Sixteen bytes an entry in the file, with an address at the end;
            // fourteen in the program, with a number there instead.
            let (size, at) = (long(&file, 6 + index * 16 + 8), long(&file, 6 + index * 16 + 12));
            let inside = resource(module, ICON, word(&group, 6 + index * 14 + 12));
            assert!(inside.starts_with(&file[at..at + size]), "{name}: picture {index} is another one");
        }
    }
    // The program's own stays the first, which is the one Windows shows for it.
    assert!(!resource(module, GROUP, 1).is_empty());
}
