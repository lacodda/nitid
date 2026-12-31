//! The fonts an SVG's text is drawn with, found by the names Windows keeps.
//!
//! The library beneath knows one way to find a font: open every file in the
//! font folder and read what it calls itself. That is hundreds of files for the
//! two or three a drawing uses, a tenth of a second when the disk has them at
//! hand and several seconds when it does not - and a thumbnail is made by a
//! process that starts from nothing each time.
//!
//! Windows keeps a list of its fonts by name in the registry, and that list is
//! read here instead. It says which files to open, and no more than that: what
//! a face is called, how heavy it is and which characters it has are still
//! asked of the file. So the list may be loose, and it is - one of the faces of
//! `mingliub.ttc` is not in it at all - without a face being drawn in place of
//! another.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use resvg::usvg::fontdb::{Database, Family, ID, Query, Stretch, Style, Weight};
use resvg::usvg::{Font, FontData, FontFamily, FontKey, FontResolver};
use skrifa::MetadataProvider;
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

/// Where Windows lists its fonts: the machine's, and under the same path of
/// their own branch, those a person installed for themselves.
const LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";

/// Who is asked for a character the chosen face has not got, in order: the
/// families Windows itself falls back to, one or two for each script.
///
/// The library asks every font there is, in the order of the alphabet, and
/// takes the first that answers. This is both the shorter way and the better
/// answer: these are drawn to stand beside Segoe UI.
const FALLBACKS: [&str; 18] = [
    "Segoe UI",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Nirmala UI",
    "Leelawadee UI",
    "Ebrima",
    "Gadugi",
    "Myanmar Text",
    "Microsoft Himalaya",
    "Mongolian Baiti",
    "Microsoft Yi Baiti",
    "MV Boli",
    "Javanese Text",
    "Segoe UI Historic",
    "Cambria Math",
];

/// Who is asked before all of those, by what the character is.
fn asked_first(c: char) -> &'static [&'static str] {
    match c {
        // A run whose missing characters are all in one font is drawn in that
        // font whole, and Segoe UI Symbol has the emoji among its own, black
        // and white. So a star is looked for where there are none, and the
        // emoji beside it keeps its colours.
        '\u{2000}'..='\u{2BFF}' => &["Segoe UI", "Yu Gothic"],
        '\u{1F000}'..='\u{1FFFF}' => &["Segoe UI Emoji"],
        _ => &[],
    }
}

/// The fonts of this machine, each file opened when a drawing first asks for
/// something it may hold.
#[derive(Default)]
pub struct Installed(Mutex<Option<Shelf>>);

impl Installed {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// Ask the shelf, which is stocked with names the first time.
    fn shelf<T>(&self, ask: impl FnOnce(&mut Shelf) -> T) -> T {
        // A panic with the shelf in hand leaves faces read or not read, and
        // either is a shelf to go on from.
        let mut shelf = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        ask(shelf.get_or_insert_with(Shelf::listed))
    }
}

impl FontResolver for Installed {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        self.shelf(|shelf| {
            let asked = font.families().iter().map(|family| match family {
                FontFamily::Serif => Family::Serif,
                FontFamily::SansSerif => Family::SansSerif,
                FontFamily::Cursive => Family::Cursive,
                FontFamily::Fantasy => Family::Fantasy,
                FontFamily::Monospace => Family::Monospace,
                FontFamily::Named(name) => Family::Name(name),
            });
            // The last word is the library's own: text in a font this machine
            // does not have is drawn in its serif one.
            asked.chain([Family::Serif]).find_map(|family| shelf.select(family, font))
        })
    }

    fn select_fallback(&self, c: char, font: &Font, used: &[FontKey]) -> Option<FontKey> {
        self.shelf(|shelf| {
            for family in asked_first(c).iter().chain(&FALLBACKS) {
                if let Some(key) = shelf.select(Family::Name(family), font)
                    && !used.contains(&key)
                    && shelf.has(key, c)
                {
                    return Some(key);
                }
            }
            // Somebody may still have it, and there is no list of who.
            shelf.read_everything();
            (0..shelf.faces.len() as u64).map(FontKey).find(|key| !used.contains(key) && shelf.has(*key, c))
        })
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        self.shelf(|shelf| shelf.database.with_face_data(shelf.id(key)?, |data, index| FontData::new(data.to_vec(), index)))
    }
}

/// A font file nobody has needed yet, and what Windows calls the faces in it.
struct Unread {
    names: Vec<String>,
    path: PathBuf,
}

/// The faces read so far, and the names of the files that are left.
struct Shelf {
    database: Database,
    /// The faces in the order they were read; a key is a place in it. Nothing
    /// is ever taken off the shelf, so a key goes on meaning the same face.
    faces: Vec<ID>,
    unread: Vec<Unread>,
    /// Whether the folder itself has been read, list or no list.
    complete: bool,
}

impl Shelf {
    /// A shelf with the names Windows lists and nothing read.
    fn listed() -> Self {
        let folder = std::env::var_os("SYSTEMROOT")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
            .join("Fonts");
        let mut unread = Vec::new();
        for root in [LOCAL_MACHINE, CURRENT_USER] {
            if let Ok(list) = root.open(LIST) {
                list_into(&mut unread, &list, &folder);
            }
        }
        Self {
            database: Database::new(),
            faces: Vec::new(),
            unread,
            complete: false,
        }
    }

    fn id(&self, key: FontKey) -> Option<ID> {
        self.faces.get(usize::try_from(key.0).ok()?).copied()
    }

    /// The face of `family` nearest to what `font` asks for, if this machine
    /// has the family at all.
    fn select(&mut self, family: Family, font: &Font) -> Option<FontKey> {
        let asked = self.database.family_name(&family).to_owned();
        let family = self.find(&asked)?;
        let id = self.database.query(&Query {
            families: &[Family::Name(&family)],
            weight: Weight(font.weight()),
            stretch: Stretch::from(font.stretch()),
            style: Style::from(font.style()),
        })?;
        self.faces.iter().position(|face| *face == id).map(|at| FontKey(at as u64))
    }

    /// Read the files that may hold `family`, and answer with the name the
    /// family calls itself by.
    fn find(&mut self, family: &str) -> Option<String> {
        let asked = family.trim().to_lowercase();
        if asked.is_empty() {
            return None;
        }
        // A face may carry its name in several languages, and the list has one.
        if self.unread.is_empty() || !asked.is_ascii() {
            self.read_everything();
            return self.called(&asked);
        }
        // `Arial` is written down as `Arial`, `Arial Bold`, `Arial Italic`.
        self.read(|name| name.starts_with(&asked));
        self.called(&asked).or_else(|| {
            // Almost always. When it is not, the first word has still been the
            // same for every font met, and a family this machine does not have
            // costs nothing: no file begins with its name.
            self.read(|name| first_word(name) == first_word(&asked));
            self.called(&asked)
        })
    }

    /// The family among those read that `asked`, in small letters, names.
    fn called(&self, asked: &str) -> Option<String> {
        self.database
            .faces()
            .flat_map(|face| &face.families)
            .map(|(name, _)| name)
            .find(|name| name.to_lowercase() == asked)
            .cloned()
    }

    /// Whether a face has a character of its own for `c`.
    fn has(&self, key: FontKey, c: char) -> bool {
        self.id(key)
            .and_then(|id| {
                self.database.with_face_data(id, |data, index| {
                    skrifa::FontRef::from_index(data, index).is_ok_and(|font| font.charmap().map(c).is_some())
                })
            })
            .unwrap_or(false)
    }

    /// Read every file one of whose listed names is `wanted`.
    fn read(&mut self, wanted: impl Fn(&str) -> bool) {
        for file in self.unread.extract_if(.., |file| file.names.iter().any(|name| wanted(name))) {
            // A file that is gone or broken is a font this machine has not got.
            let _ = self.database.load_font_file(&file.path);
        }
        self.keep_places();
    }

    /// Read the folder, as the library would have to begin with.
    fn read_everything(&mut self) {
        if self.complete {
            return;
        }
        self.complete = true;
        self.unread.clear();
        // What was read already is read again: its places are taken, and the
        // second copies answer to the same names after it.
        self.database.load_system_fonts();
        self.keep_places();
    }

    fn keep_places(&mut self) {
        self.faces = self.database.faces().map(|face| face.id).collect();
    }
}

/// Add the fonts one registry key lists, a file once however many names it is
/// under.
fn list_into(unread: &mut Vec<Unread>, list: &Key, folder: &Path) {
    let Ok(values) = list.values() else { return };
    for (name, value) in values {
        let Ok(file) = String::try_from(value) else { continue };
        // A bare name is a file in the font folder; a font somebody installed
        // for themselves is written with its whole path, which `join` takes as
        // it is.
        let path = folder.join(file);
        if !path
            .extension()
            .is_some_and(|kind| ["ttf", "ttc", "otf", "otc"].iter().any(|known| kind.eq_ignore_ascii_case(known)))
        {
            continue;
        }
        let names = names_in(&name);
        match unread.iter_mut().find(|file| file.path == path) {
            Some(file) => file.names.extend(names),
            None => unread.push(Unread { names: names.collect(), path }),
        }
    }
}

/// The names in an entry like `MS Gothic & MS UI Gothic (TrueType)`, in small
/// letters.
fn names_in(entry: &str) -> impl Iterator<Item = String> {
    let entry = entry.rsplit_once(" (").map_or(entry, |(names, _)| names);
    entry.split(" & ").map(|name| name.trim().to_lowercase())
}

/// `mingliu` of `mingliu_mscs-extb`.
fn first_word(name: &str) -> &str {
    name.split([' ', '_', '-']).next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every family this machine has is found, and the face taken from it is
    /// the one that reading every font would have taken. The machine is
    /// whichever runs the test: a person's, with whatever they installed, and
    /// the clean one CI starts with.
    #[test]
    fn a_family_is_found_as_if_every_font_had_been_read() {
        let mut whole = Database::new();
        whole.load_system_fonts();
        assert!(whole.len() > 20, "this machine has no fonts to speak of");

        // Marlett is the shapes of the window buttons, and the one font Windows
        // keeps in the folder without listing it.
        let mut names: Vec<&String> = whole
            .faces()
            .flat_map(|face| &face.families)
            .map(|(name, _)| name)
            .filter(|name| *name != "Marlett")
            .collect();
        names.sort();
        names.dedup();
        // Those that send for the whole folder last, so that they do not
        // answer for the others.
        names.sort_by_key(|name| !name.is_ascii());

        let mut shelf = Shelf::listed();
        assert!(shelf.unread.len() > 20, "Windows' own list was not read");
        for name in names {
            assert_eq!(shelf.find(name).as_deref(), Some(name.as_str()));
            for weight in [Weight::LIGHT, Weight::NORMAL, Weight::BOLD] {
                let query = Query {
                    families: &[Family::Name(name)],
                    weight,
                    ..Query::default()
                };
                let taken = |database: &Database| {
                    let face = database.face(database.query(&query).expect("the family was found")).unwrap();
                    (face.post_script_name.clone(), face.weight, face.style, face.stretch)
                };
                assert_eq!(taken(&shelf.database), taken(&whole), "{name} at {}", weight.0);
            }
        }
    }

    /// The point of the list: a drawing in one family opens that family.
    #[test]
    fn only_the_files_asked_for_are_opened() {
        let mut shelf = Shelf::listed();
        let listed = shelf.unread.len();
        assert_eq!(shelf.find("arial").as_deref(), Some("Arial"), "a family is asked for in any case of letters");
        let read = listed - shelf.unread.len();
        assert!((1..=20).contains(&read), "{read} files of {listed} were opened for Arial");

        assert_eq!(shelf.find("No Such Family On Any Machine"), None);
        assert_eq!(shelf.find("  "), None);
        assert_eq!(listed - shelf.unread.len(), read, "a family nobody has was looked for in every font");
        assert!(!shelf.complete);
    }

    /// A character the chosen face has not got is drawn from a font that has
    /// it, and Windows' own choices are asked before the whole folder is.
    #[test]
    fn a_missing_character_comes_from_a_font_that_has_it() {
        let fonts = Installed::new();
        let drawn = |text: &str| {
            let svg =
                format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><text x="4" y="15" font-family="Courier New">{text}</text></svg>"##);
            let resolvers = resvg::usvg::Resolvers {
                font: &fonts,
                ..Default::default()
            };
            let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &Default::default(), &resolvers).expect("the document is sound");
            let mut pixmap = resvg::tiny_skia::Pixmap::new(40, 20).unwrap();
            resvg::render(&tree, Default::default(), &mut pixmap.as_mut());
            pixmap.take()
        };

        // The box a font draws for what it has not got, from a character no
        // font will ever have.
        let nothing = drawn("\u{FFFFF}");
        for has in ["\u{2713}", "\u{1F600}"] {
            let picture = drawn(has);
            assert!(picture.iter().any(|sample| *sample != 0), "{has} was not drawn");
            assert_ne!(picture, nothing, "{has} was drawn as a missing character");
        }
        // An emoji is drawn in its own colours, not the text's black, and with
        // a star before it as well.
        for text in ["\u{1F600}", "\u{2605}\u{1F600}"] {
            let coloured = drawn(text).as_chunks::<4>().0.iter().any(|pixel| pixel[0] > pixel[2].saturating_add(40));
            assert!(coloured, "{text} was drawn without the colours of the emoji");
        }
    }

    #[test]
    fn an_entry_names_every_face_in_its_file() {
        let names = |entry| names_in(entry).collect::<Vec<_>>();
        assert_eq!(names("Arial Bold (TrueType)"), ["arial bold"]);
        assert_eq!(
            names("MS Gothic & MS UI Gothic & MS PGothic (TrueType)"),
            ["ms gothic", "ms ui gothic", "ms pgothic"]
        );
        assert_eq!(names("Kept Without A Kind"), ["kept without a kind"]);
    }
}
