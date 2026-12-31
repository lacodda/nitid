//! Turning an image's colour profile into something a shader can apply.
//!
//! A tagged image is converted from its own primaries to the display's, on the
//! GPU, per frame. An untagged one is passed through untouched, the way every
//! other viewer on Windows shows it — see `ColorTransform::for_image`.
//!
//! Doing this in the shader rather than at decode time is deliberate: the
//! conversion is then free (it rides along with sampling that happens anyway),
//! it does not delay the first frame the viewer is measured on, and the
//! decoded pixels stay as the file stored them, so a later change of display
//! profile costs a redraw rather than a re-decode.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;

use moxcms::{ColorProfile, ProfileText, ToneReprCurve};

use crate::format::Format;
use crate::hdr::Range;

/// How many entries the tone curves are sampled into.
///
/// 1024 is past the point where banding is visible in an 8-bit image, and the
/// three curves together come to 12 KB — small enough not to think about.
pub const CURVE_SAMPLES: usize = 1024;

/// What is happening to this image's colour, in the words a person would use.
///
/// The status line has room for three words and says "converted"; this is what
/// those three words are short for. It exists because colour management is the
/// one thing a viewer does that is invisible when it works and inexplicable
/// when it does not: a photograph that looks wrong here and right elsewhere is
/// a question nobody can answer by looking harder at the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Passport {
    /// What the file says its numbers mean, named as the profile names itself.
    ///
    /// `None` for an untagged file, which says nothing — see ADR 0005 for why
    /// that is passed through rather than assumed to be sRGB.
    pub source: Option<String>,
    /// What the display says it can show.
    pub display: Option<String>,
    /// Whether a conversion is actually happening.
    pub converting: bool,
    /// How far apart the two spaces are, as the largest single change the
    /// matrix makes to a primary.
    ///
    /// Zero for the identity. It is not a colorimetric error figure and is not
    /// presented as one: it answers "is this a big change or a small one",
    /// which is what someone reading a passport wants to know.
    pub distance: f32,
    /// What the file claims that the viewer cannot honour.
    ///
    /// `None` when there is nothing to confess. It exists for one case today:
    /// a HEIC whose code points name no colour space, which is shown as sRGB
    /// for want of anything better — see `image_source::colour_caveat`.
    pub caveat: Option<String>,
    /// The code points the file states its colour with, when it uses them
    /// rather than a profile: what "this file" says, where `source` names
    /// the profile made from them.
    pub codes: Option<crate::isobmff::Cicp>,
}

impl Passport {
    /// Describe the path this image's colour takes to the screen.
    pub fn new(source: Option<&ColorProfile>, display: &ColorProfile, transform: &ColorTransform) -> Self {
        Self {
            source: source.and_then(profile_name),
            display: profile_name(display),
            converting: !transform.is_identity,
            distance: matrix_distance(&transform.matrix),
            caveat: None,
            codes: None,
        }
    }

    /// Note something the file states that the decoder did not honour.
    pub fn with_caveat(mut self, caveat: Option<String>) -> Self {
        self.caveat = caveat;
        self
    }

    /// Note the code points the file states its colour with.
    ///
    /// Up to v0.42 a HEIC stating them was described as saying nothing at
    /// all — "untagged" — when it says a great deal, only in numbers rather
    /// than in a profile.
    pub fn with_codes(mut self, codes: Option<crate::isobmff::Cicp>) -> Self {
        self.codes = codes;
        self
    }

    /// What the file says about its colour, for the row that says it.
    fn stated(&self) -> String {
        match (self.codes, &self.source) {
            (Some(codes), _) => format!("code points {}", codes_said(codes)),
            (None, Some(source)) => source.clone(),
            (None, None) => "says nothing (untagged, shown untouched)".to_string(),
        }
    }

    /// One line saying what is happening, for a panel that has room for a
    /// sentence rather than a word.
    pub fn summary(&self) -> String {
        let said = self.described();
        match &self.caveat {
            Some(caveat) => format!("{said} {caveat}"),
            None => said,
        }
    }

    /// The passport as Markdown, for pasting where somebody else will read
    /// it: a chat, a forum post, an issue.
    ///
    /// "Why does this look wrong here" is a question asked of other people,
    /// and the answer has to travel whole. Everything a person helping would
    /// ask next is in it — what the file says, what the display says, what
    /// happens between them, what the picture is and what the screen is
    /// running in, and which viewer said so — as a table that reads the same
    /// rendered or raw.
    pub fn markdown(&self, about: &About<'_>) -> String {
        let mut out = format!("**Colour passport: {}**\n\n{}\n\n", code(about.name), self.summary());
        out.push_str("| | |\n| --- | --- |\n");
        let mut row = |label: &str, value: &str| out.push_str(&format!("| {label} | {} |\n", cell(value)));
        row("This file", &self.stated());
        row("This display", self.display.as_deref().unwrap_or("unnamed"));
        row(
            "Between them",
            &if self.converting {
                format!("converted, moving a primary by up to {:.0}%", self.distance * 100.0)
            } else {
                "nothing to convert".to_string()
            },
        );
        if let Some(picture) = &about.picture {
            row("The picture", picture);
        }
        row(
            "The screen",
            match about.range {
                Range::High => "high dynamic range (scRGB)",
                Range::Managed => "standard dynamic range, colour managed by Windows",
                Range::Standard => "standard dynamic range",
            },
        );
        if let Some(caveat) = &self.caveat {
            row("Caveat", caveat);
        }
        out.push_str(&format!("\n_nitid {}_\n", env!("CARGO_PKG_VERSION")));
        out
    }

    /// The colour path itself, before any caveat about it.
    fn described(&self) -> String {
        if let Some(codes) = self.codes {
            let stated = format!("The file states its colour as code points {}", codes_said(codes));
            return if self.converting {
                let display = self.display.as_deref().unwrap_or("the display");
                format!("{stated}, which is converted to {display}.")
            } else {
                format!("{stated}, which matches the display, so nothing is converted.")
            };
        }
        match (&self.source, self.converting) {
            // An untagged file states nothing about its numbers, so nothing is
            // assumed and nothing is converted.
            (None, _) => "This file does not say what its colours mean, so they are shown untouched.".into(),
            (Some(source), false) => format!("{source} matches the display, so nothing is converted."),
            (Some(source), true) => {
                let display = self.display.as_deref().unwrap_or("the display");
                format!("{source} converted to {display}.")
            }
        }
    }
}

/// What the passport cannot know by itself: which file, what the picture is,
/// and what the screen is running in.
pub struct About<'a> {
    /// The file's name, or what stands in for one — "clipboard".
    pub name: &'a str,
    /// The format, depth and size, as the status line says them.
    pub picture: Option<String>,
    /// What the display the window is on makes of the light it is given.
    pub range: Range,
}

/// `text` as inline code, with a fence it cannot close early.
///
/// A file name may hold a backtick, and one backtick inside single ones ends
/// the code span half-way through the name.
fn code(text: &str) -> String {
    if text.contains('`') { format!("`` {text} ``") } else { format!("`{text}`") }
}

/// `text` as one cell of a Markdown table: a bar would start a new column,
/// and a line break would end the row.
fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// What a profile calls itself, or that it calls itself nothing — for a line
/// in the startup report, where a missing name is still an answer.
pub fn name_of(profile: &ColorProfile) -> String {
    profile_name(profile).unwrap_or_else(|| "an unnamed profile".to_string())
}

/// What a profile calls itself.
///
/// A profile carries its description in one of three encodings depending on
/// its age, and a viewer that read only the modern one would leave most
/// display profiles nameless — the ones Windows ships are old.
fn profile_name(profile: &ColorProfile) -> Option<String> {
    let text = profile.description.as_ref()?;
    let name = match text {
        ProfileText::PlainString(value) => value.clone(),
        // The localised form: any entry will do, because a viewer that picked
        // by language would still have to fall back to whatever is there.
        ProfileText::Localizable(entries) => entries.first()?.value.clone(),
        // The old form carries both, and the ASCII one is the one that is
        // always filled in.
        ProfileText::Description(description) => {
            if description.ascii_string.trim().is_empty() {
                description.unicode_string.clone()
            } else {
                description.ascii_string.clone()
            }
        }
    };

    let trimmed = name.trim().trim_end_matches('\0').trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

/// What a profile states, in the words a person reading about a file uses —
/// the space it names and the curve it encodes with — rather than the tags it
/// stores them in.
///
/// For `nitid info`, where the question is "what is this file", not "what is
/// happening on this screen": nothing here depends on the display.
#[derive(Clone, Debug, PartialEq)]
pub struct Described {
    /// What the profile calls itself.
    pub name: Option<String>,
    /// The ICC version it was written to, `4.3`.
    pub version: &'static str,
    /// What kind of device or space it describes.
    pub class: &'static str,
    /// The colour model of the numbers it describes.
    pub space: &'static str,
    /// The standard space whose primaries these are, judged by whether the
    /// viewer would convert between the two at all. `None` for primaries of
    /// the profile's own — a calibrated monitor, a camera's working space — and
    /// for anything that is not RGB.
    pub primaries: Option<&'static str>,
    /// How the stored numbers map to light: a named curve, a gamma, or the
    /// shape the profile stores when it is neither.
    pub transfer: Option<String>,
    pub intent: &'static str,
    /// Whether the numbers are high dynamic range: a PQ or HLG transfer.
    pub hdr: bool,
}

/// Describe a profile the way `Described` says.
pub fn describe(profile: &ColorProfile) -> Described {
    use moxcms::{DataColorSpace, ProfileClass, ProfileVersion, RenderingIntent, TransferCharacteristics};

    let rgb = profile.color_space == DataColorSpace::Rgb;
    let stated = profile.cicp.map(|cicp| cicp.transfer_characteristics);
    let hdr = matches!(stated, Some(TransferCharacteristics::Smpte2084 | TransferCharacteristics::Hlg));

    // The code points come first where a file states them: an HDR picture's
    // transfer is a formula the curve tags can only approximate, and the code
    // is the file's own word for it.
    let transfer = stated.and_then(|code| transfer_code_name(code as u16)).map(str::to_string).or_else(|| {
        let curves: Vec<&ToneReprCurve> = if rgb {
            [&profile.red_trc, &profile.green_trc, &profile.blue_trc].into_iter().flatten().collect()
        } else {
            profile.gray_trc.iter().collect()
        };
        transfer_of(&curves)
    });

    let primaries = if rgb {
        let known: [(&'static str, ColorProfile); 6] = [
            ("sRGB", ColorProfile::new_srgb()),
            ("Display P3", ColorProfile::new_display_p3()),
            ("Adobe RGB (1998)", ColorProfile::new_adobe_rgb()),
            ("BT.2020", ColorProfile::new_bt2020()),
            ("DCI-P3", ColorProfile::new_dci_p3()),
            ("ProPhoto RGB", ColorProfile::new_pro_photo_rgb()),
        ];
        known.into_iter().find_map(|(name, standard)| {
            let matrix = profile.transform_matrix(&standard);
            let matrix = matrix.v.map(|row| row.map(|value| value as f32));
            is_near_identity(&matrix).then_some(name)
        })
    } else {
        None
    };

    Described {
        name: profile_name(profile),
        version: match profile.version() {
            ProfileVersion::V2_0 => "2.0",
            ProfileVersion::V2_1 => "2.1",
            ProfileVersion::V2_2 => "2.2",
            ProfileVersion::V2_3 => "2.3",
            ProfileVersion::V2_4 => "2.4",
            ProfileVersion::V4_0 => "4.0",
            ProfileVersion::V4_1 => "4.1",
            ProfileVersion::V4_2 => "4.2",
            ProfileVersion::V4_3 => "4.3",
            ProfileVersion::V4_4 => "4.4",
            ProfileVersion::Unknown => "unknown",
        },
        class: match profile.profile_class {
            ProfileClass::InputDevice => "input device",
            ProfileClass::DisplayDevice => "display",
            ProfileClass::OutputDevice => "output device",
            ProfileClass::DeviceLink => "device link",
            ProfileClass::ColorSpace => "colour space",
            ProfileClass::Abstract => "abstract",
            ProfileClass::Named => "named colours",
        },
        space: match profile.color_space {
            DataColorSpace::Rgb => "RGB",
            DataColorSpace::Gray => "grey",
            DataColorSpace::Cmyk => "CMYK",
            DataColorSpace::Lab => "Lab",
            DataColorSpace::Xyz => "XYZ",
            _ => "other",
        },
        primaries,
        transfer,
        intent: match profile.rendering_intent {
            RenderingIntent::Perceptual => "perceptual",
            RenderingIntent::RelativeColorimetric => "relative colorimetric",
            RenderingIntent::Saturation => "saturation",
            RenderingIntent::AbsoluteColorimetric => "absolute colorimetric",
        },
        hdr,
    }
}

/// Code points as a person reads them: `1/13/6: BT.709 primaries, sRGB
/// curve`. Shared by the passport and `nitid info`, so the two say a file's
/// codes in the same words.
pub fn codes_said(codes: crate::isobmff::Cicp) -> String {
    let primaries = primaries_code_name(codes.primaries).map_or_else(|| "unnamed primaries".to_string(), |name| format!("{name} primaries"));
    let transfer = transfer_code_name(codes.transfer).unwrap_or("unnamed transfer");
    format!("{}/{}/{}: {primaries}, {transfer}", codes.primaries, codes.transfer, codes.matrix)
}

/// The name of a CICP colour-primaries code, for the codes pictures use.
///
/// `None` for the rest, which are broadcast history, and for 2, which is
/// "unspecified" — a file declining to say.
pub fn primaries_code_name(code: u16) -> Option<&'static str> {
    match code {
        1 => Some("BT.709"),
        9 => Some("BT.2020"),
        11 => Some("DCI-P3"),
        12 => Some("Display P3"),
        _ => None,
    }
}

/// The name of a CICP transfer code, on the same terms.
pub fn transfer_code_name(code: u16) -> Option<&'static str> {
    match code {
        // The four codes the standard itself calls functionally the same.
        1 | 6 | 14 | 15 => Some("BT.709 curve"),
        8 => Some("linear"),
        13 => Some("sRGB curve"),
        16 => Some("PQ (SMPTE ST 2084)"),
        18 => Some("HLG"),
        _ => None,
    }
}

/// Name the curve a profile encodes with, by how it behaves rather than how it
/// is stored: an sRGB curve arrives as a table in one profile and as five
/// parameters in the next, and both are the sRGB curve.
fn transfer_of(curves: &[&ToneReprCurve]) -> Option<String> {
    let first = curves.first()?;
    let sampled = |curve: &ToneReprCurve| -> Vec<f32> {
        (0..CURVE_SAMPLES)
            .map(|index| evaluate(curve, index as f32 / (CURVE_SAMPLES - 1) as f32))
            .collect()
    };
    let shape = sampled(first);
    // The tolerance the identity test uses: below half a level of an
    // eight-bit channel, so two curves that store the same values are one.
    let close = |other: &[f32]| shape.iter().zip(other).all(|(a, b)| (a - b).abs() < 0.002);

    if curves[1..].iter().any(|curve| !close(&sampled(curve))) {
        return Some("different for each channel".to_string());
    }

    let power = |gamma: f32| -> Vec<f32> {
        (0..CURVE_SAMPLES)
            .map(|index| (index as f32 / (CURVE_SAMPLES - 1) as f32).powf(gamma))
            .collect()
    };
    let srgb: Vec<f32> = (0..CURVE_SAMPLES)
        .map(|index| srgb_to_linear(index as f32 / (CURVE_SAMPLES - 1) as f32))
        .collect();
    if close(&srgb) {
        return Some("sRGB curve".to_string());
    }
    if close(&power(1.0)) {
        return Some("linear".to_string());
    }

    // A pure power curve, whatever its exponent: read the exponent off the
    // middle of the curve, then hold the whole curve to it.
    let middle = shape[CURVE_SAMPLES / 2];
    let at = (CURVE_SAMPLES / 2) as f32 / (CURVE_SAMPLES - 1) as f32;
    if middle > 0.0 && middle < 1.0 {
        let gamma = middle.ln() / at.ln();
        if close(&power(gamma)) {
            let rounded = format!("{gamma:.2}");
            let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
            return Some(format!("gamma {trimmed}"));
        }
    }

    Some(match first {
        ToneReprCurve::Lut(table) => format!("a table of {} points", table.len()),
        ToneReprCurve::Parametric(_) => "a parametric curve".to_string(),
    })
}

/// How far the matrix moves a colour, as the largest change to any one
/// primary.
///
/// The identity leaves every primary alone and measures zero; a conversion
/// between distant spaces moves them further. Deliberately a single number
/// with no unit attached: it is a sense of scale, not a measurement.
fn matrix_distance(matrix: &[[f32; 3]; 3]) -> f32 {
    let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let mut worst: f32 = 0.0;
    for (row, expected) in matrix.iter().zip(&identity) {
        for (value, expected) in row.iter().zip(expected) {
            worst = worst.max((value - expected).abs());
        }
    }
    worst
}

/// A profile reduced to what the shader needs.
///
/// The conversion is: decode each channel through its tone curve into light,
/// multiply by a 3x3 matrix, then re-encode for the display. This carries the
/// pieces of that in the form the GPU wants them.
#[derive(Clone, Debug)]
pub struct ColorTransform {
    /// Row-major matrix taking linear source RGB to linear display RGB.
    pub matrix: [[f32; 3]; 3],
    /// Source tone curves sampled to linear light, one row per channel.
    pub decode: Vec<f32>,
    /// Whether this is the identity — an sRGB image on an sRGB display.
    pub is_identity: bool,
}

impl ColorTransform {
    /// Choose the transform for a file, given what profile it carries.
    ///
    /// A file with a profile states what its numbers mean, so it is converted
    /// to what the display can show — that is colour management, and it is the
    /// reason this module exists.
    ///
    /// A file *without* one states nothing, and gets passed through untouched.
    /// Assuming sRGB and converting from it sounds more principled and is
    /// worse: on a wide-gamut display it visibly desaturates every untagged
    /// image, and it disagrees with Windows, the shell preview and every
    /// browser, all of which send untagged pixels straight to the screen. An
    /// image would then look one way here and another way everywhere else,
    /// including in whatever program its author used to make it.
    ///
    /// See `docs/adr/0005-untagged-images-pass-through.md`.
    pub fn for_image(profile: Option<&ColorProfile>, display: &ColorProfile) -> Self {
        match profile {
            Some(profile) => Self::new(profile, display),
            None => Self::identity(),
        }
    }

    /// One channel through its tone curve, from a stored value to linear
    /// light.
    ///
    /// The same lookup the shader does — the curves are sampled into rows and
    /// read with linear interpolation — done on the CPU for the one pixel the
    /// eyedropper is asked about. Reading that pixel back off the GPU instead
    /// would stall the whole pipeline, and it is asked for on every mouse move
    /// while the eyedropper is up.
    pub fn decode_channel(&self, value: f32, channel: usize) -> f32 {
        let row = channel.min(2) * CURVE_SAMPLES;
        let Some(curve) = self.decode.get(row..row + CURVE_SAMPLES) else {
            return value;
        };

        let position = value.clamp(0.0, 1.0) * (CURVE_SAMPLES - 1) as f32;
        let below = position.floor() as usize;
        let above = (below + 1).min(CURVE_SAMPLES - 1);
        let fraction = position - below as f32;
        curve[below] + (curve[above] - curve[below]) * fraction
    }

    /// Linear source light to linear display light, by the matrix.
    ///
    /// The shader's `colour.matrix * linear`, for the export, which walks
    /// every pixel on the CPU rather than the visible ones on the GPU.
    pub fn to_display(&self, linear: [f32; 3]) -> [f32; 3] {
        let mut out = [0.0f32; 3];
        for (row, weights) in self.matrix.iter().enumerate() {
            out[row] = weights[0] * linear[0] + weights[1] * linear[1] + weights[2] * linear[2];
        }
        out
    }

    /// The transform that changes nothing.
    ///
    /// Used when the image and the display agree, which is the common case and
    /// the one that must cost nothing.
    pub fn identity() -> Self {
        Self {
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            decode: srgb_to_linear_curve(),
            is_identity: true,
        }
    }

    /// Build the transform from an image profile to a display profile.
    pub fn new(source: &ColorProfile, display: &ColorProfile) -> Self {
        // PQ's reference white is folded into the matrix; see `matrix_between`.
        let matrix = matrix_between(source, display);
        let decode = sample_curves(source);
        // Compared with a tolerance, not for equality: a profile's sRGB curve
        // arrives as a sampled table or as parametric coefficients, and either
        // reconstructs the analytic curve to within a hair rather than exactly.
        // Demanding bit equality would put every ordinary image through a
        // conversion that changes nothing but costs a texture and a matrix.
        let is_identity = is_near_identity(&matrix) && is_near_srgb_curve(&decode);

        Self { matrix, decode, is_identity }
    }
}

/// What a picture brings to its own conversion, whatever screen shows it.
///
/// A conversion has two halves. The tone curves that turn the stored numbers
/// into light belong to the picture alone; the matrix that moves that light
/// into a display's primaries belongs to the pair. A picture on two displays
/// has one of these and a matrix for each, which is how a television and the
/// laptop beside it each get their own conversion from one upload. See
/// `docs/adr/0051-colour-is-converted-for-the-display-each-screen-is-on.md`.
#[derive(Clone, Debug)]
pub struct Source {
    /// What the file says its numbers mean. `None` for an untagged file,
    /// which is passed through on every display (ADR 0005).
    profile: Option<ColorProfile>,
    /// The tone curves sampled to linear light, one row per channel.
    pub decode: Vec<f32>,
    /// Whether those curves are the sRGB curve, which an `*Srgb` texture
    /// applies in hardware for nothing — before filtering, where it belongs.
    pub srgb_curve: bool,
}

impl Source {
    /// The half of a conversion that `profile` decides by itself.
    pub fn of(profile: Option<&ColorProfile>) -> Self {
        let decode = profile.map_or_else(srgb_to_linear_curve, sample_curves);
        let srgb_curve = is_near_srgb_curve(&decode);
        Self {
            profile: profile.cloned(),
            decode,
            srgb_curve,
        }
    }

    /// The matrix from this picture's linear light to `display`'s.
    ///
    /// The identity for an untagged picture, on any display: it states
    /// nothing, so nothing is assumed (ADR 0005). A matrix within a hair of
    /// the identity is the identity — the same tolerance that decides a
    /// conversion is not needed — so an sRGB file on an sRGB display goes to
    /// the screen as the file stored it rather than moved by a rounding.
    pub fn matrix_into(&self, display: &ColorProfile) -> [[f32; 3]; 3] {
        let Some(profile) = &self.profile else {
            return IDENTITY;
        };
        let matrix = matrix_between(profile, display);
        if is_near_identity(&matrix) { IDENTITY } else { matrix }
    }
}

const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Linear light in `source`'s primaries to linear light in `display`'s.
///
/// PQ stores absolute light: its decoded curve reaches 1.0 at ten thousand
/// nits, so HDR reference white — 203 nits, BT.2408 — comes out at two percent
/// and the whole picture would be nearly black on any surface. Scaling
/// reference white onto 1.0 puts it on SDR white, which is where both
/// surfaces expect it: a standard-range display clips the highlights above
/// it, an HDR one drives them into its headroom. The scale rides in the
/// matrix, so the shader needs no extra step. See
/// `docs/adr/0014-pq-reference-white-lands-on-sdr-white.md`.
fn matrix_between(source: &ColorProfile, display: &ColorProfile) -> [[f32; 3]; 3] {
    let brighten = pq_scale(source);
    source.transform_matrix(display).v.map(|row| row.map(|value| value as f32 * brighten))
}

/// How much a profile's linear light must be scaled so its reference white
/// lands on 1.0.
///
/// Only PQ needs this: its transfer function is absolute, normalised to ten
/// thousand nits, and BT.2408 puts HDR reference white at 203 of them. Every
/// other curve — sRGB, gamma, even HLG, which is scene-relative — already
/// treats 1.0 as its white.
fn pq_scale(profile: &ColorProfile) -> f32 {
    match profile.cicp {
        Some(cicp) if cicp.transfer_characteristics == moxcms::TransferCharacteristics::Smpte2084 => 10000.0 / 203.0,
        _ => 1.0,
    }
}

/// A profile with sRGB's primaries and curve, named for the passport.
fn srgb_named(name: &str) -> ColorProfile {
    let mut profile = ColorProfile::new_srgb();
    profile.description = Some(ProfileText::PlainString(name.to_string()));
    profile
}

/// What a display is taken to be when Windows names no profile for it, or
/// names one that will not parse: sRGB, which an unprofiled monitor is closest
/// to and every other viewer assumes.
///
/// One value for the whole process, so "no profile" is the same display
/// colour on every screen and every frame — the renderer tells display
/// colours apart by which `Arc` it holds.
static ASSUMED_SRGB: LazyLock<Arc<ColorProfile>> = LazyLock::new(|| Arc::new(srgb_named("sRGB (no display profile)")));

/// What the light on an HDR surface is: scRGB, linear light in BT.709
/// primaries, which the compositor itself carries onto the panel.
static SCRGB: LazyLock<Arc<ColorProfile>> = LazyLock::new(|| Arc::new(srgb_named("scRGB (HDR)")));

/// The same light on a standard-range display whose colour Windows manages:
/// the compositor carries it onto the panel there too.
static MANAGED: LazyLock<Arc<ColorProfile>> = LazyLock::new(|| Arc::new(srgb_named("scRGB (managed by Windows)")));

/// The display colour used when nothing is known about the display.
pub fn assumed_srgb() -> Arc<ColorProfile> {
    Arc::clone(&ASSUMED_SRGB)
}

/// The primaries a screen's light is converted into.
///
/// On a standard-range surface the pixels go to the panel as they are, so
/// they must already be in the panel's own primaries: the profile Windows
/// assigned to that display. On an HDR surface they are scRGB, whose
/// primaries are BT.709 by definition, and the compositor moves them onto the
/// panel itself — converting into the panel's profile there as well would
/// convert twice. So it would on a standard-range display whose colour
/// Windows manages, whatever profile `GetICMProfile` names for it. See ADR
/// 0013 for the surface, ADR 0051 for this, ADR 0061 for the managed one.
pub fn primaries_for(display: &Arc<ColorProfile>, range: Range) -> Arc<ColorProfile> {
    match range {
        Range::Standard => Arc::clone(display),
        Range::Managed => Arc::clone(&MANAGED),
        Range::High => Arc::clone(&SCRGB),
    }
}

/// The display profiles the viewer has met, each file parsed once.
///
/// Asked whenever a window may have changed display. Which file a display
/// uses is one GDI question; parsing the file is the cost, and it is paid once
/// per file — unless the file is written again, as recalibrating does. Handing
/// out the same `Arc` for the same file is also what lets the renderer see
/// that a screen's colour has not changed without comparing two profiles.
#[derive(Default)]
pub struct Displays {
    read: Vec<ReadProfile>,
}

struct ReadProfile {
    path: PathBuf,
    modified: Option<SystemTime>,
    profile: Arc<ColorProfile>,
}

impl Displays {
    pub fn new() -> Self {
        Self::default()
    }

    /// The profile Windows has assigned to the display named `device` — the
    /// `\\.\DISPLAY1` that `MonitorHandle::name` gives — or sRGB when it has
    /// none, or when there is no telling which display that is.
    pub fn of(&mut self, device: Option<&str>) -> Arc<ColorProfile> {
        device
            .and_then(display_profile_path)
            .and_then(|path| self.read(&path))
            .unwrap_or_else(assumed_srgb)
    }

    /// The profile in the file at `path`, read again only once the file has
    /// changed. `None` for a file that is not there or not a profile.
    pub fn read(&mut self, path: &Path) -> Option<Arc<ColorProfile>> {
        let modified = std::fs::metadata(path).ok()?.modified().ok();
        if let Some(known) = self.read.iter().find(|known| known.path == path && known.modified == modified) {
            return Some(Arc::clone(&known.profile));
        }
        let profile = Arc::new(ColorProfile::new_from_slice(&std::fs::read(path).ok()?).ok()?);
        self.read.retain(|known| known.path != path);
        self.read.push(ReadProfile {
            path: path.to_path_buf(),
            modified,
            profile: Arc::clone(&profile),
        });
        Some(profile)
    }
}

/// Where the profile Windows has assigned to one display lives, asked by the
/// display's device name.
///
/// A device context made for that display rather than for the `DISPLAY`
/// driver, which is the primary display whatever window asks: up to v0.46
/// every screen was converted for the primary display's profile, a laptop
/// panel and the television beside it alike.
#[cfg(windows)]
pub fn display_profile_path(device: &str) -> Option<PathBuf> {
    use windows::Win32::Graphics::Gdi::CreateDCW;
    use windows::core::HSTRING;

    let device = HSTRING::from(device);
    // SAFETY: `CreateDCW` with a display's device name returns a device
    // context for that display, or null; `profile_path_of` releases it.
    let context = unsafe { CreateDCW(&device, None, None, None) };
    profile_path_of(context)
}

#[cfg(not(windows))]
pub fn display_profile_path(_device: &str) -> Option<PathBuf> {
    None
}

/// The path of the profile a device context is colour-managed with, and the
/// context released.
#[cfg(windows)]
fn profile_path_of(context: windows::Win32::Graphics::Gdi::HDC) -> Option<PathBuf> {
    use windows::Win32::Graphics::Gdi::DeleteDC;
    use windows::Win32::UI::ColorSystem::GetICMProfileW;
    use windows::core::PWSTR;

    if context.is_invalid() {
        return None;
    }

    let mut length = 0u32;
    // The first call reports the length the path needs, and is expected to
    // fail with that length written out.
    // SAFETY: a live context, and no buffer to write into.
    let _ = unsafe { GetICMProfileW(context, &mut length, None) };

    let mut buffer = vec![0u16; length.max(1) as usize];
    // SAFETY: the buffer holds the `length` units the first call asked for.
    let read = unsafe { GetICMProfileW(context, &mut length, Some(PWSTR(buffer.as_mut_ptr()))) };
    // SAFETY: the context was made by `CreateDCW` and is not used after this.
    let _ = unsafe { DeleteDC(context) };
    if !read.as_bool() {
        return None;
    }

    let end = buffer.iter().position(|unit| *unit == 0).unwrap_or(buffer.len());
    Some(PathBuf::from(String::from_utf16(&buffer[..end]).ok()?))
}

/// Read the ICC profile a file carries, if it carries one.
///
/// Returns `None` for an untagged file, which is not an error: such a file
/// states nothing about its colour and is shown as it is.
pub fn profile_from(bytes: &[u8]) -> Option<ColorProfile> {
    let raw = raw_profile(bytes)?;
    // A malformed profile is treated as no profile. Refusing to show an image
    // because its colour metadata is broken serves nobody.
    ColorProfile::new_from_slice(&raw).ok()
}

/// Extract the raw ICC bytes a container carries.
///
/// Every format the viewer opens is asked here. A format left out of this match
/// would still decode and still display — just in the wrong colours, silently,
/// which is the failure this module exists to prevent.
fn raw_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    match Format::detect(bytes)? {
        Format::Jpeg => {
            // zune-jpeg already walks the APP segments while decoding headers,
            // so no second parser is needed for the format opened most.
            let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(bytes));
            decoder.decode_headers().ok()?;
            decoder.icc_profile()
        }
        Format::Png => png_profile(bytes),
        Format::WebP => image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?.icc_profile().ok()?,
        // JPEG XL does carry a profile, and it is read — but by the decoder,
        // which reaches it in the pass that produces the pixels. Parsing the
        // codestream again here to answer the same question would double the
        // cost of opening the format. See `image_source::decode_jxl`.
        Format::JpegXl => None,
        // AVIF states its colour as CICP code points inside the AV1 bitstream,
        // and the decoder reads them in the pass that produces the pixels —
        // the same arrangement as JPEG XL. See `avif::profile_from`.
        Format::Avif => None,
        // HEIC states its colour one of two ways. With CICP codes there is no
        // profile to read here, and the one the pixels get is made from the
        // codes; an ICC profile is read here. Which it is, and pixels to match,
        // is `image_source::heic_as_coded`'s to say.
        Format::Heic => heic_profile(bytes),
        // SVG states colours as sRGB values in the markup itself; there is no
        // profile to read, and none to attach.
        Format::Svg => None,
        // GIF is sRGB by definition. BMP and TIFF can carry a profile, but
        // neither appears tagged in practice often enough to justify a parser.
        Format::Gif | Format::Bmp | Format::Tiff => None,
    }
}

/// Extract the ICC profile a HEIC embeds, if it has one rather than CICP
/// codes.
///
/// A file may carry both, in two boxes; the profile is then the fuller answer.
fn heic_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    let described = crate::isobmff::colour_boxes(bytes).into_iter().find(|described| described.is_icc)?;
    // The kind tag, then the profile itself, to the end of the box.
    bytes
        .get(described.kind_offset + 4..described.kind_offset + described.length)
        .map(<[u8]>::to_vec)
}

/// Pull an `iCCP` chunk out of a PNG.
///
/// Written by hand because the `image` crate exposes the profile only through
/// a decoder built for the pixels, which would mean decoding the image twice.
fn png_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if !bytes.starts_with(&SIGNATURE) {
        return None;
    }

    let mut offset = SIGNATURE.len();
    while offset + 8 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().ok()?) as usize;
        let kind = &bytes[offset + 4..offset + 8];
        let data_start = offset + 8;
        let data_end = data_start.checked_add(length)?;
        if data_end > bytes.len() {
            return None;
        }

        match kind {
            b"iCCP" => {
                let data = &bytes[data_start..data_end];
                // Profile name, a zero, a compression byte, then zlib data.
                let zero = data.iter().position(|byte| *byte == 0)?;
                let compressed = data.get(zero + 2..)?;
                return inflate(compressed);
            }
            // Nothing before the pixels means there is no profile to find.
            b"IDAT" | b"IEND" => return None,
            _ => {}
        }

        // Chunk length, type, data, and a four-byte CRC.
        offset = data_end + 4;
    }

    None
}

/// Inflate a zlib stream, using the decompressor the `image` crate already
/// brings in for PNG.
fn inflate(compressed: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(compressed).read_to_end(&mut out).ok()?;
    Some(out)
}

/// Sample a profile's tone curves into a lookup the shader can read.
///
/// Each channel gets `CURVE_SAMPLES` entries mapping the stored value to
/// linear light. Sampling rather than evaluating means an arbitrary curve —
/// a scanner profile, a camera's own — costs the same as a simple gamma.
fn sample_curves(profile: &ColorProfile) -> Vec<f32> {
    let curves = [&profile.red_trc, &profile.green_trc, &profile.blue_trc];
    let mut out = Vec::with_capacity(CURVE_SAMPLES * 3);

    for curve in curves {
        for index in 0..CURVE_SAMPLES {
            let position = index as f32 / (CURVE_SAMPLES - 1) as f32;
            out.push(match curve {
                Some(curve) => evaluate(curve, position),
                // A profile with no curve for a channel is taken as sRGB, the
                // same assumption an untagged file gets.
                None => srgb_to_linear(position),
            });
        }
    }

    out
}

/// Evaluate a tone curve at a position in `0..=1`.
fn evaluate(curve: &ToneReprCurve, position: f32) -> f32 {
    match curve {
        ToneReprCurve::Lut(lut) => match lut.len() {
            // An empty curve means the identity; a single entry is a gamma
            // value stored in u8Fixed8 format.
            0 => position,
            1 => position.powf(f32::from(lut[0]) / 256.0),
            _ => interpolate(lut, position),
        },
        ToneReprCurve::Parametric(parameters) => parametric(parameters, position),
    }
}

/// Read a sampled curve with linear interpolation between entries.
fn interpolate(lut: &[u16], position: f32) -> f32 {
    let last = lut.len() - 1;
    let scaled = position.clamp(0.0, 1.0) * last as f32;
    let index = scaled.floor() as usize;
    let fraction = scaled - index as f32;

    let low = f32::from(lut[index.min(last)]) / 65535.0;
    let high = f32::from(lut[(index + 1).min(last)]) / 65535.0;
    low + (high - low) * fraction
}

/// Evaluate an ICC parametric curve (types 0 through 4).
///
/// The parameter order follows the ICC specification's `parametricCurveType`.
fn parametric(parameters: &[f32], x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    match parameters {
        // Type 0: Y = X^g
        [g] => x.powf(*g),
        // Type 1: a CIE 122 curve.
        [g, a, b] => {
            if x >= -b / a {
                (a * x + b).powf(*g)
            } else {
                0.0
            }
        }
        // Type 2: an IEC 61966-3 curve.
        [g, a, b, c] => {
            if x >= -b / a {
                (a * x + b).powf(*g) + c
            } else {
                *c
            }
        }
        // Type 3: the shape sRGB and Rec. 709 use.
        [g, a, b, c, d] => {
            if x >= *d {
                (a * x + b).powf(*g)
            } else {
                c * x
            }
        }
        // Type 4: the same with offsets on both segments.
        [g, a, b, c, d, e, f] => {
            if x >= *d {
                (a * x + b).powf(*g) + e
            } else {
                c * x + f
            }
        }
        // Anything else is a curve shape this build does not know; sRGB is a
        // better guess than a black image.
        _ => srgb_to_linear(x),
    }
}

/// The sRGB transfer function, encoded to linear.
fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// The sRGB curve sampled the same way a profile's would be.
fn srgb_to_linear_curve() -> Vec<f32> {
    let mut out = Vec::with_capacity(CURVE_SAMPLES * 3);
    for _ in 0..3 {
        for index in 0..CURVE_SAMPLES {
            out.push(srgb_to_linear(index as f32 / (CURVE_SAMPLES - 1) as f32));
        }
    }
    out
}

/// Whether a sampled curve is the sRGB one to within 8-bit precision.
///
/// Half a level of an 8-bit channel is 1/512; the tolerance is a shade under
/// that, so a curve that would round to the same stored value counts as sRGB.
pub(crate) fn is_near_srgb_curve(decode: &[f32]) -> bool {
    let reference = srgb_to_linear_curve();
    decode.len() == reference.len() && decode.iter().zip(&reference).all(|(actual, expected)| (actual - expected).abs() < 0.002)
}

fn is_near_identity(matrix: &[[f32; 3]; 3]) -> bool {
    for (row, values) in matrix.iter().enumerate() {
        for (column, value) in values.iter().enumerate() {
            let expected = if row == column { 1.0 } else { 0.0 };
            // Half a percent: below what an 8-bit channel can express.
            if (value - expected).abs() > 0.005 {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The case the passport exists for: a file in one space shown on a
    /// display in another. It names both ends and says a conversion is under
    /// way.
    #[test]
    fn a_converted_image_names_both_ends_of_the_path() {
        let source = ColorProfile::new_display_p3();
        let display = ColorProfile::new_srgb();
        let transform = ColorTransform::new(&source, &display);
        let passport = Passport::new(Some(&source), &display, &transform);

        assert!(passport.converting, "a P3 image on an sRGB display is a conversion");
        assert!(passport.source.is_some(), "the file's profile went unnamed");
        assert!(passport.display.is_some(), "the display's profile went unnamed");
        assert!(passport.distance > 0.0, "a real conversion measured no distance at all");
    }

    /// An image that matches the display is converted by nothing, and the
    /// passport has to say so rather than describing an identity as work.
    #[test]
    fn a_matching_image_reports_no_conversion() {
        let profile = ColorProfile::new_srgb();
        let transform = ColorTransform::new(&profile, &profile);
        let passport = Passport::new(Some(&profile), &profile, &transform);

        assert!(!passport.converting);
        assert!(passport.distance < 0.001, "an identity moved a primary by {}", passport.distance);
        assert!(passport.summary().contains("matches the display"), "{}", passport.summary());
    }

    /// The copied passport carries every fact the panel shows, plus the ones
    /// a person helping would ask next — and says them in a table that a
    /// file or profile name cannot break.
    #[test]
    fn the_markdown_passport_carries_the_whole_answer() {
        let source = ColorProfile::new_display_p3();
        let display = ColorProfile::new_srgb();
        let transform = ColorTransform::new(&source, &display);
        let passport = Passport::new(Some(&source), &display, &transform).with_caveat(Some("The decoder resolved it to sRGB.".into()));
        let about = About {
            name: "IMG_0042.HEIC",
            picture: Some("HEIC, 16-bit, 4032×3024".into()),
            range: Range::High,
        };
        let markdown = passport.markdown(&about);

        let source_name = passport.source.clone().expect("the source was named");
        let display_name = passport.display.clone().expect("the display was named");
        for expected in [
            "`IMG_0042.HEIC`",
            source_name.as_str(),
            display_name.as_str(),
            "converted, moving a primary by up to",
            "HEIC, 16-bit, 4032×3024",
            "high dynamic range",
            "The decoder resolved it to sRGB.",
            env!("CARGO_PKG_VERSION"),
        ] {
            assert!(markdown.contains(expected), "{expected:?} is missing from:\n{markdown}");
        }
        // Each fact in its own row, under its own label: the summary above
        // the table names the profiles too, so finding a name somewhere in
        // the text is not finding the row that says which end it is.
        for row in [
            format!("| This file | {source_name} |"),
            format!("| This display | {display_name} |"),
            "| The picture | HEIC, 16-bit, 4032×3024 |".to_string(),
            "| The screen | high dynamic range (scRGB) |".to_string(),
            "| Caveat | The decoder resolved it to sRGB. |".to_string(),
        ] {
            assert!(markdown.lines().any(|line| line == row), "the row {row:?} is missing from:\n{markdown}");
        }
        // Every row of the table has its two cells and nothing more.
        for line in markdown.lines().filter(|line| line.starts_with("| ") && !line.starts_with("| ---")) {
            assert_eq!(line.matches(" | ").count(), 1, "a row does not have two cells: {line}");
        }

        let untagged = Passport::new(None, &display, &ColorTransform::identity()).markdown(&About {
            name: "screenshot.png",
            picture: None,
            range: Range::Standard,
        });
        assert!(untagged.contains("says nothing"), "{untagged}");
        assert!(untagged.contains("nothing to convert"), "{untagged}");
        assert!(untagged.contains("standard dynamic range"), "{untagged}");
        assert!(!untagged.contains("The picture"), "a row with nothing in it was written: {untagged}");
    }

    /// A bar in a name would open a third column and a backtick would close
    /// the code span early; both are legal in the names they come from.
    #[test]
    fn a_name_cannot_break_the_markdown() {
        let bar = cell("Display | Wide");
        assert!(!bar.replace("\\|", "").contains('|'), "a bar was left bare: {bar}");
        assert!(!cell("one\r\ntwo").contains('\n'));
        assert_eq!(code("plain.jpg"), "`plain.jpg`");
        let fenced = code("odd`name.jpg");
        assert!(fenced.starts_with("`` ") && fenced.ends_with(" ``"), "{fenced}");
    }

    /// An untagged file states nothing, and the passport says that rather than
    /// naming a profile it does not have — the decision ADR 0005 records.
    #[test]
    fn an_untagged_file_says_it_states_nothing() {
        let display = ColorProfile::new_srgb();
        let passport = Passport::new(None, &display, &ColorTransform::identity());

        assert_eq!(passport.source, None);
        assert!(!passport.converting);
        assert!(
            passport.summary().contains("does not say"),
            "an untagged file was described as though it had a profile: {}",
            passport.summary(),
        );
    }

    /// A file that states its colour as code points says so in the passport,
    /// in numbers and in names, and is never called untagged: up to v0.42 a
    /// HEIC stating 1/13/6 was "a file that does not say what its colours
    /// mean".
    #[test]
    fn a_file_stating_code_points_is_not_called_untagged() {
        let codes = crate::isobmff::Cicp {
            primaries: 1,
            transfer: 13,
            matrix: 6,
        };
        let srgb = ColorProfile::new_srgb();
        let wide = ColorProfile::new_display_p3();
        for (display, converting) in [(&srgb, false), (&wide, true)] {
            let passport = Passport::new(Some(&srgb), display, &ColorTransform::new(&srgb, display)).with_codes(Some(codes));
            let said = passport.summary();
            assert!(said.contains("1/13/6: BT.709 primaries, sRGB curve"), "the codes went unsaid: {said}");
            assert!(!said.contains("does not say"), "a file stating codes was called silent: {said}");
            assert_eq!(passport.converting, converting, "{said}");
            assert_eq!(said.contains("converted to"), converting, "{said}");

            let markdown = passport.markdown(&About {
                name: "phone.heic",
                picture: None,
                range: Range::Managed,
            });
            assert!(
                markdown.contains("| This file | code points 1/13/6: BT.709 primaries, sRGB curve |"),
                "{markdown}"
            );
            assert!(!markdown.contains("untagged"), "{markdown}");
            assert!(
                markdown.contains("| The screen | standard dynamic range, colour managed by Windows |"),
                "{markdown}"
            );
        }
    }

    /// The distance is a sense of scale, so spaces further apart have to
    /// measure further apart — a figure that did not order them would be
    /// decoration.
    #[test]
    fn spaces_further_apart_measure_further_apart() {
        let display = ColorProfile::new_srgb();

        let near = Passport::new(
            Some(&ColorProfile::new_display_p3()),
            &display,
            &ColorTransform::new(&ColorProfile::new_display_p3(), &display),
        );
        let far = Passport::new(
            Some(&ColorProfile::new_bt2020()),
            &display,
            &ColorTransform::new(&ColorProfile::new_bt2020(), &display),
        );

        assert!(
            far.distance > near.distance,
            "BT.2020 ({}) did not measure further from sRGB than P3 ({})",
            far.distance,
            near.distance,
        );
    }

    /// The summary is what a person reads, so it has to name the file's own
    /// space rather than describing the conversion in the abstract.
    #[test]
    fn the_summary_names_the_space_the_file_is_in() {
        let source = ColorProfile::new_display_p3();
        let display = ColorProfile::new_srgb();
        let transform = ColorTransform::new(&source, &display);
        let passport = Passport::new(Some(&source), &display, &transform);

        let summary = passport.summary();
        let named = passport.source.expect("the source was named");
        assert!(summary.contains(&named), "the summary does not name the file's space: {summary}");
        assert!(summary.contains("converted"), "the summary does not say a conversion is happening: {summary}");
    }

    /// A profile with no description of its own leaves the name empty rather
    /// than reporting whitespace or a stray terminator as a profile name.
    #[test]
    fn a_nameless_profile_is_reported_as_nameless() {
        let mut profile = ColorProfile::new_srgb();
        profile.description = Some(ProfileText::PlainString("   \0  ".to_string()));
        assert_eq!(profile_name(&profile), None, "padding was reported as a profile name");

        profile.description = None;
        assert_eq!(profile_name(&profile), None);
    }

    /// The three encodings a profile can carry its name in are all read: a
    /// viewer that handled only the modern one would leave most display
    /// profiles nameless, because the ones Windows ships are old.
    #[test]
    fn a_profile_name_is_read_in_every_encoding_it_can_carry() {
        let mut profile = ColorProfile::new_srgb();

        profile.description = Some(ProfileText::PlainString("Plain".into()));
        assert_eq!(profile_name(&profile).as_deref(), Some("Plain"));

        profile.description = Some(ProfileText::Localizable(vec![moxcms::LocalizableString {
            language: "en".into(),
            country: "US".into(),
            value: "Localised".into(),
        }]));
        assert_eq!(profile_name(&profile).as_deref(), Some("Localised"));

        profile.description = Some(ProfileText::Description(moxcms::DescriptionString {
            ascii_string: "Ascii".into(),
            unicode_language_code: 0,
            unicode_string: "Unicode".into(),
            script_code_code: 0,
            mac_string: String::new(),
        }));
        assert_eq!(profile_name(&profile).as_deref(), Some("Ascii"), "the old form's ASCII name was not read");

        // And the unicode half is the fallback when the ASCII one is empty.
        profile.description = Some(ProfileText::Description(moxcms::DescriptionString {
            ascii_string: String::new(),
            unicode_language_code: 0,
            unicode_string: "Unicode".into(),
            script_code_code: 0,
            mac_string: String::new(),
        }));
        assert_eq!(profile_name(&profile).as_deref(), Some("Unicode"));
    }

    #[test]
    fn an_untagged_file_has_no_profile() {
        assert!(profile_from(b"not an image").is_none());
        assert!(profile_from(&[]).is_none());
    }

    #[test]
    fn srgb_on_srgb_is_the_identity() {
        let srgb = ColorProfile::new_srgb();
        let transform = ColorTransform::new(&srgb, &srgb);

        assert!(
            is_near_identity(&transform.matrix),
            "the matrix should be the identity, got {:?}",
            transform.matrix
        );

        let reference = srgb_to_linear_curve();
        let worst = transform
            .decode
            .iter()
            .zip(&reference)
            .map(|(actual, expected)| (actual - expected).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 0.002, "the curve differs from sRGB by {worst}");

        assert!(transform.is_identity, "an sRGB image on an sRGB display must not be converted");
    }

    /// The case the feature exists for: a wide-gamut image on a normal display
    /// has to be brought in, or its colours come out oversaturated.
    #[test]
    fn display_p3_on_srgb_is_a_real_conversion() {
        let transform = ColorTransform::new(&ColorProfile::new_display_p3(), &ColorProfile::new_srgb());
        assert!(!transform.is_identity, "P3 to sRGB must not be the identity");

        // A saturated green in P3 is outside sRGB, so the matrix has to pull
        // the other channels negative to represent it.
        assert!(
            transform.matrix[0][1] < 0.0,
            "expected a negative red-from-green term, got {:?}",
            transform.matrix
        );
    }

    #[test]
    fn the_curves_cover_every_channel() {
        let transform = ColorTransform::new(&ColorProfile::new_srgb(), &ColorProfile::new_srgb());
        assert_eq!(transform.decode.len(), CURVE_SAMPLES * 3);
    }

    #[test]
    fn a_decode_curve_runs_from_black_to_white() {
        let transform = ColorTransform::identity();
        assert!(transform.decode[0].abs() < 0.001, "black must stay black");
        assert!((transform.decode[CURVE_SAMPLES - 1] - 1.0).abs() < 0.001, "white must stay white");
    }

    #[test]
    fn the_srgb_curve_matches_its_definition_at_the_midpoint() {
        // 0.5 encoded is a little under a quarter of the light: the standard
        // figure, and the one a wrong exponent would miss.
        assert!((srgb_to_linear(0.5) - 0.2140).abs() < 0.001);
    }

    #[test]
    fn a_parametric_srgb_curve_matches_the_analytic_one() {
        // Type 3 with the sRGB parameters.
        let srgb = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.040_45];
        for step in 0..=10 {
            let x = step as f32 / 10.0;
            let difference = (parametric(&srgb, x) - srgb_to_linear(x)).abs();
            assert!(difference < 0.001, "at {x}: {difference}");
        }
    }

    #[test]
    fn a_single_entry_lut_is_a_gamma_value() {
        // 2.2 in u8Fixed8 is 563; the curve should behave as x^2.2.
        let curve = ToneReprCurve::Lut(vec![563]);
        let expected = 0.5f32.powf(563.0 / 256.0);
        assert!((evaluate(&curve, 0.5) - expected).abs() < 0.001);
    }

    #[test]
    fn a_sampled_lut_interpolates_between_entries() {
        let curve = ToneReprCurve::Lut(vec![0, 32768, 65535]);
        assert!((evaluate(&curve, 0.0) - 0.0).abs() < 0.001);
        assert!((evaluate(&curve, 0.5) - 0.5).abs() < 0.01);
        assert!((evaluate(&curve, 1.0) - 1.0).abs() < 0.001);
    }

    #[test]
    fn an_unknown_curve_shape_falls_back_to_srgb() {
        // Two parameters match no ICC parametric type.
        assert!((parametric(&[1.0, 2.0], 0.5) - srgb_to_linear(0.5)).abs() < 0.001);
    }

    /// The conversion has to be applied in the right direction. A saturated
    /// green in Display P3 is more saturated than sRGB can show; converting it
    /// must pull it *in*, not push it further out.
    #[test]
    fn a_wide_gamut_green_comes_in_towards_srgb() {
        let transform = ColorTransform::new(&ColorProfile::new_display_p3(), &ColorProfile::new_srgb());

        // Full green in the source, already linear.
        let source = [0.0f32, 1.0, 0.0];
        let converted = apply(&transform.matrix, source);

        // Out of sRGB's reach: red and blue go negative to represent a green
        // the display cannot make.
        assert!(converted[1] > 0.8, "green should stay dominant: {converted:?}");
        assert!(
            converted[0] < 0.0 || converted[2] < 0.0,
            "a P3 green is outside sRGB and must show as out of range: {converted:?}"
        );
    }

    /// Grey has no hue in any RGB space, so a conversion between two profiles
    /// with the same white point must leave it grey — a classic sign of a
    /// matrix applied the wrong way round is a colour cast on neutrals.
    #[test]
    fn neutral_grey_survives_a_conversion_unchanged() {
        let transform = ColorTransform::new(&ColorProfile::new_display_p3(), &ColorProfile::new_srgb());
        let grey = apply(&transform.matrix, [0.5, 0.5, 0.5]);

        assert!(
            (grey[0] - grey[1]).abs() < 0.005 && (grey[1] - grey[2]).abs() < 0.005,
            "grey picked up a colour cast: {grey:?}"
        );
        assert!((grey[0] - 0.5).abs() < 0.01, "grey changed brightness: {grey:?}");
    }

    /// Converting to a wider space and back has to return where it started.
    #[test]
    fn a_round_trip_through_a_wider_space_returns_the_original() {
        let srgb = ColorProfile::new_srgb();
        let p3 = ColorProfile::new_display_p3();

        let out = ColorTransform::new(&srgb, &p3);
        let back = ColorTransform::new(&p3, &srgb);

        for colour in [[0.2, 0.7, 0.4], [1.0, 0.0, 0.0], [0.35, 0.35, 0.9]] {
            let round_tripped = apply(&back.matrix, apply(&out.matrix, colour));
            for (channel, (actual, expected)) in round_tripped.iter().zip(&colour).enumerate() {
                assert!(
                    (actual - expected).abs() < 0.005,
                    "channel {channel} of {colour:?} came back as {round_tripped:?}"
                );
            }
        }
    }

    fn apply(matrix: &[[f32; 3]; 3], colour: [f32; 3]) -> [f32; 3] {
        let mut out = [0.0; 3];
        for (row, values) in matrix.iter().enumerate() {
            out[row] = values.iter().zip(&colour).map(|(coefficient, channel)| coefficient * channel).sum();
        }
        out
    }

    #[test]
    fn a_png_without_a_profile_yields_none() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert!(profile_from(&png.into_inner()).is_none());
    }

    /// A PQ profile's reference white must land on 1.0 after the transform.
    ///
    /// The decoded PQ curve reaches 1.0 at ten thousand nits, so the 203-nit
    /// reference white decodes to about 0.0203 — and without the scale folded
    /// into the matrix, every HDR10 image would show nearly black. The scale
    /// is checked end to end here: curve times matrix, grey in, SDR white
    /// out.
    #[test]
    fn pq_reference_white_lands_on_sdr_white() {
        let cicp = moxcms::CicpProfile {
            color_primaries: 9u8.try_into().unwrap(),
            transfer_characteristics: 16u8.try_into().unwrap(),
            matrix_coefficients: 9u8.try_into().unwrap(),
            full_range: true,
        };
        let mut profile = ColorProfile::new_srgb();
        profile.update_rgb_colorimetry_from_cicp(cicp);

        let transform = ColorTransform::new(&profile, &ColorProfile::new_srgb());
        assert!(!transform.is_identity, "a PQ image must be converted");

        // The PQ code for 203 nits, decoded through the sampled curve.
        let code = 0.5806f32;
        let position = code * (CURVE_SAMPLES - 1) as f32;
        let index = position.floor() as usize;
        let fraction = position - index as f32;
        let linear = |channel: usize| {
            let row = &transform.decode[channel * CURVE_SAMPLES..(channel + 1) * CURVE_SAMPLES];
            row[index] + (row[index + 1] - row[index]) * fraction
        };

        // Grey through the matrix: each output row sums its weights.
        for (row, weights) in transform.matrix.iter().enumerate() {
            let out: f32 = (0..3).map(|column| weights[column] * linear(column)).sum();
            assert!((out - 1.0).abs() < 0.05, "PQ reference white came out at {out} on row {row}");
        }
    }

    /// A curve that is not PQ is not scaled: sRGB white stays white.
    #[test]
    fn only_pq_light_is_rescaled() {
        let transform = ColorTransform::new(&ColorProfile::new_display_p3(), &ColorProfile::new_srgb());
        // The matrix rows of a P3-to-sRGB transform sum to about 1.0 —
        // white maps to white. A stray PQ scale would blow this up 49-fold.
        for (row, weights) in transform.matrix.iter().enumerate() {
            let sum: f32 = weights.iter().sum();
            assert!((sum - 1.0).abs() < 0.02, "row {row} of an SDR transform sums to {sum}");
        }
    }

    /// The standard spaces are named by what they are, each by its own
    /// primaries and its own curve — the six together, so a description that
    /// named everything sRGB, or every curve a gamma, fails on the others.
    #[test]
    fn the_standard_spaces_are_named_by_their_primaries_and_curve() {
        let cases: [(ColorProfile, Option<&str>, &str, bool); 7] = [
            (ColorProfile::new_srgb(), Some("sRGB"), "sRGB curve", false),
            (ColorProfile::new_display_p3(), Some("Display P3"), "sRGB curve", false),
            (ColorProfile::new_adobe_rgb(), Some("Adobe RGB (1998)"), "gamma 2.2", false),
            (ColorProfile::new_pro_photo_rgb(), Some("ProPhoto RGB"), "gamma 1.8", false),
            (ColorProfile::new_bt2020_pq(), Some("BT.2020"), "PQ (SMPTE ST 2084)", true),
            (ColorProfile::new_bt2020_hlg(), Some("BT.2020"), "HLG", true),
            (ColorProfile::new_aces_cg_linear(), None, "linear", false),
        ];
        for (profile, primaries, transfer, hdr) in cases {
            let described = describe(&profile);
            assert_eq!(described.primaries, primaries, "{described:?}");
            assert_eq!(described.transfer.as_deref(), Some(transfer), "{described:?}");
            assert_eq!(described.hdr, hdr, "{described:?}");
            assert_eq!(described.space, "RGB");
        }
    }

    /// Primaries of a profile's own are not rounded to the nearest standard:
    /// a calibrated monitor's profile is a few thousandths off sRGB, and
    /// calling it sRGB would be the one wrong answer.
    #[test]
    fn primaries_of_its_own_are_not_given_a_standard_name() {
        let mut own = ColorProfile::new_srgb();
        own.red_colorant.x += 0.02;
        assert_eq!(describe(&own).primaries, None);
    }

    /// A curve stored differently per channel is said to be, rather than
    /// described by its red channel alone.
    #[test]
    fn channels_with_different_curves_are_said_to_differ() {
        let mut uneven = ColorProfile::new_srgb();
        // The built-in profile also states its curve as a code point, which
        // is read first; a profile from a file mostly does not.
        uneven.cicp = None;
        uneven.blue_trc = Some(ToneReprCurve::Lut(vec![(1.8f32 * 256.0) as u16]));
        assert_eq!(describe(&uneven).transfer.as_deref(), Some("different for each channel"));
    }

    /// A curve that is neither a named one nor a power is described by the
    /// shape it is stored as.
    #[test]
    fn a_curve_of_no_known_shape_is_described_by_its_storage() {
        let mut odd = ColorProfile::new_srgb();
        odd.cicp = None;
        let table: Vec<u16> = (0..16u32).map(|index| ((index * index * index) % 65536) as u16 * 16).collect();
        for curve in [&mut odd.red_trc, &mut odd.green_trc, &mut odd.blue_trc] {
            *curve = Some(ToneReprCurve::Lut(table.clone()));
        }
        assert_eq!(describe(&odd).transfer.as_deref(), Some("a table of 16 points"));
    }

    fn close(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> bool {
        a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    /// An untagged picture says nothing, so it is passed through on every
    /// display there is, wide or not (ADR 0005).
    #[test]
    fn an_untagged_picture_is_passed_through_on_every_display() {
        let source = Source::of(None);
        assert!(source.srgb_curve, "an untagged picture is decoded as sRGB");
        for display in [ColorProfile::new_srgb(), ColorProfile::new_display_p3(), ColorProfile::new_bt2020()] {
            assert_eq!(source.matrix_into(&display), IDENTITY);
        }
    }

    /// One picture, two displays, two matrices: the half a display decides is
    /// asked of each display, and it is the matrix a whole transform has.
    #[test]
    fn a_picture_has_a_matrix_for_each_display() {
        let p3 = ColorProfile::new_display_p3();
        let srgb = ColorProfile::new_srgb();
        let source = Source::of(Some(&p3));

        let onto_srgb = source.matrix_into(&srgb);
        assert!(
            close(&onto_srgb, &ColorTransform::new(&p3, &srgb).matrix),
            "the split disagrees with the whole transform"
        );
        assert_ne!(onto_srgb, IDENTITY, "Display P3 on an sRGB display is a conversion");
        assert_eq!(source.matrix_into(&p3), IDENTITY, "Display P3 on a Display P3 display is not");
    }

    /// The curve half decides the texture: a picture on the sRGB curve is
    /// linearised by the hardware whatever its primaries, and one on another
    /// curve goes through the shader's.
    #[test]
    fn the_curve_half_is_the_pictures_own() {
        assert!(Source::of(Some(&ColorProfile::new_display_p3())).srgb_curve, "Display P3 uses the sRGB curve");
        assert!(!Source::of(Some(&ColorProfile::new_adobe_rgb())).srgb_curve, "Adobe RGB uses a gamma of 2.2");
    }

    /// A matrix a rounding away from the identity is the identity, so an sRGB
    /// file on an sRGB display reaches the screen as the file stored it.
    #[test]
    fn a_matrix_within_a_hair_of_the_identity_is_the_identity() {
        let mut nearly = ColorProfile::new_srgb();
        // The colorants are what a profile from a file states; the built-in
        // one's code points would be read in their place.
        nearly.cicp = None;
        nearly.red_colorant.x += 0.0005;
        let srgb = ColorProfile::new_srgb();
        assert_ne!(matrix_between(&nearly, &srgb), IDENTITY, "the profile was not moved at all");
        assert_eq!(Source::of(Some(&nearly)).matrix_into(&srgb), IDENTITY);
    }

    /// An HDR surface takes scRGB, and so does a display whose colour Windows
    /// manages, so the panel's own profile is not what a picture is converted
    /// into there: the compositor does that last step, and doing it here too
    /// would convert twice.
    #[test]
    fn a_screen_windows_carries_onto_the_panel_is_converted_into_scrgb() {
        let p3 = ColorProfile::new_display_p3();
        let panel = Arc::new(p3.clone());

        let sdr = primaries_for(&panel, Range::Standard);
        assert!(Arc::ptr_eq(&sdr, &panel), "a standard-range screen is converted into its panel's profile");

        for (range, named) in [(Range::High, "scRGB (HDR)"), (Range::Managed, "scRGB (managed by Windows)")] {
            let carried = primaries_for(&panel, range);
            assert!(
                close(
                    &Source::of(Some(&p3)).matrix_into(&carried),
                    &ColorTransform::new(&p3, &ColorProfile::new_srgb()).matrix
                ),
                "{range:?}: a Display P3 picture was not converted into BT.709 primaries"
            );
            assert!(
                Arc::ptr_eq(&carried, &primaries_for(&assumed_srgb(), range)),
                "{range:?}: scRGB is one value, whatever the panel"
            );
            assert_eq!(profile_name(&carried).as_deref(), Some(named));
        }
    }

    /// A display profile is parsed once per file, and the same file hands
    /// out the same profile — until it is written again, as recalibrating a
    /// display does.
    #[test]
    fn a_display_profile_is_read_once_per_file() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let path = folder.path().join("panel.icm");
        std::fs::write(&path, ColorProfile::new_display_p3().encode().expect("encoding a profile")).expect("writing a profile");

        let mut displays = Displays::new();
        let first = displays.read(&path).expect("a profile on disk");
        let again = displays.read(&path).expect("the same profile");
        assert!(Arc::ptr_eq(&first, &again), "one file was parsed twice");
        assert_eq!(Source::of(Some(&first)).matrix_into(&ColorProfile::new_display_p3()), IDENTITY);

        std::fs::write(&path, ColorProfile::new_srgb().encode().expect("encoding a profile")).expect("writing a profile");
        let later = SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(later))
            .expect("moving the file's time");
        let recalibrated = displays.read(&path).expect("the profile written again");
        assert!(!Arc::ptr_eq(&first, &recalibrated), "a profile written again was not read again");
        assert_eq!(Source::of(Some(&recalibrated)).matrix_into(&ColorProfile::new_srgb()), IDENTITY);

        assert!(displays.read(&folder.path().join("none.icm")).is_none());
    }

    /// No display, or one Windows cannot name a profile for, is sRGB — the
    /// one value, so two such screens are the same colour.
    #[test]
    fn a_display_with_no_profile_is_taken_as_srgb() {
        let mut displays = Displays::new();
        assert!(Arc::ptr_eq(&displays.of(None), &assumed_srgb()));
        assert!(Arc::ptr_eq(&displays.of(Some(r"\\.\NO-SUCH-DISPLAY")), &assumed_srgb()));
    }

    /// The display a window is on is asked by its name, and for the primary
    /// display that has to be the answer the `DISPLAY` driver gave up to
    /// v0.46 — the one machine-wide question this replaced.
    #[cfg(windows)]
    #[test]
    fn the_primary_display_is_read_by_its_name_as_by_the_driver() {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{CreateDCW, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromPoint};
        use windows::core::w;

        // SAFETY: plain queries; the struct is sized for the extended form.
        let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }.as_bool() {
            crate::testing::skip("this session has no display");
            return;
        }
        let end = info.szDevice.iter().position(|unit| *unit == 0).unwrap_or(info.szDevice.len());
        let device = String::from_utf16_lossy(&info.szDevice[..end]);

        // SAFETY: as in `display_profile_path`; `profile_path_of` releases it.
        let by_driver = profile_path_of(unsafe { CreateDCW(w!("DISPLAY"), None, None, None) });
        let by_name = display_profile_path(&device);
        if by_driver.is_none() && by_name.is_none() {
            eprintln!("nothing to compare: Windows names no profile for {device} here");
            return;
        }
        assert_eq!(by_name, by_driver, "{device} was read as another display's profile");
    }
}
