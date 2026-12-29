//! The drawings on the chrome's buttons and menus.
//!
//! Outlines in a 24-unit square, one stroke wide, the way the reference layout
//! draws them (ADR 0057). Up to v0.49 the toolbar was words and font glyphs:
//! the words ran out of room on any window narrower than a wide one, and the
//! glyphs came from whichever face carried them, each with its own weight and
//! its own idea of the middle.
//!
//! They are kept as the SVG they were drawn in and rastered by the same `resvg`
//! that opens an SVG file, once for each size in device pixels: an icon is a
//! mask, white with its coverage in the alpha, and the colour is laid on when
//! it is drawn. Nothing is rastered before something is about to show it, so a
//! window that opens without its toolbar pays for none of this.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use resvg::tiny_skia;
use resvg::usvg;

/// How wide the line is drawn, in the units of the 24-unit square.
const STROKE: f32 = crate::theme::dowel::icon::STROKE;

macro_rules! icons {
    ($($name:ident => $drawing:literal,)*) => {
        /// One drawing.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Icon {
            $($name,)*
        }

        impl Icon {
            /// Every icon there is, for the tests to walk.
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name,)*];

            /// What is inside the square.
            fn drawing(self) -> &'static str {
                match self {
                    $(Self::$name => $drawing,)*
                }
            }
        }
    };
}

icons! {
    Previous => r#"<path d="m15 18-6-6 6-6"/>"#,
    Next => r#"<path d="m9 18 6-6-6-6"/>"#,
    ZoomOut => r#"<circle cx="11" cy="11" r="7"/><path d="m21 21-5-5M8 11h6"/>"#,
    ZoomIn => r#"<circle cx="11" cy="11" r="7"/><path d="m21 21-5-5M8 11h6M11 8v6"/>"#,
    Fit => r#"<path d="M3 7V5a2 2 0 0 1 2-2h2M17 3h2a2 2 0 0 1 2 2v2M21 17v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2"/><rect x="7" y="8" width="10" height="8" rx="1"/>"#,
    Actual => r#"<path d="M5 8l2-1v10M17 8l2-1v10M12 9.5v.01M12 14.5v.01"/>"#,
    TurnLeft => r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#,
    TurnRight => r#"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"#,
    Backdrop => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M12 3v18M3 12h18"/><path d="M5 5h5v5H5zM14 14h5v5h-5z" fill="white" stroke="none"/>"#,
    Lock => r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#,
    Keep => r#"<circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>"#,
    Reject => r#"<circle cx="12" cy="12" r="9"/><path d="m15 9-6 6M9 9l6 6"/>"#,
    Marked => r#"<path d="M3 4h18l-7 8v6l-4 2v-8Z"/>"#,
    SideBySide => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M12 4v16"/>"#,
    Stacked => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 12h18"/>"#,
    Blink => r#"<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M4 16a2 2 0 0 1-1-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 1"/>"#,
    Info => r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.01"/>"#,
    Tones => r#"<path d="M3 20h18M6 20v-6M10 20V8M14 20V4M18 20v-9"/>"#,
    Clipping => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M3 12 12 3M3 21 21 3M12 21l9-9"/>"#,
    Pick => r#"<path d="m2 22 1-1h3l9-9"/><path d="M3 21v-3l9-9"/><path d="m15 6 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3Z"/>"#,
    Slideshow => r#"<path d="m6 4 14 8-14 8Z"/>"#,
    Shuffle => r#"<path d="m18 14 4 4-4 4M18 2l4 4-4 4M2 18h2c5 0 7-12 12-12h6M2 6h2c2 0 3.5 1.5 4.7 3.5M22 18h-6c-2 0-3.5-1.5-4.7-3.5"/>"#,
    Display => r#"<rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/>"#,
    Print => r#"<path d="M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2M6 9V3h12v6"/><rect x="6" y="14" width="12" height="7" rx="1"/>"#,
    FullScreen => r#"<path d="M8 3H5a2 2 0 0 0-2 2v3M21 8V5a2 2 0 0 0-2-2h-3M3 16v3a2 2 0 0 0 2 2h3M16 21h3a2 2 0 0 0 2-2v-3"/>"#,
    Settings => r#"<path d="M4 6h9M19 6h1M4 12h3M13 12h7M4 18h11M21 18h-1"/><circle cx="16" cy="6" r="3"/><circle cx="10" cy="12" r="3"/><circle cx="18" cy="18" r="3"/>"#,
    Keys => r#"<rect x="2" y="5" width="20" height="14" rx="2"/><path d="M6 9h.01M10 9h.01M14 9h.01M18 9h.01M6 13h.01M18 13h.01M9 15h6"/>"#,
    More => r#"<path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="3"/>"#,
    Sort => r#"<path d="m3 16 4 4 4-4M7 20V4M21 8l-4-4-4 4M17 4v16"/>"#,
    Ascending => r#"<path d="m5 12 7-7 7 7M12 19V5"/>"#,
    Descending => r#"<path d="M12 5v14M19 12l-7 7-7-7"/>"#,
    OpenWith => r#"<path d="M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#,
    Folder => r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>"#,
    CopyPath => r#"<path d="M9 17H7a5 5 0 0 1 0-10h2M15 7h2a5 5 0 0 1 0 10h-2M8 12h8"/>"#,
    Picture => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-5-5L5 21"/>"#,
    Delete => r#"<path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>"#,
    Check => r#"<path d="M20 6 9 17l-5-5"/>"#,
    Close => r#"<path d="M18 6 6 18M6 6l12 12"/>"#,
}

impl Icon {
    /// The icon as a mask: white, with how much of each pixel it covers in the
    /// alpha, `side` pixels square.
    ///
    /// `None` when the drawing cannot be parsed or the raster cannot be made,
    /// which a test rules out for every icon at every size the chrome uses.
    fn mask(self, side: u32) -> Option<egui::ColorImage> {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="white" stroke-width="{STROKE}" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
            self.drawing()
        );
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
        let mut pixmap = tiny_skia::Pixmap::new(side, side)?;
        let scale = side as f32 / 24.0;
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        // tiny-skia and egui both keep colours premultiplied, so the bytes go
        // across as they are.
        Some(egui::ColorImage::from_rgba_premultiplied([side as usize, side as usize], pixmap.data()))
    }
}

/// The icons already rastered, by drawing and size.
type Rastered = Arc<Mutex<HashMap<(Icon, u32), egui::TextureHandle>>>;

/// The texture of an icon `side` device pixels across, made the first time it
/// is asked for.
fn texture(context: &egui::Context, icon: Icon, side: u32) -> Option<egui::TextureId> {
    let id = egui::Id::unique("nitid.icons");
    let rastered = context.data_mut(|data| data.get_temp_mut_or_default::<Rastered>(id).clone());
    let mut rastered = rastered.lock().ok()?;
    if let Some(texture) = rastered.get(&(icon, side)) {
        return Some(texture.id());
    }
    let texture = context.load_texture(format!("icon {icon:?} {side}"), icon.mask(side)?, egui::TextureOptions::LINEAR);
    let id = texture.id();
    rastered.insert((icon, side), texture);
    Some(id)
}

/// Draw `icon`, `size` points square, in the middle of `within`.
///
/// Put on whole device pixels and rastered for exactly as many of them: an
/// outline a pixel wide that lands between two is drawn as two grey ones.
pub fn paint(ui: &egui::Ui, icon: Icon, size: f32, within: egui::Rect, colour: egui::Color32) {
    let scale = ui.ctx().pixels_per_point();
    let side = (size * scale).round().max(1.0);
    let Some(texture) = texture(ui.ctx(), icon, side as u32) else {
        return;
    };
    let size = egui::Vec2::splat(side / scale);
    let corner = within.center() - size / 2.0;
    let corner = egui::pos2((corner.x * scale).round() / scale, (corner.y * scale).round() / scale);
    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    ui.painter().image(texture, egui::Rect::from_min_size(corner, size), whole, colour);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sides an icon is rastered at: 12, 14 and 16 points at the scales
    /// Windows offers from 100% to 300%.
    const SIDES: [u32; 6] = [12, 16, 20, 24, 32, 48];

    /// Every icon draws something, at every size, and stays inside its square.
    ///
    /// A path mistyped by one letter is still a string: it parses to nothing,
    /// and the button is an empty box nobody notices until a screenshot does.
    /// The glyphs these replaced went that way for six versions.
    #[test]
    fn every_icon_draws_inside_its_square_at_every_size() {
        for icon in Icon::ALL {
            for side in SIDES {
                let mask = icon.mask(side).unwrap_or_else(|| panic!("{icon:?} was not drawn at {side}"));
                let covered: u32 = mask.pixels().iter().map(|pixel| u32::from(pixel.a())).sum();
                let whole = side * side * 255;
                assert!(covered * 100 > whole * 2, "{icon:?} is all but empty at {side}: {covered} of {whole}");
                assert!(covered * 100 < whole * 70, "{icon:?} is a filled block at {side}: {covered} of {whole}");
            }
            // The outermost ring at a generous size: a line running off the
            // square would be cut flat there.
            let mask = icon.mask(96).expect("drawn above");
            let edge = (0..96).flat_map(|at| [(at, 0), (at, 95), (0, at), (95, at)]);
            for (x, y) in edge {
                assert_eq!(mask.pixels()[y * 96 + x].a(), 0, "{icon:?} touches the edge of its square at {x},{y}");
            }
        }
    }

    /// No two icons are the same drawing: a line copied and not changed would
    /// give two buttons one face. The nearest two there are, the minus and the
    /// plus in the magnifying glass, are a stroke six pixels long apart.
    #[test]
    fn no_two_icons_look_alike() {
        for (index, icon) in Icon::ALL.iter().enumerate() {
            for other in &Icon::ALL[index + 1..] {
                let (a, b) = (icon.mask(24).expect("drawn"), other.mask(24).expect("drawn"));
                let apart: u32 = a.pixels().iter().zip(b.pixels()).map(|(a, b)| u32::from(a.a().abs_diff(b.a()))).sum();
                assert!(apart > 4 * 255, "{icon:?} and {other:?} are the same picture");
            }
        }
    }

    /// The colour is laid on when the icon is drawn, so the mask itself has
    /// none: every pixel is white under its own coverage.
    #[test]
    fn an_icon_is_a_white_mask() {
        for icon in Icon::ALL {
            for pixel in icon.mask(32).expect("drawn").pixels() {
                assert!(
                    pixel.r() == pixel.a() && pixel.g() == pixel.a() && pixel.b() == pixel.a(),
                    "{icon:?} carries a colour: {pixel:?}"
                );
            }
        }
    }
}
