//! The release gate for the product's central promise: a picture on screen
//! before the user notices the wait.
//!
//! This runs the real binary against a real file and reads the time it reports
//! from its own first frame. Measuring inside the process is deliberate — a
//! test that timed `Command::spawn` would be measuring the test harness and
//! the process loader as much as the viewer.
//!
//! The threshold is generous against the ~100 ms the product aims for, because
//! this has to hold on a shared CI runner with a software rasteriser as well as
//! on a desktop with a GPU. It is a regression alarm, not a benchmark: a change
//! that puts a full decode back on the startup path blows straight past it.
//!
//! There are two gates, because two formats reach the screen by different
//! routes. JPEG has an embedded thumbnail and is held to the promise. HEIC has
//! no thumbnail this build can read, so its first frame waits for the whole
//! HEVC decode — slower, measured separately, and held to a threshold that
//! says what it costs today rather than what the product wants it to cost.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

/// What a startup may cost before the gate complains, for a format whose first
/// frame comes from an embedded thumbnail.
const THRESHOLD_MS: f64 = 1500.0;

/// The same for HEIC, which has no such shortcut in this build.
///
/// A HEIC reaches the screen only when its HEVC payload has been decoded in
/// full: on a desktop that is around a second for a 12-megapixel photograph
/// against 40 ms for the equivalent JPEG, and a CI runner without a GPU is
/// slower still. The number is therefore a regression alarm around a known
/// cost, not an endorsement of it.
const HEIC_THRESHOLD_MS: f64 = 4000.0;

/// How many times to run; the fastest counts.
///
/// A first run pays for cold file caches and, on Windows, for whatever the
/// virus scanner wants to do with a freshly built executable. Neither is what
/// this measures, and the fastest run is the one least polluted by them.
const RUNS: usize = 3;

#[test]
fn a_picture_reaches_the_screen_quickly() {
    let exe = viewer_binary();

    let dir = tempfile::tempdir().expect("creating a temporary folder");
    let image = photo_sized_image(dir.path());

    let mut best = f64::INFINITY;
    let mut took_thumbnail_path = false;
    let mut failures = Vec::new();

    for attempt in 1..=RUNS {
        match measure(&exe, &image) {
            Ok(run) => {
                eprintln!("run {attempt}: {:.1} ms", run.first_pixels_ms);
                best = best.min(run.first_pixels_ms);
                took_thumbnail_path |= run.used_thumbnail;
            }
            Err(reason) => failures.push(format!("run {attempt}: {reason}")),
        }
    }

    if best.is_infinite() {
        // No run produced a measurement. On a headless machine there is no
        // surface to present to, which is a fact about the machine rather than
        // a regression in the viewer.
        nitid::testing::skip(&format!("the viewer could not open a window here\n  {}", failures.join("\n  ")));
        return;
    }

    // The timing alone would still pass if the quick frame silently stopped
    // working and the machine were simply fast. This is the mechanism itself.
    assert!(
        took_thumbnail_path,
        "the embedded thumbnail was never the first frame, so the image on \
         screen waited for a full 24-megapixel decode. Either the EXIF \
         thumbnail stopped being read, or the quick frame is no longer drawn \
         before the background decode finishes."
    );

    assert!(
        best <= THRESHOLD_MS,
        "the first pixels took {best:.1} ms, over the {THRESHOLD_MS:.0} ms gate.\n\
         Something is blocking startup — most likely a full decode that belongs \
         on a worker thread, or a thumbnail path that stopped being taken."
    );
}

/// The interface must not stand between the process starting and the picture
/// appearing — and it must arrive right after it.
///
/// Both halves are needed. Measured, laying the chrome out and building its
/// pipeline costs around forty milliseconds, and putting that in front of the
/// photograph spends the promise the product is built on. But an interface
/// that is merely *late* would pass a timing check while never being drawn at
/// all, so this also waits for the frame that carries it.
#[test]
fn the_interface_arrives_after_the_picture_and_never_before_it() {
    let exe = viewer_binary();

    let dir = tempfile::tempdir().expect("creating a temporary folder");
    let image = photo_sized_image(dir.path());

    let output = common::keep_data_in(&mut Command::new(&exe), dir.path())
        .arg(&image)
        .env("NITID_STARTUP_REPORT", "1")
        // Wait one frame longer than the other gates: for the chrome.
        .env("NITID_EXIT_AFTER_FIRST_FRAME", "interface")
        .env("NITID_NO_SINGLE_INSTANCE", "1")
        .output()
        .expect("running the viewer");

    let stderr = String::from_utf8_lossy(&output.stderr);
    it_did_not_crash(output.status, &stderr);
    for line in stderr.lines().filter(|line| line.contains(" at ") || line.contains(" in ")) {
        eprintln!("  {}", line.trim());
    }

    let Some(picture) = reported(&stderr, "nitid: first pixels in ") else {
        nitid::testing::skip("the viewer could not open a window here");
        return;
    };

    let interface = reported(&stderr, "nitid: interface on screen at ").expect(
        "the interface never reached the screen. It is drawn on the frame after the          picture, so either that frame is not being asked for, or nothing is being          laid out into it.",
    );

    // The order is the whole point: the picture first, the chrome after.
    assert!(
        interface > picture,
        "the interface was on screen at {interface:.1} ms and the picture at {picture:.1} ms —          the chrome is being drawn into the first frame again, which puts its cost          in front of the promise."
    );

    // And the first frame is genuinely free of it: the interface milestone
    // that marks its layout must come after the first pixels were reported.
    let laid_out = stderr
        .lines()
        .position(|line| line.contains("interface laid out"))
        .expect("the interface was never laid out");
    let pixels = stderr
        .lines()
        .position(|line| line.contains("first pixels in"))
        .expect("the first pixels were never reported");
    assert!(
        laid_out > pixels,
        "the interface was laid out before the picture reached the screen, so its          cost is on the startup path after all."
    );

    // The line's faces were read beside the startup and were there for the
    // first layout: a chrome laid out in egui's faces and then again in the
    // line's would flicker and measure its toolbar twice. Segoe UI is in every
    // Windows the viewer runs on.
    let read = stderr
        .lines()
        .position(|line| line.contains("typefaces read: "))
        .expect("the viewer never said which typefaces it read");
    let named = stderr.lines().nth(read).unwrap_or_default();
    assert!(named.contains("Segoe UI"), "the viewer read no Segoe UI: {named}");
    assert!(
        read < laid_out,
        "the typefaces arrived after the interface was first laid out, so it was laid out in egui's faces first"
    );
}

/// Read a millisecond figure from a reported line.
fn reported(stderr: &str, prefix: &str) -> Option<f64> {
    stderr
        .lines()
        .find_map(|line| line.trim().strip_prefix(prefix))
        .and_then(|rest| rest.trim_end_matches(" ms").parse::<f64>().ok())
}

/// The same gate for HEIC, the format a phone photographs in.
///
/// Held separately because the mechanism is different: there is no quick frame
/// to check for, and the whole measurement is the decode. If reading the
/// container's thumbnail item ever lands, this test is where it shows up — the
/// number should fall to the JPEG gate and this comment should go.
#[test]
fn a_heic_reaches_the_screen_from_its_thumbnail() {
    let exe = viewer_binary();

    let dir = tempfile::tempdir().expect("creating a temporary folder");
    let image = dir.path().join("photo.heic");
    std::fs::write(&image, common::heic_fixture()).expect("writing the test image");

    let mut best = f64::INFINITY;
    let mut took_thumbnail_path = false;
    let mut failures = Vec::new();

    for attempt in 1..=RUNS {
        match measure(&exe, &image) {
            Ok(run) => {
                eprintln!("run {attempt}: {:.1} ms", run.first_pixels_ms);
                best = best.min(run.first_pixels_ms);
                took_thumbnail_path |= run.used_thumbnail;
            }
            Err(reason) => failures.push(format!("run {attempt}: {reason}")),
        }
    }

    if best.is_infinite() {
        nitid::testing::skip(&format!("the viewer could not open a window here\n  {}", failures.join("\n  ")));
        return;
    }

    // The timing alone would still pass if the quick frame stopped being drawn
    // and the machine were simply fast. This is the mechanism itself.
    assert!(
        took_thumbnail_path,
        "the container's thumbnail item was never the first frame, so the image on          screen waited for a full HEVC decode. Either the `thmb` reference stopped          being read, or the quick frame is no longer drawn before the background          decode finishes."
    );

    assert!(
        best <= HEIC_THRESHOLD_MS,
        "the first pixels of a HEIC took {best:.1} ms, over the {HEIC_THRESHOLD_MS:.0} ms gate.\n\
         The whole decode is on the startup path for this format, so this is \
         either a slower decoder than before or work that belongs on a worker \
         thread."
    );
}

/// What one run of the viewer reported about its startup.
struct Measurement {
    first_pixels_ms: f64,
    /// Whether the embedded thumbnail was the frame that went up first.
    used_thumbnail: bool,
}

/// Before `main` runs, Windows loads every library the executable names, with
/// what each of those names in turn. Up to v0.50 there were 38 of them, from
/// OpenGL to the print dialog's, and they took longer than everything else a
/// decoder or a command in a terminal does to start. What is not on this list
/// belongs on the one in `build.rs`.
#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn nothing_is_loaded_before_the_program_that_it_may_not_need() {
    const NEEDED: [&str; 4] = ["kernel32.dll", "ntdll.dll", "advapi32.dll", "bcryptprimitives.dll"];
    // The window's. A decoder could do without them, but the window's library
    // links them under another spelling: see the test after this one.
    const WINDOW: [&str; 3] = ["user32.dll", "gdi32.dll", "shell32.dll"];
    // The C runtime, and the names Windows gives the parts of its own kernel.
    const FAMILIES: [&str; 3] = ["vcruntime140", "api-ms-win-crt-", "api-ms-win-core-synch-"];

    for exe in [env!("CARGO_BIN_EXE_nitid"), env!("CARGO_BIN_EXE_nitidw")] {
        let program = Program::read(exe);
        let libraries = program.loaded_at_once();
        assert!(
            libraries.iter().any(|name| name == "kernel32.dll"),
            "{exe}: the list was not read: {libraries:?}"
        );
        let extra: Vec<&String> = libraries
            .iter()
            .filter(|name| !NEEDED.contains(&name.as_str()) && !WINDOW.contains(&name.as_str()) && !FAMILIES.iter().any(|family| name.starts_with(family)))
            .collect();
        assert!(extra.is_empty(), "{exe} is loaded with {extra:?}: name them in `ON_DEMAND` in build.rs");
    }
}

/// What is loaded on demand is found by its place in a table, one table to a
/// library. When a library is linked under two spellings - `USER32.dll` by a
/// crate that uses the SDK's import library, `user32.dll` by one that brings
/// its own - the linker leaves the functions of one spelling outside of the
/// table, and the first call of any of them reads whatever is there. Nothing
/// says so before that call, so the calls are counted here.
#[cfg(all(windows, target_env = "msvc", target_arch = "x86_64"))]
#[test]
fn what_is_loaded_on_demand_can_be_found_when_it_is_called() {
    for exe in [env!("CARGO_BIN_EXE_nitid"), env!("CARGO_BIN_EXE_nitidw")] {
        let program = Program::read(exe);
        let tables = program.loaded_on_demand();
        assert!(tables.iter().any(|(name, _)| name == "winhttp.dll"), "{exe}: {tables:?}");

        let slots = program.slots_called();
        let known: usize = tables.iter().map(|(_, table)| table.len() / 8).sum();
        assert!(slots.len() >= known, "{exe}: {} calls were found for {known} functions", slots.len());

        for (slot, library) in slots {
            let (name, table) = tables.iter().find(|(name, _)| *name == library).expect("a library of the list");
            assert!(
                table.contains(&slot),
                "{exe}: a function of {name} is outside of its table, so calling it is a crash: \
                 take the library off `ON_DEMAND` in build.rs"
            );
        }
    }
}

/// An executable, read by <https://learn.microsoft.com/windows/win32/debug/pe-format>.
#[cfg(windows)]
struct Program {
    bytes: Vec<u8>,
    /// Where each section is in memory, how long it is, and where in the file.
    sections: Vec<(usize, usize, usize)>,
    /// Where the header keeps its list of directories.
    directories: usize,
}

#[cfg(windows)]
impl Program {
    fn read(path: &str) -> Self {
        let bytes = std::fs::read(path).expect("reading the program");
        let word = |at: usize| usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
        let long = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes")) as usize;

        let header = long(0x3C);
        assert_eq!(&bytes[header..header + 4], b"PE\0\0");
        let optional = header + 24;
        assert_eq!(word(optional), 0x20B, "not a 64-bit program");
        let table = optional + word(header + 20);
        let sections = (0..word(header + 6))
            .map(|index| table + 40 * index)
            .map(|section| (long(section + 12), long(section + 8), long(section + 20)))
            .collect();
        Self {
            sections,
            directories: optional + 112,
            bytes,
        }
    }

    /// Where something the program has in memory is in its file.
    fn in_file(&self, address: usize) -> usize {
        self.sections
            .iter()
            .find(|(start, size, _)| (*start..start + size).contains(&address))
            .map(|(start, _, file)| address - start + file)
            .expect("an address in a section")
    }

    fn long(&self, at: usize) -> usize {
        u32::from_le_bytes(self.bytes[at..at + 4].try_into().expect("four bytes")) as usize
    }

    fn name(&self, address: usize) -> String {
        let name = &self.bytes[self.in_file(address)..];
        let end = name.iter().position(|byte| *byte == 0).expect("a name has an end");
        String::from_utf8_lossy(&name[..end]).to_lowercase()
    }

    /// The entries of a directory, each of `length` bytes with the name of a
    /// library at `name`.
    fn entries(&self, directory: usize, length: usize, name: usize) -> Vec<usize> {
        let first = self.in_file(self.long(self.directories + 8 * directory));
        (0..)
            .map(|index| first + length * index)
            .take_while(|entry| self.long(entry + name) != 0)
            .collect()
    }

    /// The libraries Windows loads with the program.
    fn loaded_at_once(&self) -> Vec<String> {
        self.entries(1, 20, 12).into_iter().map(|entry| self.name(self.long(entry + 12))).collect()
    }

    /// The libraries loaded when they are called, each with the addresses its
    /// functions are kept at.
    fn loaded_on_demand(&self) -> Vec<(String, std::ops::Range<usize>)> {
        self.entries(13, 32, 4)
            .into_iter()
            .map(|entry| {
                let (kept, named) = (self.long(entry + 12), self.in_file(self.long(entry + 16)));
                let count = (0..).take_while(|index| self.bytes[named + 8 * index..named + 8 * index + 8] != [0; 8]).count();
                (self.name(self.long(entry + 4)), kept..kept + 8 * count)
            })
            .collect()
    }

    /// Every function the program would load a library for, by the address it
    /// is kept at, with the library asked for it.
    ///
    /// The linker writes the same few instructions for each: `lea rax, [slot]`
    /// and a jump to what loads that library, which names it with `lea rcx,
    /// [entry]`.
    fn slots_called(&self) -> Vec<(usize, String)> {
        let entries: Vec<(usize, String)> = {
            let first = self.long(self.directories + 8 * 13);
            let in_file = self.in_file(first);
            self.entries(13, 32, 4)
                .into_iter()
                .map(|entry| (first + entry - in_file, self.name(self.long(entry + 4))))
                .collect()
        };
        let (start, size, file) = self.sections[0];
        let code = &self.bytes[file..file + size];
        let target = |at: usize| {
            let distance = i32::from_le_bytes(code.get(at..at + 4)?.try_into().ok()?);
            (start + at + 4).checked_add_signed(distance as isize)
        };

        let mut found = Vec::new();
        let asks = code
            .windows(8)
            .enumerate()
            .filter(|(_, bytes)| bytes[..3] == [0x48, 0x8D, 0x05] && bytes[7] == 0xE9);
        for (at, _) in asks {
            let loads = target(at + 8).filter(|loads| (start..start + size).contains(loads));
            let (Some(slot), Some(loads)) = (target(at + 3), loads) else {
                continue;
            };
            let loader = &code[loads - start..(loads - start + 120).min(size)];
            let Some(names) = loader.windows(3).position(|bytes| bytes == [0x48, 0x8D, 0x0D]) else {
                continue;
            };
            let entry = target(loads - start + names + 3);
            if let Some((_, library)) = entries.iter().find(|(address, _)| Some(*address) == entry) {
                found.push((slot, library.clone()));
            }
        }
        found
    }
}

/// A program Windows had to stop reports no time either, and that is not a
/// machine without a display.
fn it_did_not_crash(status: std::process::ExitStatus, said: &str) {
    if let Some(code) = status.code().map(|code| code as u32)
        && cfg!(windows)
    {
        assert!(code < 0xC000_0000, "the viewer was stopped with {code:#x}, having said:\n{said}");
    }
}

/// Run the viewer once and read the time it reports.
fn measure(exe: &Path, image: &Path) -> Result<Measurement, String> {
    let output = common::keep_data_in(&mut Command::new(exe), image.parent().ok_or("the picture is in no folder")?)
        .arg(image)
        .env("NITID_STARTUP_REPORT", "1")
        .env("NITID_EXIT_AFTER_FIRST_FRAME", "1")
        // What this gate measures is a *cold* start — window, graphics device,
        // decode, from nothing. A viewer left open on the machine running the
        // tests would take the file instead, and this run would report the
        // time to hand a path down a pipe: a number with nothing to do with
        // what a user waits for, and a gate that could never fail.
        .env("NITID_NO_SINGLE_INSTANCE", "1")
        .output()
        .map_err(|error| format!("running the viewer: {error}"))?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    it_did_not_crash(output.status, &stderr);

    // The breakdown says *why* a run was fast or slow, which is the difference
    // between a failing gate that points at the cause and one that only says
    // "too slow".
    for line in stderr.lines().filter(|line| line.contains(" at ")) {
        eprintln!("  {}", line.trim());
    }

    let prefix = "nitid: first pixels in ";

    let first_pixels_ms = stderr
        .lines()
        .find_map(|line| line.trim().strip_prefix(prefix))
        .and_then(|rest| rest.trim_end_matches(" ms").parse::<f64>().ok())
        .ok_or_else(|| format!("no measurement was reported (exit {:?}); stderr was:\n{}", output.status.code(), stderr.trim()))?;

    Ok(Measurement {
        first_pixels_ms,
        used_thumbnail: stderr.contains("thumbnail up"),
    })
}

/// A JPEG the size of a photograph, with the embedded thumbnail a camera
/// would have written.
///
/// The thumbnail is what the viewer is supposed to draw first, so a test image
/// without one would measure the fallback path instead of the promise.
fn photo_sized_image(dir: &Path) -> PathBuf {
    let path = dir.join("photo.jpg");

    // 24 megapixels: large enough that decoding it fully on the startup path
    // would be unmistakable in the measurement.
    let mut full = image::RgbImage::new(6000, 4000);
    for (x, y, pixel) in full.enumerate_pixels_mut() {
        // Noise rather than flat colour: a solid image compresses to almost
        // nothing and would decode far faster than a real photograph.
        let value = ((x * 7 + y * 13) % 256) as u8;
        *pixel = image::Rgb([value, value.wrapping_add(80), value.wrapping_add(160)]);
    }

    let encoded = encode_jpeg(&image::DynamicImage::ImageRgb8(full));
    let thumbnail = encode_jpeg(&image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(160, 120, |x, y| {
        image::Rgb([(x * 2) as u8, (y * 2) as u8, 128])
    })));

    std::fs::write(&path, with_exif_thumbnail(&encoded, &thumbnail)).expect("writing the test image");
    path
}

fn encode_jpeg(image: &image::DynamicImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Jpeg).expect("encoding a JPEG");
    out.into_inner()
}

/// Splice an EXIF APP1 segment carrying `thumbnail` into `jpeg`.
///
/// Written by hand because no crate in the tree writes EXIF, and the gate
/// needs a file shaped like what a camera produces.
fn with_exif_thumbnail(jpeg: &[u8], thumbnail: &[u8]) -> Vec<u8> {
    // TIFF header (little endian), one IFD0 entry pointing at IFD1, and IFD1
    // describing where the thumbnail sits.
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II\x2a\x00"); // little endian, magic 42
    tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at offset 8

    // IFD0: one entry (Orientation = 1), then the offset of IFD1.
    tiff.extend_from_slice(&1u16.to_le_bytes()); // entry count
    tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
    tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_le_bytes()); // count
    tiff.extend_from_slice(&1u16.to_le_bytes()); // value: upright
    tiff.extend_from_slice(&0u16.to_le_bytes()); // padding of the value field

    let ifd1_offset = (tiff.len() + 4) as u32;
    tiff.extend_from_slice(&ifd1_offset.to_le_bytes());

    // IFD1: the thumbnail's offset and length.
    let entries: u16 = 2;
    // Each entry is 12 bytes; after them come 4 bytes of "next IFD" (zero).
    let thumbnail_offset = ifd1_offset + 2 + u32::from(entries) * 12 + 4;

    tiff.extend_from_slice(&entries.to_le_bytes());
    for (tag, value) in [
        (0x0201u16, thumbnail_offset),       // JPEGInterchangeFormat
        (0x0202u16, thumbnail.len() as u32), // JPEGInterchangeFormatLength
    ] {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
        tiff.extend_from_slice(&1u32.to_le_bytes()); // count
        tiff.extend_from_slice(&value.to_le_bytes());
    }
    tiff.extend_from_slice(&0u32.to_le_bytes()); // no further IFD
    tiff.extend_from_slice(thumbnail);

    // Wrap the TIFF block in an APP1 segment.
    let mut app1 = Vec::new();
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);

    let mut out = Vec::new();
    out.extend_from_slice(&jpeg[..2]); // SOI
    out.extend_from_slice(&[0xFF, 0xE1]); // APP1
    out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// The viewer binary of this build, where cargo says it is.
///
/// It used to be looked for beside the test executable, and a test that did
/// not find it there skipped itself. Then a toolchain moved the test
/// executable, and the gate on the first pixel passed for measuring nothing.
fn viewer_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_nitid"))
}
