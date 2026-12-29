//! How the interface looks: the lacodda line's tokens, and the few colours that
//! are nitid's own for a reason.
//!
//! The colours of the chrome — the bars, the panels, the dialogs, the toasts —
//! are dowel's, resolved for nitid's accent. dowel publishes them as a Rust
//! file of its own, `assets/dowel/nitid.rs`, copied from a `dowel-ui` release
//! byte for byte and included below as it is (ADR 0052). Nothing in
//! `interface.rs` names a colour by its numbers: it asks this module, and a
//! test holds it to that. That is what makes the next dowel release a file
//! copy rather than a hunt through five thousand lines for the one grey that
//! was typed by hand.
//!
//! Two kinds of colour are deliberately *not* tokens, and they live here too so
//! that the exception has one address:
//!
//! - **Marks drawn on the photograph** — the crop frame, the frame on the
//!   minimap, the eyedropper's centre. They have to read against any picture,
//!   light or dark, so they are black and white paired, the way a camera's
//!   focus frame is; a themed colour would vanish into a photograph of its own
//!   hue.
//! - **Colours that belong to the data** — the three channels of the histogram
//!   are red, green and blue because that is what they measure, and a product
//!   accent there would be a lie about the file.
//!
//! The scene behind the picture is not here at all: it is the renderer's
//! (`gpu::SCENE`), a near-black that is the same in both themes. A light
//! ground, or a tint of the accent, under a photograph would shift how its
//! colours are judged, and honest colour is the one promise this product makes
//! before any other.

use egui::{Color32, CornerRadius, Stroke};

/// The tokens, as dowel wrote them for nitid.
///
/// The whole vocabulary, not the part in use today: a step nitid does not draw
/// yet is still dowel's, and a file trimmed to match the interface would stop
/// being the one dowel published.
///
/// The file asks for two things to be defined where it is included: the type
/// a colour is, and how one is made from four bytes. Here a colour is egui's,
/// straight, unmultiplied sRGB as dowel's palettes are written.
#[allow(dead_code)]
pub mod dowel {
    /// A colour as the palettes hold it.
    pub type Color = egui::Color32;

    /// A colour from its straight sRGB bytes and alpha.
    const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        egui::Color32::from_rgba_unmultiplied_const(r, g, b, a)
    }

    include!("../assets/dowel/nitid.rs");
}

pub use dowel::Palette;

/// How much contrast the system asks the chrome for.
///
/// dowel resolves every palette twice: as drawn, and for a reader who has
/// asked Windows for more contrast. Kept in egui's own memory beside the
/// theme it modifies, so that the palette a widget asks for and the visuals
/// egui draws it with come from one answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Contrast {
    /// The palettes as dowel draws them.
    #[default]
    Standard,
    /// A contrast theme is on in Windows: lines, edges and secondary text
    /// are taken from dowel's `*_CONTRAST_MORE` palettes.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only Windows has a contrast theme to read"))]
    More,
}

impl Contrast {
    /// What Windows is asking for now.
    ///
    /// A contrast theme (Settings, Accessibility, Contrast themes) is the one
    /// switch Windows has for this: the browsers answer `prefers-contrast:
    /// more` from the same flag, which is where dowel's palettes are meant to
    /// apply. Cheap enough to ask whenever the window comes back to the front,
    /// which is how a change made in Settings is noticed.
    pub fn of_system() -> Self {
        #[cfg(windows)]
        {
            use windows::Win32::UI::Accessibility::HIGHCONTRASTW;
            use windows::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
            let mut high = HIGHCONTRASTW {
                cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
                ..Default::default()
            };
            // SAFETY: the structure is the one SPI_GETHIGHCONTRAST fills, its
            // size is set as the call requires, and it outlives the call.
            let asked = unsafe {
                SystemParametersInfoW(
                    SPI_GETHIGHCONTRAST,
                    high.cbSize,
                    Some((&raw mut high).cast()),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            };
            // A failed question leaves the chrome as dowel draws it: the
            // contrast palettes are for a reader who asked, and nobody asked.
            if asked.is_ok() {
                return Self::from_flags(high.dwFlags.0);
            }
        }
        Self::Standard
    }

    /// The answer, from the flags `HIGHCONTRASTW` carries.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only Windows has a contrast theme to read"))]
    fn from_flags(flags: u32) -> Self {
        if flags & HIGH_CONTRAST_ON != 0 { Self::More } else { Self::Standard }
    }

    /// The dark and the light palette this contrast draws in.
    pub fn palettes(self) -> (&'static Palette, &'static Palette) {
        match self {
            Self::Standard => (&dowel::DARK, &dowel::LIGHT),
            Self::More => (&dowel::DARK_CONTRAST_MORE, &dowel::LIGHT_CONTRAST_MORE),
        }
    }
}

/// `HCF_HIGHCONTRASTON`: the contrast theme is on, rather than only available.
/// Spelled out so the answer can be read on any system the tests run on.
#[cfg_attr(not(windows), allow(dead_code, reason = "only Windows has a contrast theme to read"))]
const HIGH_CONTRAST_ON: u32 = 0x1;

/// Where the contrast the visuals were made for is kept in egui's memory.
fn contrast_id() -> egui::Id {
    egui::Id::unique("nitid.theme.contrast")
}

/// The contrast the context's visuals were made for.
pub fn contrast(context: &egui::Context) -> Contrast {
    context.data(|data| data.get_temp(contrast_id())).unwrap_or_default()
}

/// The palette the interface is drawn in right now.
///
/// Read from the context rather than passed about: egui already knows which
/// theme it is in (it follows the system through `egui-winit`), and `apply`
/// left the contrast beside it, so a second flag carried elsewhere could only
/// disagree with them.
pub fn palette(ui: &egui::Ui) -> &'static Palette {
    palette_of(ui.ctx())
}

/// The same, where there is no `Ui` yet: the frame a popup is drawn on is made
/// before the popup is.
pub fn palette_of(context: &egui::Context) -> &'static Palette {
    let (dark, light) = contrast(context).palettes();
    if context.theme() == egui::Theme::Dark { dark } else { light }
}

/// How far off the picture something floats: a menu, or a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lift {
    Raise,
    Float,
}

/// The shadow under something that floats.
///
/// dowel draws two shadows under each, a near one and a far one; egui draws
/// one, so this is the far one, which is the one that says "above". Black in
/// the dark, and in the light the violet-grey dowel shades with.
pub fn shadow(context: &egui::Context, lift: Lift) -> egui::Shadow {
    let dark = context.theme() == egui::Theme::Dark;
    let (drop, blur) = match (lift, dark) {
        (Lift::Raise, true) => (8, 20),
        (Lift::Raise, false) => (10, 30),
        (Lift::Float, true) => (18, 44),
        (Lift::Float, false) => (24, 60),
    };
    let color = match (lift, dark) {
        (Lift::Raise, true) => Color32::from_rgba_unmultiplied_const(0, 0, 0, 92),
        (Lift::Float, true) => Color32::from_rgba_unmultiplied_const(0, 0, 0, 107),
        (Lift::Raise, false) => Color32::from_rgba_unmultiplied_const(30, 24, 38, 36),
        (Lift::Float, false) => Color32::from_rgba_unmultiplied_const(30, 24, 38, 46),
    };
    egui::Shadow {
        offset: [0, drop],
        blur,
        spread: 0,
        color,
    }
}

/// Nothing at all: what a control at rest stands on.
pub const CLEAR: Color32 = Color32::TRANSPARENT;

/// The line between two pictures being compared.
pub const BETWEEN: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 71);

/// What the window is dimmed with behind a dialog that waits for an answer:
/// the reference layout's 55% of black, as it has to be written for a GPU to
/// dim as much as a browser does (see [`over_picture`]).
pub const SCRIM: Color32 = Color32::from_rgba_unmultiplied_const(0, 0, 0, 212);

/// How opaque the chrome is where it lies over the photograph.
///
/// dowel's `raise` is opaque because a card on a web page lies on the page.
/// nitid's panels lie on a picture, and a little of the picture showing
/// through is what keeps the chrome reading as "over this" rather than "instead
/// of this". The value is the reference layout's, 94%; dowel has no token for a
/// surface over content yet — lyrid made the same one by hand, and this is the
/// second, which is the line's rule for when it becomes a token.
const OVER_PICTURE: f32 = 0.94;

/// A surface of the chrome, as it is laid over the photograph.
///
/// The share is a browser's, and a browser blends the numbers a colour is
/// written in. The window's surface is blended in light, where six parts in a
/// hundred of a white sky are brighter than the whole of a dark panel: written
/// as it stands, 94% let a sunset through the Info panel and its words were
/// read against it. So a dark surface is given the opacity that leaves of a
/// white picture what the browser's would. A light one needs nothing: over a
/// black picture the two come to the same.
pub fn over_picture(colour: Color32) -> Color32 {
    let light = |value: f32| egui::ecolor::linear_f32_from_gamma_u8((value * 255.0).round() as u8);
    let [r, g, b, _] = colour.to_srgba_unmultiplied();
    let level = (f32::from(r) + f32::from(g) + f32::from(b)) / (3.0 * 255.0);
    let opacity = if level < 0.5 {
        1.0 - (light(OVER_PICTURE * level + (1.0 - OVER_PICTURE)) - light(level))
    } else {
        OVER_PICTURE
    };
    Color32::from_rgba_unmultiplied(r, g, b, (opacity * 255.0).round() as u8)
}

/// The fill of a bar or a panel: dowel's raised surface, over the picture.
pub fn panel(ui: &egui::Ui) -> Color32 {
    over_picture(palette(ui).raise)
}

/// A corner of one of dowel's radius steps, which it gives in fractional
/// points; egui rounds a corner to whole ones.
pub const fn corner(radius: f32) -> CornerRadius {
    CornerRadius::same((radius + 0.5) as u8)
}

/// The corner of a floating panel: dowel's `lg`, the radius of a card.
pub const PANEL_RADIUS: CornerRadius = corner(dowel::radius::LG);

/// A colour with its alpha scaled, for something fading in or out.
pub fn faded(colour: Color32, opacity: f32) -> Color32 {
    colour.gamma_multiply(opacity.clamp(0.0, 1.0))
}

/// The light half of a mark on the photograph.
pub const MARK: Color32 = Color32::WHITE;

/// The dark half, drawn around the light one so the pair reads on any pixel.
pub const MARK_EDGE: Color32 = Color32::from_rgba_unmultiplied_const(0, 0, 0, 160);

/// A guide inside a mark: the thirds of the crop frame. Present, not loud.
pub const MARK_GUIDE: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 90);

/// What dims the part of the picture a mark says is not chosen.
pub const SHADE: Color32 = Color32::from_rgba_unmultiplied_const(0, 0, 0, 132);

/// An image drawn as it is: the tint egui multiplies a texture by, left alone.
pub const UNTINTED: Color32 = Color32::WHITE;

/// A pixel of the picture, shown as itself: a swatch or a cell of the
/// eyedropper's neighbourhood. The file's colour, not the interface's.
pub fn pixel([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// How bright a histogram channel is where it is present, and where it is
/// not. The floor is not zero: a band with one channel in it still has to read
/// as a column against the plot's ground.
const CHANNEL_ON: u8 = 235;
const CHANNEL_OFF: u8 = 30;

/// The colour of one band of a histogram column: the channels present in it,
/// added.
///
/// This is what stops the plot from being a picture of whichever channel was
/// painted last. All three present is white — a neutral picture reads as one
/// grey shape — and any two make the secondary between them, so a cast shows
/// as the colour of the channels that are *missing* from a band.
pub fn channels(lit: [bool; 3]) -> Color32 {
    let level = |on: bool| if on { CHANNEL_ON } else { CHANNEL_OFF };
    Color32::from_rgb(level(lit[0]), level(lit[1]), level(lit[2]))
}

/// The ground a histogram is plotted on: dark in both themes, because the
/// channels are light colours added together and need the dark to add on.
pub const PLOT_GROUND: Color32 = Color32::from_rgba_unmultiplied_const(0, 0, 0, 140);

/// The luminance line over the channels.
pub const LUMA: Color32 = Color32::from_rgba_unmultiplied_const(240, 240, 245, 210);

/// egui's visuals, made from one theme of the palette.
///
/// Built on egui's own dark or light visuals rather than from nothing, so a
/// field egui adds in a later release starts from a sensible value; every
/// colour and radius a person sees is then set from the tokens.
pub fn visuals(palette: &Palette, dark: bool) -> egui::Visuals {
    let mut visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let control = corner(dowel::radius::SM);

    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.warn;
    visuals.error_fg_color = palette.bad;
    visuals.weak_text_color = Some(palette.dim);

    // The interface is chrome over a photograph, so it has no backdrop of its
    // own: each panel paints the strip it occupies and the rest stays the
    // picture. egui's root fill is only ever drawn where a panel is not, which
    // is exactly where the photograph should be showing.
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = palette.raise;
    visuals.window_stroke = Stroke::new(1.0, palette.line);
    visuals.window_corner_radius = PANEL_RADIUS;
    visuals.menu_corner_radius = corner(dowel::radius::MD);
    visuals.extreme_bg_color = palette.bg;
    visuals.text_edit_bg_color = Some(palette.bg);
    visuals.faint_bg_color = palette.soft;
    visuals.code.bg_color = palette.soft;

    visuals.selection.bg_fill = palette.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0, palette.accent);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = palette.raise;
    widgets.noninteractive.weak_bg_fill = palette.raise;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.line);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);

    // A button is outlined on the surface it stands on and washed over under
    // the pointer; `bg_fill` is what a slider's rail and handle are drawn in.
    widgets.inactive.bg_fill = palette.line_2;
    widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    widgets.inactive.bg_stroke = Stroke::new(1.0, palette.line_2);
    widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);

    widgets.hovered.bg_fill = palette.edge;
    widgets.hovered.weak_bg_fill = palette.soft;
    widgets.hovered.bg_stroke = Stroke::new(1.0, palette.line_2);
    widgets.hovered.fg_stroke = Stroke::new(1.5, palette.text);

    widgets.active.bg_fill = palette.accent_soft;
    widgets.active.weak_bg_fill = palette.accent_soft;
    widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    widgets.active.fg_stroke = Stroke::new(1.5, palette.text);

    widgets.open = widgets.hovered;

    for state in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.corner_radius = control;
        // egui grows a control under the pointer by a point; dowel's stay
        // where they are.
        state.expansion = 0.0;
    }
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;

    visuals
}

/// The family the names and the headings are set in: the same faces, heavier.
///
/// A family of its own because egui draws a weight only as another face. Its
/// own `strong` is a colour, and in a palette whose text is already the
/// strongest colour there is it changed nothing: up to v0.49 every name the
/// chrome meant to stand out looked like the words beside it.
pub fn strong_family() -> egui::FontFamily {
    egui::FontFamily::Name("strong".into())
}

/// The type steps egui draws text in, taken from dowel's scale.
///
/// The words of a menu and a dialog are dowel's `base`, as they are in the
/// line's other products; what lies over the photograph — the status line, the
/// panels that read the picture — and the lines that explain are its `sm`.
/// Anything measurable is set in the monospace at that size too.
pub fn text_styles() -> std::collections::BTreeMap<egui::TextStyle, egui::FontId> {
    use egui::{FontFamily, FontId, TextStyle};
    [
        (TextStyle::Small, FontId::new(dowel::text::SM.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(dowel::text::BASE.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(dowel::text::BASE.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(dowel::text::SM.0, FontFamily::Monospace)),
        (TextStyle::Heading, FontId::new(dowel::text::LG.0, strong_family())),
    ]
    .into()
}

/// The words of what lies over the photograph: a step smaller, on rows as tall
/// as the words are.
pub fn over_photograph(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    for name in [egui::TextStyle::Body, egui::TextStyle::Button] {
        if let Some(font) = style.text_styles.get_mut(&name) {
            font.size = dowel::text::SM.0;
        }
    }
    style.spacing.interact_size.y = 18.0;
}

/// Body text in the heavier face, at the size body text is here.
pub fn strong(ui: &egui::Ui) -> egui::FontId {
    egui::FontId::new(egui::TextStyle::Body.resolve(ui.style()).size, strong_family())
}

/// The title of a dialog and of a page in one.
pub fn heading(ui: &egui::Ui) -> egui::FontId {
    egui::TextStyle::Heading.resolve(ui.style())
}

/// The smallest step: a word beside a menu line, and the key at its end.
pub fn tiny() -> egui::FontId {
    egui::FontId::proportional(dowel::text::XS.0)
}

/// The same, for a key.
pub fn tiny_mono() -> egui::FontId {
    egui::FontId::monospace(dowel::text::XS.0)
}

/// The room inside a button, around its label.
pub const BUTTON_PADDING: egui::Vec2 = egui::vec2(12.0, 6.0);

/// The room between two things in a row, and between two rows.
pub const ITEM_SPACING: egui::Vec2 = egui::vec2(8.0, 4.0);

/// Both themes of the palette, at the contrast asked for, handed to egui,
/// which picks between them by the system's setting and switches when it
/// changes.
pub fn apply(context: &egui::Context, contrast: Contrast) {
    let (dark, light) = contrast.palettes();
    context.set_visuals_of(egui::Theme::Dark, visuals(dark, true));
    context.set_visuals_of(egui::Theme::Light, visuals(light, false));
    context.data_mut(|data| data.insert_temp(contrast_id(), contrast));
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        context.style_mut_of(theme, |style| {
            style.text_styles = text_styles();
            style.spacing.button_padding = BUTTON_PADDING;
            style.spacing.item_spacing = ITEM_SPACING;
            style.spacing.slider_rail_height = 4.0;
        });
    }
    context.options_mut(|options| options.theme_preference = egui::ThemePreference::System);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_is_the_one_dowel_resolved_for_nitid() {
        // The file says whose it is and on which accent, and the brand-line
        // registry gives nitid cyan: another product's file would fail here
        // before a colour was compared.
        assert_eq!(dowel::PRODUCT, "nitid");
        assert_eq!(dowel::ACCENT, "#3FA9D9");
        // And the colours are resolved on that accent. The soft accent is the
        // brand colour itself under a low alpha; the solid one is lifted for
        // legibility on dark, so it is not the number to compare. egui keeps
        // colours premultiplied, so at an alpha of 41 the channels come back
        // a few steps off: near the brand colour, not equal to it.
        let soft = dowel::DARK.accent_soft.to_srgba_unmultiplied();
        for (channel, brand) in soft.iter().zip([0x3f_u8, 0xa9, 0xd9]) {
            assert!(channel.abs_diff(brand) <= 4, "the soft accent is {soft:?}, not the brand cyan under an alpha");
        }
        // The dark theme's values did not go into the light constant.
        assert_ne!(dowel::LIGHT.accent, dowel::DARK.accent);
        assert_eq!(dowel::LIGHT.raise, Color32::from_rgb(0xff, 0xff, 0xff));
    }

    #[test]
    fn a_translucent_token_keeps_its_alpha() {
        // `soft` is white at a few percent on dark. Made opaque by the `rgba`
        // this module hands the file, every hovered button would be a white
        // slab.
        let [_, _, _, alpha] = dowel::DARK.soft.to_srgba_unmultiplied();
        assert!(alpha > 0 && alpha < 32, "soft came through with alpha {alpha}");
    }

    #[test]
    fn each_theme_is_drawn_in_its_own_palette() {
        let dark = visuals(&dowel::DARK, true);
        let light = visuals(&dowel::LIGHT, false);
        assert!(dark.dark_mode && !light.dark_mode);
        assert_eq!(dark.widgets.noninteractive.fg_stroke.color, dowel::DARK.text);
        assert_eq!(light.widgets.noninteractive.fg_stroke.color, dowel::LIGHT.text);
        assert_eq!(dark.selection.stroke.color, dowel::DARK.accent);
    }

    /// What shows of the brightest picture through a panel is what a browser
    /// would leave of it, though the window blends in light.
    #[test]
    fn a_panel_lets_through_as_much_as_the_layout_says() {
        use egui::ecolor::{gamma_u8_from_linear_f32, linear_f32_from_gamma_u8};
        for (surface, picture) in [(dowel::DARK.raise, 255u8), (dowel::LIGHT.raise, 0)] {
            let laid = over_picture(surface);
            for (channel, solid) in [(laid.r(), surface.r()), (laid.g(), surface.g()), (laid.b(), surface.b())] {
                let through = 1.0 - f32::from(laid.a()) / 255.0;
                let seen = gamma_u8_from_linear_f32(linear_f32_from_gamma_u8(channel) + through * linear_f32_from_gamma_u8(picture));
                let layout = OVER_PICTURE * f32::from(solid) + (1.0 - OVER_PICTURE) * f32::from(picture);
                assert!(
                    (f32::from(seen) - layout).abs() <= 4.0,
                    "a panel of {surface:?} over {picture} is {seen}, not {layout}"
                );
            }
        }
    }

    /// The flag that asks is the contrast theme being on. The bits beside it
    /// say a hotkey is available, which is not the reader asking for anything.
    #[test]
    fn a_contrast_theme_is_what_asks_for_more() {
        assert_eq!(Contrast::from_flags(0), Contrast::Standard);
        assert_eq!(Contrast::from_flags(HIGH_CONTRAST_ON), Contrast::More);
        assert_eq!(Contrast::from_flags(HIGH_CONTRAST_ON | 0x4 | 0x40), Contrast::More);
        assert_eq!(Contrast::from_flags(0x4 | 0x40), Contrast::Standard);
        #[cfg(windows)]
        assert_eq!(HIGH_CONTRAST_ON, windows::Win32::UI::Accessibility::HCF_HIGHCONTRASTON.0);
    }

    /// Both themes take the contrast palettes when more is asked for, and give
    /// them back when it no longer is.
    #[test]
    fn more_contrast_draws_both_themes_in_the_contrast_palettes() {
        // The lines are where the two palettes differ; were they equal, this
        // test could not tell which one was applied.
        assert_ne!(dowel::DARK.line, dowel::DARK_CONTRAST_MORE.line);
        assert_ne!(dowel::LIGHT.line, dowel::LIGHT_CONTRAST_MORE.line);

        let context = egui::Context::default();
        let line_of = |theme: egui::Theme| {
            let mut line = Color32::TRANSPARENT;
            context.style_mut_of(theme, |style| line = style.visuals.widgets.noninteractive.bg_stroke.color);
            line
        };
        apply(&context, Contrast::More);
        assert_eq!(contrast(&context), Contrast::More);
        assert_eq!(line_of(egui::Theme::Dark), dowel::DARK_CONTRAST_MORE.line);
        assert_eq!(line_of(egui::Theme::Light), dowel::LIGHT_CONTRAST_MORE.line);

        apply(&context, Contrast::Standard);
        assert_eq!(contrast(&context), Contrast::Standard);
        assert_eq!(line_of(egui::Theme::Dark), dowel::DARK.line);
        assert_eq!(line_of(egui::Theme::Light), dowel::LIGHT.line);
    }

    /// What a widget asks for and what egui draws it with are one answer: a
    /// separator drawn by hand in the standard grey beside widgets outlined
    /// in the contrast one would be the drift this rules out.
    #[test]
    fn a_widget_is_handed_the_palette_its_visuals_were_made_from() {
        let context = egui::Context::default();
        apply(&context, Contrast::More);
        let mut handed = None;
        let mut output = context.run_ui(egui::RawInput::default(), |ui| handed = Some(*palette(ui)));
        output.textures_delta.clear();
        let dark = context.global_style().visuals.dark_mode;
        let expected = if dark { dowel::DARK_CONTRAST_MORE } else { dowel::LIGHT_CONTRAST_MORE };
        assert_eq!(handed, Some(expected));
    }

    /// The padding reaches both themes: a light theme drawn at egui's own
    /// default would lay a dialog out differently from the dark one.
    #[test]
    fn buttons_keep_dowels_padding_in_both_themes() {
        let context = egui::Context::default();
        apply(&context, Contrast::Standard);
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            context.style_mut_of(theme, |style| assert_eq!(style.spacing.button_padding, BUTTON_PADDING, "{theme:?}"));
        }
    }

    #[test]
    fn controls_take_the_control_radius() {
        let visuals = visuals(&dowel::DARK, true);
        assert_eq!(visuals.widgets.inactive.corner_radius, CornerRadius::same(6));
        assert_eq!(dowel::radius::SM, 6.0, "dowel's control radius moved; look at the toolbar before accepting it");
    }

    /// dowel gives a radius in fractional points and egui keeps whole ones:
    /// the nearest is taken, not the floor.
    #[test]
    fn a_fractional_radius_rounds_to_the_nearest_point() {
        assert_eq!(corner(9.0), CornerRadius::same(9));
        assert_eq!(corner(4.4), CornerRadius::same(4));
        assert_eq!(corner(4.6), CornerRadius::same(5));
    }
}
