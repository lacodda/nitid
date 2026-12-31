//! The window as it looks, held to pictures somebody has looked at.
//!
//! The rest of the suite asks the interface questions: is the cross inside the
//! window, is the sheet opaque, does the arrow have a glyph. Each was written
//! after a defect an eye had found, and none finds the next one. This draws
//! whole frames — the picture through the image shader, the interface over it,
//! by the code a window's frame runs — and compares them with the ones in
//! `tests/looks`.
//!
//! A look that changed on purpose is approved by drawing it again and looking
//! at it before the commit:
//!
//! ```text
//! NITID_BLESS=1 cargo test --lib looks
//! ```
//!
//! What is drawn does not depend on the machine: the device is Windows' own
//! software renderer, the faces are the ones egui carries, and nothing on
//! screen is a clock, a version or a path of this computer.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::config::{Appearance, Chrome, Config};
use crate::gpu::stage::Stage;
use crate::image_source::{DecodedImage, Depth};
use crate::interface::tests as told;
use crate::interface::{Interface, Status};

/// How far a channel may be from the approved one, in 255ths, before the pixel
/// counts as another: the rounding of one Windows' renderer against the next.
const ROUNDING: u8 = 4;

/// One look: a window, what is known about the picture in it, and what has
/// been opened.
struct Look {
    name: &'static str,
    /// In points.
    window: (u32, u32),
    /// Pixels to a point, as the display's scale in Windows says.
    scale: f32,
    theme: egui::Theme,
    chrome: Chrome,
    status: Status,
    open: fn(&mut Interface),
    /// A control to press once everything is up.
    press: Option<&'static str>,
}

/// An ordinary look, for the others to differ from.
fn look(name: &'static str, status: Status) -> Look {
    Look {
        name,
        window: (1280, 800),
        scale: 1.0,
        theme: egui::Theme::Dark,
        chrome: Chrome::Always,
        status,
        open: |_| {},
        press: None,
    }
}

fn looks() -> Vec<Look> {
    let everything_about_it = || Status {
        histogram: Some(told::counted_histogram()),
        thumbnail: told::mapped((0.0, 0.0, 1.0, 1.0)).thumbnail,
        visible: (0.25, 0.25, 0.75, 0.75),
        ..told::photographed()
    };
    let panels: fn(&mut Interface) = |interface| {
        interface.toggle_info();
        interface.toggle_histogram();
    };
    vec![
        look("start", told::start_screen(5)),
        look("picture", told::status()),
        Look {
            open: panels,
            ..look("panels", everything_about_it())
        },
        Look {
            theme: egui::Theme::Light,
            open: panels,
            ..look("panels-light", everything_about_it())
        },
        // The laptop's window at 150%, too narrow for the whole bar.
        Look {
            window: (853, 533),
            scale: 1.5,
            press: Some(crate::interface::MORE),
            ..look("narrow-menu", told::status())
        },
        Look {
            open: Interface::toggle_settings,
            ..look("settings", told::status())
        },
        Look {
            window: (640, 480),
            theme: egui::Theme::Light,
            open: Interface::toggle_settings,
            ..look("settings-small-light", told::status())
        },
        Look {
            open: Interface::toggle_keys,
            ..look("keys", told::status())
        },
        Look {
            open: Interface::toggle_histogram,
            ..look(
                "crop",
                Status {
                    histogram: Some(told::counted_histogram()),
                    ..told::status_cropping(egui::Rect::from_min_max(egui::pos2(340.0, 200.0), egui::pos2(900.0, 620.0)), None)
                },
            )
        },
        Look {
            open: |interface| interface.begin_save("photo.jpg", false, true),
            ..look("save", told::status())
        },
        look(
            "eyedropper",
            Status {
                picking: true,
                reading: Some(told::converted_reading()),
                ..told::status()
            },
        ),
    ]
}

/// Bands of colour, and a corner with nothing in it for the backdrop to show
/// through.
fn picture() -> DecodedImage {
    const BANDS: [[u8; 3]; 8] = [
        [196, 64, 52],
        [214, 140, 48],
        [206, 190, 74],
        [92, 158, 84],
        [70, 140, 172],
        [66, 82, 160],
        [128, 72, 146],
        [200, 200, 200],
    ];
    let (width, height) = (800u32, 600u32);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let [red, green, blue] = BANDS[(x / 100) as usize];
            let there = if x >= 600 && y >= 450 { 0 } else { 255 };
            pixels.extend_from_slice(&[red, green, blue, there]);
        }
    }
    DecodedImage {
        width,
        height,
        pixels,
        depth: Depth::Eight,
    }
}

/// A look on its way: laid out until egui has nothing left to finish, which is
/// when the viewer stops drawing too.
struct Showing<'a> {
    look: &'a Look,
    interface: Interface,
    config: Config,
    frames: u32,
    /// The frame laid out last, and the textures of all of them.
    jobs: Vec<egui::ClippedPrimitive>,
    textures: egui::TexturesDelta,
}

impl Showing<'_> {
    fn settle(&mut self, mut events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
        for _ in 0..20 {
            let (told, unfinished) = self.frame(std::mem::take(&mut events));
            if !unfinished {
                return told;
            }
        }
        panic!("{}: egui never stopped asking for frames", self.look.name);
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> (egui::accesskit::TreeUpdate, bool) {
        self.interface.context().enable_accesskit();
        let (width, height) = self.look.window;
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, height as f32))),
            // A clock of its own: a caret blinks by it.
            time: Some(f64::from(self.frames) / 60.0),
            system_theme: Some(self.look.theme),
            events,
            ..Default::default()
        };
        self.frames += 1;
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(self.look.scale);

        let (mut output, _, _) = self.interface.layout(raw, &self.look.status, &mut self.config, Instant::now());
        let unfinished = output.viewport_output.values().any(|viewport| viewport.repaint_delay.is_zero());
        self.jobs = self.interface.context().tessellate(output.shapes, output.pixels_per_point);
        self.textures.append(std::mem::take(&mut output.textures_delta));
        let told = output
            .platform_output
            .accesskit_update
            .take()
            .expect("the frame said nothing to a screen reader");
        (told, unfinished)
    }
}

/// The frame a look settles on.
fn drawn(stage: &mut Stage, look: &Look) -> image::RgbImage {
    let mut config = Config::default();
    config.appearance = Appearance {
        toolbar: look.chrome,
        status_line: Chrome::Always,
        ..config.appearance
    };
    let mut interface = Interface::alike_everywhere(config.appearance);
    (look.open)(&mut interface);
    let size = (look.window.0, look.window.1);
    let pixels = |points: u32| (points as f32 * look.scale).round() as u32;
    let mut showing = Showing {
        look,
        interface,
        config,
        frames: 0,
        jobs: Vec::new(),
        textures: egui::TexturesDelta::default(),
    };

    // The pointer is over the picture, so nothing on the bar is hovered.
    let away = egui::pos2(size.0 as f32 / 2.0, size.1 as f32 - 60.0);
    let told = showing.settle(vec![egui::Event::PointerMoved(away)]);
    if let Some(name) = look.press {
        let at = told::centre_of(&told, name).unwrap_or_else(|| panic!("{}: no {name:?} to press", look.name));
        showing.settle(vec![egui::Event::PointerMoved(at)]);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        showing.settle(vec![button(true), button(false)]);
    }
    let mut window = stage.window((pixels(size.0), pixels(size.1)), &picture());
    let drawn = window.look(&showing.jobs, &showing.textures, look.scale);
    // egui panics over textures nobody took.
    showing.textures.clear();
    drawn
}

/// Written as small as the format goes: these are kept in the repository.
fn write(frame: &image::RgbImage, path: &Path) {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};

    let file = std::fs::File::create(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let small = PngEncoder::new_with_quality(std::io::BufWriter::new(file), CompressionType::Best, FilterType::Adaptive);
    frame.write_with_encoder(small).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

/// Where two frames differ: how many pixels, and the box around them.
fn difference(approved: &image::RgbImage, drawn: &image::RgbImage) -> Option<(usize, (u32, u32, u32, u32))> {
    let mut found: Option<(usize, (u32, u32, u32, u32))> = None;
    for (x, y, now) in drawn.enumerate_pixels() {
        let before = approved.get_pixel(x, y);
        if now.0.iter().zip(before.0).all(|(now, before)| now.abs_diff(before) <= ROUNDING) {
            continue;
        }
        let (count, (left, top, right, bottom)) = found.unwrap_or((0, (x, y, x, y)));
        found = Some((count + 1, (left.min(x), top.min(y), right.max(x), bottom.max(y))));
    }
    found
}

fn tree(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// Every look is the one that was approved.
#[test]
fn the_window_looks_the_way_it_was_approved() {
    let Some(mut stage) = Stage::new() else {
        panic!("Windows has no software renderer here, and it is in every Windows");
    };
    let bless = std::env::var_os("NITID_BLESS").is_some_and(|value| value != "0");
    let kept = tree("target/looks");
    let mut wrong = Vec::new();
    for look in looks() {
        let now = drawn(&mut stage, &look);
        let approved = tree(&format!("tests/looks/{}.png", look.name));
        if bless {
            write(&now, &approved);
            continue;
        }
        let said = match image::open(&approved) {
            Err(error) => format!("nothing approved to hold it to ({error})"),
            Ok(before) => {
                let before = before.into_rgb8();
                if before.dimensions() != now.dimensions() {
                    format!("{:?} now and {:?} when approved", now.dimensions(), before.dimensions())
                } else if let Some((count, (left, top, right, bottom))) = difference(&before, &now) {
                    format!("{count} pixels differ, between ({left}, {top}) and ({right}, {bottom})")
                } else {
                    continue;
                }
            }
        };
        std::fs::create_dir_all(&kept).expect("making target/looks");
        write(&now, &kept.join(format!("{}.png", look.name)));
        wrong.push(format!("{}: {said}", look.name));
    }
    assert!(
        wrong.is_empty(),
        "the window does not look the way it was approved:\n  {}\n\nThe frames drawn now are in {}. If the change was meant, look at them, then\nNITID_BLESS=1 cargo test --lib looks",
        wrong.join("\n  "),
        kept.display()
    );
}

/// The comparison sees a mark the size of the smallest thing on screen, and
/// lets the rounding of a renderer through.
#[test]
fn a_missing_cross_is_a_difference_and_rounding_is_not() {
    let approved = image::RgbImage::from_pixel(64, 64, image::Rgb([40, 44, 52]));
    let mut rounded = approved.clone();
    rounded.pixels_mut().for_each(|pixel| pixel.0[1] += ROUNDING);
    assert_eq!(difference(&approved, &rounded), None);

    let mut crossed = approved.clone();
    for step in 0..9 {
        crossed.put_pixel(20 + step, 30 + step, image::Rgb([200, 200, 200]));
    }
    assert_eq!(difference(&approved, &crossed), Some((9, (20, 30, 28, 38))));
}
