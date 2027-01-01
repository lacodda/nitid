//! Which icon inside the program is which format's.
//!
//! Read by `build.rs`, which puts `assets/file-icons/<name>.ico` into the
//! executables under its number, and by the installer, which tells Windows the
//! number. Nothing else belongs here: the build compiles this file by itself.

/// A format's name, as its ProgID and its picture carry it, and the number of
/// the icon.
///
/// **Neither ever changes.** The name is in the registry of every machine where
/// somebody chose nitid for the format, and Windows signs that choice against
/// it; the number is what Explorer has the picture cached under. A format that
/// goes takes both with it, and a new one gets the next number.
///
/// They start far above the program's own icon, number 1, because Windows takes
/// the lowest of them for the program.
pub const FILE_ICONS: [(&str, u16); 10] = [
    ("jpg", 101),
    ("png", 102),
    ("webp", 103),
    ("jxl", 104),
    ("heic", 105),
    ("avif", 106),
    ("svg", 107),
    ("gif", 108),
    ("bmp", 109),
    ("tif", 110),
];
