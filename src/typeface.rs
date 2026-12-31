//! The line's typefaces, read from Windows while the window comes up.
//!
//! dowel sets the line's text in Segoe UI Variable Text, then Segoe UI, and
//! anything measurable in Cascadia Code, then Consolas: its `fontFamily`
//! stacks, as a browser on Windows resolves them. nitid draws its chrome with
//! egui rather than a browser, so it takes the same faces from the same place,
//! the Windows font folder. Carrying copies was not an option: Segoe UI is
//! Windows' to ship, not nitid's, and megabytes of font inside a binary whose
//! startup is measured would be paid for on every start.
//!
//! Reading them takes time, and none of it may come before the picture
//! (ADR 0053). So the files are read on a thread of their own, started when
//! the interface is made, before the window, the GPU and the first decode, and
//! collected at the interface's first layout, which happens only once the
//! picture is on screen. By then the read has long finished, and collecting it
//! costs nothing.
//!
//! Every face of a stack that Windows has goes into the family, in the stack's
//! order, the way a browser falls back through a stack glyph by glyph. egui's
//! own faces stay behind them: a glyph Windows' faces lack (the gear on the
//! toolbar, the rotation arrows) is drawn as it was before, and a machine with
//! none of these files draws exactly as nitid did before it had them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

use egui::epaint::text::{FontData, FontDefinitions, FontTweak, VariationCoords};
use egui::{FontFamily, FontId};

use crate::theme::dowel;

/// One face of a stack: what dowel calls it, the file Windows keeps it in,
/// and where on its axes the face dowel names sits, for a variable font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    /// The family name dowel's stack uses, which is also the face's name in
    /// egui's font definitions.
    pub name: &'static str,
    /// The file in the Windows font folder.
    file: &'static str,
    /// The instance of a variable font: weight, and optical size where the
    /// font has one. Empty for a font with a single instance.
    axes: &'static [(&'static [u8; 4], f32)],
    /// How far the face is moved down, as a share of its size, for its
    /// capitals and digits to stand in the middle of their line.
    ///
    /// egui puts the middle of a line's height in the middle of a row, and
    /// each face has its own idea of where in that height the letters are:
    /// Segoe UI keeps them low, Consolas high. Side by side in a row the
    /// figures stood above the words. Each value is the face's own: half its
    /// capitals' height, less the way from the middle of its line to the
    /// baseline.
    drop: f32,
}

/// dowel's regular weight, as a variable font's `wght` coordinate.
const NORMAL: f32 = dowel::font_weight::NORMAL as f32;

/// Every Segoe UI is drawn over the same metrics.
const SEGOE_DROP: f32 = -0.064;

/// The faces of dowel's stacks that Windows keeps, and where it keeps them.
///
/// "Segoe UI Variable Text" is the Text optical size of Windows 11's variable
/// Segoe UI, at the regular weight: the face Windows sets its own body text in.
/// Segoe UI is the same design as every Windows since Vista carries it, and it
/// is also the wider of the two in what it covers. Cascadia Code comes with
/// Windows 11; Consolas with every Windows since Vista.
///
/// The other names in dowel's stacks have no file here to read: `system-ui`,
/// `sans-serif`, `ui-monospace` and `monospace` are a stylesheet's keywords,
/// `-apple-system` and `SF Mono` another system's faces.
const ON_WINDOWS: [Face; 4] = [
    Face {
        name: "Segoe UI Variable Text",
        file: "SegUIVar.ttf",
        axes: &[(b"wght", NORMAL), (b"opsz", 10.5)],
        drop: SEGOE_DROP,
    },
    Face {
        name: "Segoe UI",
        file: "segoeui.ttf",
        axes: &[],
        drop: SEGOE_DROP,
    },
    Face {
        name: "Cascadia Code",
        file: "CascadiaCode.ttf",
        axes: &[(b"wght", NORMAL)],
        drop: 0.0,
    },
    Face {
        name: "Consolas",
        file: "consola.ttf",
        axes: &[],
        drop: 0.162,
    },
];

/// The sans faces again at dowel's semibold, for the names and the headings:
/// the variable face at another weight, and for the plain one the file Windows
/// keeps its semibold in.
const STRONG_ON_WINDOWS: [Face; 2] = [
    Face {
        name: "Segoe UI Variable Text",
        file: "SegUIVar.ttf",
        axes: &[(b"wght", dowel::font_weight::SEMIBOLD as f32), (b"opsz", 10.5)],
        drop: SEGOE_DROP,
    },
    Face {
        name: "Segoe UI",
        file: "seguisb.ttf",
        axes: &[],
        drop: SEGOE_DROP,
    },
];

/// One of dowel's stacks as Windows has it: the faces of it Windows keeps,
/// in the stack's order.
fn on_windows(stack: &[&str]) -> Vec<Face> {
    stack
        .iter()
        .filter_map(|name| ON_WINDOWS.iter().find(|face| face.name == *name))
        .copied()
        .collect()
}

/// dowel's sans stack, as Windows has it.
pub fn sans() -> Vec<Face> {
    on_windows(dowel::font_family::SANS)
}

/// dowel's monospace stack, as Windows has it.
pub fn mono() -> Vec<Face> {
    on_windows(dowel::font_family::MONO)
}

/// The faces read from the font folder, each with its bytes.
#[derive(Default)]
pub struct Found {
    sans: Vec<(Face, FontData)>,
    mono: Vec<(Face, FontData)>,
    /// The sans faces at the weight names and headings are set in.
    strong: Vec<(Face, FontData)>,
}

impl Found {
    /// The faces of both stacks that `folder` holds and egui can draw.
    ///
    /// A face that is missing is the ordinary case (Windows 10 has no Segoe
    /// UI Variable) and is passed over. So is a file that is there and will
    /// not read, or will not parse as a font: egui panics on a face it cannot
    /// parse, and a damaged font file must not be able to take the viewer
    /// down, so each face is tried on its own before it is kept.
    pub fn in_folder(folder: &Path) -> Self {
        let read = |stack: &[Face]| -> Vec<(Face, FontData)> {
            stack
                .iter()
                .filter_map(|face| {
                    let bytes = std::fs::read(folder.join(face.file)).ok()?;
                    let data = face.data(bytes);
                    draws(face.name, &data).then_some((*face, data))
                })
                .collect()
        };
        Self {
            sans: read(&sans()),
            mono: read(&mono()),
            strong: read(&STRONG_ON_WINDOWS),
        }
    }

    /// The names of the faces found, in the order they were looked for.
    pub fn names(&self) -> Vec<&'static str> {
        self.sans.iter().chain(&self.mono).map(|(face, _)| face.name).collect()
    }

    /// egui's font definitions: the faces found first in each family, egui's
    /// bundled faces behind them.
    pub fn definitions(self) -> FontDefinitions {
        let mut fonts = bundled();
        for (family, faces) in [(FontFamily::Proportional, self.sans), (FontFamily::Monospace, self.mono)] {
            let names: Vec<String> = faces.iter().map(|(face, _)| face.name.to_owned()).collect();
            for (face, data) in faces {
                fonts.font_data.insert(face.name.to_owned(), Arc::new(data));
            }
            if let Some(chain) = fonts.families.get_mut(&family) {
                chain.splice(0..0, names);
            }
        }
        // The heavier faces first, then everything the ordinary words have: a
        // machine without them sets its names in the ordinary weight.
        let mut strong = Vec::new();
        for (face, data) in self.strong {
            let name = format!("{} Semibold", face.name);
            fonts.font_data.insert(name.clone(), Arc::new(data));
            strong.push(name);
        }
        strong.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(crate::theme::strong_family(), strong);
        fonts
    }
}

impl Face {
    /// The face's bytes as egui takes them, at the instance dowel names.
    ///
    /// Only an axis whose default is not already that instance is set. egui
    /// shapes every run of text in a face with coordinates through a
    /// variation instance built for that run, and Windows' variable faces
    /// open on the very instances dowel names, so setting them anyway would
    /// pay for that on every layout and change no pixel.
    fn data(&self, bytes: Vec<u8>) -> FontData {
        let data = FontData::from_owned(bytes);
        let defaults = data.variation_axes();
        let moved = self
            .axes
            .iter()
            .copied()
            .filter(|&(tag, value)| !defaults.iter().any(|axis| axis.tag.to_be_bytes() == *tag && axis.default == value));
        let coords = VariationCoords::new(moved);
        data.tweak(FontTweak {
            coords,
            y_offset_factor: self.drop,
            ..FontTweak::default()
        })
    }
}

/// Whether egui can draw text with this face alone.
///
/// Asked of a font set of its own, so a face that fails takes nothing else
/// with it. The panic is caught for the reason the AVIF parser's is: it is how
/// the library reports a file it cannot read. Everything the check touches is
/// moved into it and dropped with it, so nothing half-built outlives a panic.
fn draws(name: &str, data: &FontData) -> bool {
    let mut alone = FontDefinitions::empty();
    alone.font_data.insert(name.to_owned(), Arc::new(data.clone()));
    alone.families.insert(FontFamily::Proportional, vec![name.to_owned()]);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut fonts = egui::epaint::text::Fonts::new(Default::default(), alone);
        fonts.has_glyph(&FontId::proportional(12.0), 'a')
    }))
    .unwrap_or(false)
}

/// The fonts egui carries inside the binary, with one addition: the monospace
/// face at the end of the proportional family as a last resort.
///
/// egui's proportional family is Ubuntu-Light, then its icon and emoji faces,
/// and none of them carries an arrow: `→` is in Hack alone, the monospace
/// face. So a message saying "photo.jpg → keepers" drew a box where the arrow
/// should be, while the same arrow in the key sheet, set in monospace, looked
/// fine. Reported from a hands-on run, and confirmed by reading the bundled
/// fonts: U+2192 is in `Hack-Regular.ttf` and in none of the others. Segoe UI
/// has the arrow, so with Windows' faces in front this only still matters on
/// a machine without them.
///
/// Appended rather than inserted: Hack is only reached for a character the
/// others do not have.
pub fn bundled() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    if let Some(proportional) = fonts.families.get_mut(&FontFamily::Proportional) {
        proportional.push("Hack".to_owned());
    }
    // The heavier family has to exist from the first frame: egui panics on a
    // family it was never told of, and there is no bold among its own faces.
    let ordinary = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.insert(crate::theme::strong_family(), ordinary);
    fonts
}

/// The Windows font folder, or nothing on a system without one.
fn folder() -> Option<PathBuf> {
    // `%WINDIR%` is set for every process Windows starts; elsewhere it is not
    // set at all, and the bundled faces are the answer.
    std::env::var_os("WINDIR").map(|windows| PathBuf::from(windows).join("Fonts"))
}

/// The line's faces, being read on a thread of their own.
pub struct Loading(Option<JoinHandle<FontDefinitions>>);

impl Loading {
    /// Start reading. Returns at once: nothing here waits for the disk.
    pub fn start() -> Self {
        let spawned = std::thread::Builder::new().name("typefaces".to_owned()).spawn(|| {
            let found = folder().map(|folder| Found::in_folder(&folder)).unwrap_or_default();
            crate::startup::milestone(&format!("{READ_PREFIX}{}", found.names().join(", ")));
            found.definitions()
        });
        // A thread that could not be started leaves the interface in egui's
        // own faces, which is how it looked before the line's were read.
        Self(spawned.ok())
    }

    /// Nothing to collect: the interface stays in egui's own faces.
    #[cfg(all(test, windows))]
    pub fn nothing() -> Self {
        Self(None)
    }

    /// Whether the faces have yet to be collected.
    #[cfg(test)]
    pub fn pending(&self) -> bool {
        self.0.is_some()
    }

    /// The font definitions, once: waiting for the read if it is still going,
    /// and nothing on every call after the first.
    pub fn take(&mut self) -> Option<FontDefinitions> {
        let handle = self.0.take()?;
        // The thread catches what a damaged face does to egui, so a panic
        // here is nitid's own; the bundled faces still draw the interface.
        Some(handle.join().unwrap_or_else(|_| bundled()))
    }
}

/// The start of the startup report's line naming the faces read.
pub const READ_PREFIX: &str = "typefaces read: ";

#[cfg(test)]
mod tests {
    use super::*;

    /// The stacks are dowel's, in its order: the first face of each is the
    /// one the rest of the line is set in.
    #[test]
    fn the_stacks_are_dowels_in_its_order() {
        let names = |stack: Vec<Face>| stack.iter().map(|face| face.name).collect::<Vec<_>>();
        assert_eq!(names(sans()), ["Segoe UI Variable Text", "Segoe UI"]);
        assert_eq!(names(mono()), ["Cascadia Code", "Consolas"]);
    }

    /// Every face nitid knows how to read is one dowel still names. A face
    /// dowel renamed or dropped would otherwise sit here unread, and the
    /// chrome would fall back a step without anything saying so.
    #[test]
    fn every_face_read_is_one_dowel_names() {
        let named: Vec<&str> = dowel::font_family::SANS.iter().chain(dowel::font_family::MONO).copied().collect();
        for face in ON_WINDOWS {
            assert!(named.contains(&face.name), "{} is not in dowel's stacks {named:?}", face.name);
        }
    }

    /// Without Windows' faces the interface is exactly what it was: egui's
    /// faces, with the arrow's face behind the proportional ones.
    #[test]
    fn with_nothing_found_the_bundled_faces_draw_as_before() {
        let fonts = Found::default().definitions();
        let proportional = &fonts.families[&FontFamily::Proportional];
        assert_eq!(proportional.first().map(String::as_str), Some("Ubuntu-Light"));
        assert_eq!(proportional.last().map(String::as_str), Some("Hack"));
        assert_eq!(fonts.families[&FontFamily::Monospace].first().map(String::as_str), Some("Hack"));
        assert_eq!(
            &fonts.families[&crate::theme::strong_family()],
            proportional,
            "names are drawn in no face at all"
        );
    }

    /// The faces found go in front, in the stack's order, and egui's stay
    /// behind them for what Windows' faces lack.
    #[test]
    fn the_faces_found_go_in_front_of_the_bundled_ones() {
        let stand_in = || FontData::from_static(b"not read");
        let found = Found {
            sans: sans().into_iter().map(|face| (face, stand_in())).collect(),
            mono: vec![(mono()[1], stand_in())],
            strong: vec![(STRONG_ON_WINDOWS[1], stand_in())],
        };
        let fonts = found.definitions();
        let proportional = &fonts.families[&FontFamily::Proportional];
        assert_eq!(&proportional[..3], ["Segoe UI Variable Text", "Segoe UI", "Ubuntu-Light"]);
        assert!(
            proportional.iter().any(|face| face == "NotoEmoji-Regular"),
            "the emoji faces were dropped: {proportional:?}"
        );
        let monospace = &fonts.families[&FontFamily::Monospace];
        assert_eq!(&monospace[..2], ["Consolas", "Hack"]);
        // The names are set in the heavier face, and in the ordinary ones for
        // whatever it lacks.
        let strong = &fonts.families[&crate::theme::strong_family()];
        assert_eq!(&strong[..3], ["Segoe UI Semibold", "Segoe UI Variable Text", "Segoe UI"]);
        // Every name in a family has its data, or egui panics on the first
        // frame.
        for name in proportional.iter().chain(monospace).chain(strong) {
            assert!(fonts.font_data.contains_key(name), "{name} is in a family and has no data");
        }
    }

    /// A face is asked for at the instance dowel names: the regular weight,
    /// and Segoe UI Variable at its Text optical size. A face whose defaults
    /// cannot be read (here: no bytes at all) gets every axis set.
    #[test]
    fn a_variable_face_is_set_at_the_instance_dowel_names() {
        let coords = |face: &Face| face.data(Vec::new()).tweak.coords;
        let (sans, mono) = (sans(), mono());
        assert_eq!(coords(&sans[0]), VariationCoords::new([(b"wght", 400.0), (b"opsz", 10.5)]));
        assert_eq!(coords(&mono[0]), VariationCoords::new([(b"wght", 400.0)]));
        assert_eq!(coords(&sans[1]), VariationCoords::default());
    }

    /// Where Windows has the variable faces, they are drawn at dowel's
    /// instance whichever way it is reached: by the face's own defaults, or
    /// by the coordinates set over them. Asked of every variable face this
    /// machine has; Windows 11 opens both on dowel's instance, so there the
    /// coordinates are left empty.
    #[cfg(windows)]
    #[test]
    fn windows_variable_faces_are_drawn_at_dowels_instance() {
        let fonts = folder().expect("WINDIR is set on Windows");
        for face in ON_WINDOWS.iter().filter(|face| !face.axes.is_empty()) {
            let Ok(bytes) = std::fs::read(fonts.join(face.file)) else {
                continue;
            };
            let data = face.data(bytes);
            let set = data.tweak.coords.as_ref().to_vec();
            for &(tag, wanted) in face.axes {
                let drawn = set.iter().find(|(axis, _)| axis.to_be_bytes() == *tag).map(|&(_, value)| value).or_else(|| {
                    data.variation_axes()
                        .iter()
                        .find(|axis| axis.tag.to_be_bytes() == *tag)
                        .map(|axis| axis.default)
                });
                assert_eq!(drawn, Some(wanted), "{} is drawn at {:?} on {}", face.name, drawn, String::from_utf8_lossy(tag));
            }
        }
    }

    /// Whatever the face, a capital stands in the middle of its line, so the
    /// figures and the words of one row stand level.
    #[cfg(windows)]
    #[test]
    fn a_capital_stands_in_the_middle_of_its_line() {
        let fonts = folder().expect("WINDIR is set on Windows");
        for face in ON_WINDOWS.iter().chain(&STRONG_ON_WINDOWS) {
            let Ok(bytes) = std::fs::read(fonts.join(face.file)) else {
                continue;
            };
            let mut alone = FontDefinitions::empty();
            alone.font_data.insert(face.name.to_owned(), Arc::new(face.data(bytes)));
            alone.families.insert(FontFamily::Proportional, vec![face.name.to_owned()]);
            let mut fonts = egui::epaint::text::Fonts::new(Default::default(), alone);
            // Large, for the pixel grid to be small beside the letter.
            let line = fonts
                .with_pixels_per_point(1.0)
                .layout_no_wrap("H".to_owned(), FontId::proportional(100.0), crate::theme::CLEAR);
            let off = line.mesh_bounds.center().y - line.rect.center().y;
            assert!(off.abs() <= 1.0, "{} stands {off} % of its size off the middle", face.name);
        }
    }

    /// A file that is there but is not a font is passed over, not handed to
    /// egui to panic on in the middle of the first layout.
    #[test]
    fn a_damaged_face_is_passed_over() {
        let folder = std::env::temp_dir().join(format!("nitid-typefaces-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(sans()[1].file), b"this is not a font").unwrap();
        let found = Found::in_folder(&folder);
        std::fs::remove_dir_all(&folder).ok();
        assert!(found.names().is_empty(), "a damaged file was kept: {:?}", found.names());
        // And the check itself is not what refused it: a real face passes.
        let real = FontDefinitions::default().font_data["Hack"].clone();
        assert!(draws("Hack", &real));
    }

    /// On Windows the faces are really there and really drawn: Segoe UI and
    /// Consolas come with every Windows nitid runs on.
    #[cfg(windows)]
    #[test]
    fn windows_has_the_faces_of_both_stacks() {
        let found = Found::in_folder(&folder().expect("WINDIR is set on Windows"));
        let names = found.names();
        assert!(names.contains(&"Segoe UI"), "Segoe UI was not found or does not draw: {names:?}");
        assert!(names.contains(&"Consolas"), "Consolas was not found or does not draw: {names:?}");
    }

    /// Collected once: a second call does not wait again or hand the faces
    /// over twice.
    #[test]
    fn the_faces_are_handed_over_once() {
        let mut loading = Loading::start();
        assert!(loading.pending());
        assert!(loading.take().is_some());
        assert!(!loading.pending());
        assert!(loading.take().is_none());
    }
}
