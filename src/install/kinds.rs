//! The file types nitid registers: one for each format, with its own icon.
//!
//! Windows draws a file with the icon of the type it goes by, and that is the
//! ProgID of whatever opens it. Nothing said about the extension itself is
//! looked at: an icon under `.png`, or under the system's list for it, is not
//! drawn while a program is registered to open the file. So a picture that is
//! to look like a PNG has to be of a type of its own
//! (`docs/adr/0066-each-format-is-a-file-type-of-its-own.md`).

use std::path::Path;

use super::file_icons::FILE_ICONS;
use crate::format::Format;

/// What the names of the types start with. The vendor first, which is the
/// convention that keeps ProgIDs of different programs apart.
const PREFIX: &str = "lacodda.nitid.";

/// The one type every format went by up to v0.51.
///
/// Still written where it is found, because a person's choice of nitid is
/// signed by Windows against this name: without it their pictures would open in
/// something else. Not offered to anybody any more.
pub const BEFORE: &str = "lacodda.nitid.image";

/// A format as Windows is told of it.
pub struct Kind {
    /// The name its type is registered under.
    pub progid: String,
    /// What Explorer calls the file, in the *Type* column and on its tooltip.
    pub title: String,
    /// The number of its icon inside the executables.
    icon: u16,
    pub extensions: &'static [&'static str],
}

impl Kind {
    /// Where its icon is, the way the registry says it: a number with a minus
    /// is a resource of that number, one without would be counted from the
    /// first.
    pub fn icon_in(&self, exe: &Path) -> String {
        format!("\"{}\",-{}", exe.display(), self.icon)
    }
}

/// Every format nitid opens.
///
/// A format without an icon is left out here and fails the test below, rather
/// than an install.
pub fn all() -> impl Iterator<Item = Kind> {
    Format::ALL.iter().filter_map(|format| {
        let extensions = format.extensions();
        let (name, icon) = FILE_ICONS.iter().find(|(name, _)| extensions.first() == Some(name))?;
        Some(Kind {
            progid: format!("{PREFIX}{name}"),
            title: format!("{} image", format.name()),
            icon: *icon,
            extensions,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names out there, on machines nobody can reach. A new format is a new
    /// line; a changed line is somebody's choice of nitid undone.
    #[test]
    fn the_names_are_the_ones_already_out_there() {
        let said: Vec<String> = all().map(|kind| format!("{} {}", kind.progid, kind.icon)).collect();
        assert_eq!(
            said,
            [
                "lacodda.nitid.jpg 101",
                "lacodda.nitid.png 102",
                "lacodda.nitid.webp 103",
                "lacodda.nitid.jxl 104",
                "lacodda.nitid.heic 105",
                "lacodda.nitid.avif 106",
                "lacodda.nitid.svg 107",
                "lacodda.nitid.gif 108",
                "lacodda.nitid.bmp 109",
                "lacodda.nitid.tif 110",
            ]
        );
    }

    #[test]
    fn every_format_is_a_type_and_every_icon_a_formats() {
        assert_eq!(all().count(), Format::ALL.len(), "a format has no icon, and would not be registered at all");
        assert_eq!(FILE_ICONS.len(), Format::ALL.len(), "an icon belongs to no format");
        let extensions: Vec<&str> = all().flat_map(|kind| kind.extensions.iter().copied()).collect();
        assert_eq!(extensions, crate::image_source::supported_extensions());
    }

    /// Each size is drawn for itself, and is the picture of its own format.
    ///
    /// Ten sizes, because Explorer at 125 and 150 per cent asks for the odd
    /// ones and shrinks a neighbour when they are missing. Largest first, as
    /// the program's own icon has it.
    #[test]
    fn every_icon_has_every_size() {
        for (name, _) in FILE_ICONS {
            let path = format!("{}/assets/file-icons/{name}.ico", env!("CARGO_MANIFEST_DIR"));
            let ico = std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
            let entries = crate::icon::entries(&ico);
            let sizes: Vec<u32> = entries.iter().map(|entry| entry.size).collect();
            assert_eq!(sizes, [256, 128, 96, 64, 48, 40, 32, 24, 20, 16], "{name}");
            for entry in entries {
                let payload = &ico[entry.offset..entry.offset + entry.length];
                let picture = image::load_from_memory_with_format(payload, image::ImageFormat::Png)
                    .unwrap_or_else(|error| panic!("{name} at {}: {error}", entry.size))
                    .to_rgba8();
                assert_eq!(picture.dimensions(), (entry.size, entry.size), "{name}");
                let corner = picture.get_pixel(0, 0).0[3];
                let middle = picture.get_pixel(entry.size / 2, entry.size / 2).0[3];
                assert!(corner == 0 && middle == 255, "{name} at {} is not a shape on nothing", entry.size);
            }
        }
    }

    /// From 48 pixels on the format is written on it, so no two are alike.
    #[test]
    fn no_two_icons_are_the_same_where_there_is_room_for_the_name() {
        let drawn = |name: &str| {
            let ico = std::fs::read(format!("{}/assets/file-icons/{name}.ico", env!("CARGO_MANIFEST_DIR"))).expect("an icon");
            crate::icon::image_near(&ico, 48).expect("48 pixels").to_vec()
        };
        for (at, (one, _)) in FILE_ICONS.iter().enumerate() {
            for (other, _) in &FILE_ICONS[at + 1..] {
                assert_ne!(drawn(one), drawn(other), "{one} and {other}");
            }
        }
    }

    #[test]
    fn an_icon_is_named_by_its_number() {
        let png = all().find(|kind| kind.extensions == ["png"]).expect("png");
        assert_eq!(png.icon_in(Path::new(r"C:\a b\nitidw.exe")), r#""C:\a b\nitidw.exe",-102"#);
        assert_eq!(png.title, "PNG image");
    }
}
