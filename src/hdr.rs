//! Choosing the output signal: standard range, or high.
//!
//! The decision has two halves, and keeping them apart is what makes it
//! testable without a GPU. What the surface *can* do is a capability question
//! — `SurfaceCapabilities` answers it once and it does not change. What the
//! display is doing *right now* is a live question — the HDR toggle in Windows
//! moves it while the viewer is open, so it is asked again every frame's worth
//! of reconfiguration and the swapchain follows.
//!
//! nitid asks both, because either alone gets it wrong: configuring an HDR
//! surface on a display in SDR mode costs a wider frame buffer and buys
//! nothing, and refusing to configure one because the display is in SDR *now*
//! would leave the viewer stuck in SDR after the user turns HDR on.
//!
//! There is a third answer between the two. Windows can manage the colour of
//! a standard-range display itself (automatic colour management, ACM): the
//! desktop is composed in scRGB there as on an HDR one, and eight-bit pixels
//! are taken as sRGB and carried onto the panel by the compositor. Converting
//! into the panel's profile there as well would convert twice, so such a
//! display gets the extended surface too — see
//! `docs/adr/0061-windows-manages-the-colour-of-some-displays.md`.
//!
//! On DX12 two HDR paths are reachable, both measured on the author's machine:
//! `ExtendedSrgbLinear` on `Rgba16Float` (scRGB) and `Bt2100Pq` on
//! `Rgb10a2Unorm` (HDR10). nitid takes scRGB — see
//! `docs/adr/0013-hdr-output-goes-through-scrgb.md`.

use wgpu::{SurfaceCapabilities, SurfaceColorSpace, TextureFormat};

/// What becomes of the numbers after nitid has written them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    /// They reach the panel as they are, so they have to be in the panel's
    /// own primaries already.
    #[default]
    Standard,
    /// Windows carries them onto the panel, and white is as bright as the
    /// panel goes: a standard-range display under automatic colour
    /// management.
    Managed,
    /// Windows carries them onto the panel, and there is light above white: a
    /// display in HDR.
    High,
}

/// The format and colour space the surface is configured with, and what
/// Windows does with what is written there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub format: TextureFormat,
    pub color_space: SurfaceColorSpace,
    pub range: Range,
}

impl Output {
    /// Whether the shader must write extended-range linear light rather than
    /// sRGB-encoded values clamped to 0..1.
    ///
    /// Said of the surface, not of the display: a display whose colour
    /// Windows manages takes the same light with nothing above white.
    pub fn is_extended(self) -> bool {
        self.color_space.is_hdr()
    }

    /// Whether the surface applies the sRGB transfer function on write.
    ///
    /// True only for an `*Srgb` texture format; the colour space does not
    /// encode for us.
    pub fn encodes_srgb(self) -> bool {
        self.format.is_srgb()
    }
}

/// The extended-range linear pair: linear light above 1.0 drives
/// brighter-than-SDR output, which is exactly what the shader already
/// produces on its way to the sRGB encoder. Light below zero is as much part
/// of it: that is how scRGB writes a colour outside BT.709's triangle.
const fn scrgb(range: Range) -> Output {
    Output {
        format: TextureFormat::Rgba16Float,
        color_space: SurfaceColorSpace::ExtendedSrgbLinear,
        range,
    }
}

/// Pick the output for a surface, given what it supports, how much headroom
/// the display reports, and whether Windows manages its colour.
///
/// `managed` is asked only of a display with no headroom — one with it is in
/// HDR, where the answer is known. `headroom` is `DisplayHdrInfo::tone_map_headroom`: the linear multiplier of
/// SDR white the display can drive. `None` means the platform would not say,
/// and is treated as SDR — guessing HDR on an unknown display would show a
/// picture nobody asked for.
pub fn choose(capabilities: &SurfaceCapabilities, headroom: Option<f32>, managed: impl FnOnce() -> bool) -> Output {
    let range = if wants_hdr(headroom) {
        Range::High
    } else if managed() {
        Range::Managed
    } else {
        Range::Standard
    };
    if range == Range::Standard {
        return standard(capabilities, Range::Standard);
    }
    let extended = scrgb(range);
    if supports(capabilities, extended) {
        return extended;
    }
    // The compositor still takes the eight bits as sRGB and carries them onto
    // the panel: the light above white is lost, and whose primaries to
    // convert into is not.
    standard(capabilities, Range::Managed)
}

/// Whether the display has room above SDR white worth reaching for.
///
/// The threshold is deliberately above 1.0 rather than at it: a display that
/// reports exactly its SDR white as its peak has no headroom to drive, and a
/// hair over that is measurement noise, not a picture the viewer can show.
fn wants_hdr(headroom: Option<f32>) -> bool {
    matches!(headroom, Some(headroom) if headroom > HEADROOM_THRESHOLD)
}

/// How much brighter than SDR white a display must go before nitid asks for an
/// HDR surface. A tenth of a stop of headroom would not be visible and would
/// still cost the wider buffer.
const HEADROOM_THRESHOLD: f32 = 1.05;

/// Whether the surface can be configured with this format and colour space.
fn supports(capabilities: &SurfaceCapabilities, output: Output) -> bool {
    let Some(wanted) = output.color_space.to_color_spaces() else {
        // `Auto` names no flag; it is supported wherever the format is listed.
        return capabilities.formats.contains(&output.format);
    };
    capabilities.color_spaces(output.format).contains(wanted)
}

/// The standard-range output: an sRGB format so the hardware encodes on write,
/// which is both free and correctly filtered.
///
/// Falls back to the surface's preferred format when none is sRGB — a
/// configuration nitid has not met, but one where showing the picture beats
/// refusing to open a window.
fn standard(capabilities: &SurfaceCapabilities, range: Range) -> Output {
    let format = capabilities
        .formats
        .iter()
        .copied()
        .find(TextureFormat::is_srgb)
        .unwrap_or_else(|| capabilities.formats.first().copied().unwrap_or(TextureFormat::Bgra8UnormSrgb));

    Output {
        format,
        color_space: SurfaceColorSpace::Auto,
        range,
    }
}

/// Whether Windows composes the display named `device` — the `\\.\DISPLAY1`
/// that `MonitorHandle::name` gives — in scRGB, taking eight-bit pixels as
/// sRGB and carrying them onto the panel itself.
///
/// True under automatic colour management and in HDR alike. `false` when
/// there is no telling, which is what every Windows before it did.
///
/// `NITID_MANAGED_DISPLAY=1` answers yes whatever the display does: a display
/// that can do this has to be provisioned for it, and most machines — a test
/// runner's among them — have none. Nothing in normal use sets it.
pub fn colour_is_managed(device: Option<&str>) -> bool {
    if std::env::var_os("NITID_MANAGED_DISPLAY").is_some_and(|value| value != "0") {
        return true;
    }
    #[cfg(windows)]
    {
        device.is_some_and(advanced_color::is_active)
    }
    #[cfg(not(windows))]
    {
        let _ = device;
        false
    }
}

/// Windows' own word for the mode a display is composed in: "advanced
/// colour", of which HDR and automatic colour management are the two kinds.
#[cfg(windows)]
mod advanced_color {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    use windows::Win32::Foundation::{ERROR_SUCCESS, LUID};

    /// `DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2`, answered since
    /// Windows 11 24H2. The bindings do not name it yet.
    const GET_ADVANCED_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(15);

    /// `DISPLAYCONFIG_ADVANCED_COLOR_MODE_SDR`: composed in eight bits, in
    /// the display's own colours. The other modes are WCG and HDR.
    const MODE_SDR: i32 = 0;

    /// `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2`, as `wingdi.h` lays it out.
    #[repr(C)]
    #[derive(Default)]
    struct AdvancedColorInfo2 {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        flags: u32,
        color_encoding: i32,
        bits_per_color_channel: u32,
        active_color_mode: i32,
    }

    /// Whether the display is composed in scRGB now, whichever kind.
    pub fn is_active(device: &str) -> bool {
        target_of(device).is_some_and(|(adapter, target)| by_mode(adapter, target).or_else(|| by_flags(adapter, target)).unwrap_or(false))
    }

    /// The mode that is active, on a Windows that names it.
    fn by_mode(adapter: LUID, target: u32) -> Option<bool> {
        let mut info = AdvancedColorInfo2 {
            header: header::<AdvancedColorInfo2>(GET_ADVANCED_COLOR_INFO_2, adapter, target),
            ..Default::default()
        };
        // SAFETY: the header states the type and the size of the live
        // structure it begins, which bounds what is written.
        let asked = unsafe { DisplayConfigGetDeviceInfo(&mut info.header) };
        (asked == ERROR_SUCCESS.0 as i32).then_some(info.active_color_mode != MODE_SDR)
    }

    /// What an older Windows says instead: whether a kind of advanced colour
    /// is on.
    fn by_flags(adapter: LUID, target: u32) -> Option<bool> {
        let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: header::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, adapter, target),
            ..Default::default()
        };
        // SAFETY: as above.
        let asked = unsafe { DisplayConfigGetDeviceInfo(&mut info.header) };
        // SAFETY: both arms of the union are the same thirty-two bits.
        (asked == ERROR_SUCCESS.0 as i32).then(|| says_enabled(unsafe { info.Anonymous.value }))
    }

    /// `advancedColorEnabled`, the second bit: "a type of advanced color is
    /// enabled". The first says only that the display could.
    pub(super) fn says_enabled(flags: u32) -> bool {
        flags & 0b10 != 0
    }

    fn header<T>(asks: DISPLAYCONFIG_DEVICE_INFO_TYPE, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
        DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: asks,
            size: size_of::<T>() as u32,
            adapterId: adapter,
            id,
        }
    }

    /// The panel at the end of the desktop `device` names. The desktop has
    /// the name, and the panel has the colour mode.
    fn target_of(device: &str) -> Option<(LUID, u32)> {
        let (mut paths, mut modes) = (0u32, 0u32);
        // SAFETY: two live counters, written with how much room is needed.
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) } != ERROR_SUCCESS {
            return None;
        }
        let mut active = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_infos = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        // SAFETY: both buffers hold the counts passed beside them. A display
        // plugged in between the two calls makes this one fail rather than
        // write past them.
        let asked = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut paths,
                active.as_mut_ptr(),
                &mut modes,
                mode_infos.as_mut_ptr(),
                None,
            )
        };
        if asked != ERROR_SUCCESS {
            return None;
        }

        active.iter().take(paths as usize).find_map(|path| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, path.sourceInfo.adapterId, path.sourceInfo.id),
                ..Default::default()
            };
            // SAFETY: as in `by_mode`.
            let asked = unsafe { DisplayConfigGetDeviceInfo(&mut source.header) };
            let name = source.viewGdiDeviceName;
            let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
            (asked == ERROR_SUCCESS.0 as i32 && String::from_utf16_lossy(&name[..end]) == device).then_some((path.targetInfo.adapterId, path.targetInfo.id))
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The structure is written by Windows, so its size and the place of
        /// the mode in it are `wingdi.h`'s to say.
        #[test]
        fn the_structure_is_laid_out_as_windows_lays_it() {
            assert_eq!(size_of::<AdvancedColorInfo2>(), 36);
            assert_eq!(std::mem::offset_of!(AdvancedColorInfo2, flags), 20);
            assert_eq!(std::mem::offset_of!(AdvancedColorInfo2, active_color_mode), 32);
        }

        /// The two questions are about one display, so they must agree about
        /// it — on every display this machine has, in whatever mode it is.
        #[test]
        fn the_two_questions_agree_about_every_display() {
            let mut seen = 0;
            for number in 1..=8 {
                let Some((adapter, target)) = target_of(&format!(r"\\.\DISPLAY{number}")) else {
                    continue;
                };
                seen += 1;
                let flags = by_flags(adapter, target);
                eprintln!("DISPLAY{number}: mode {:?}, flags {flags:?}", by_mode(adapter, target));
                if let (Some(mode), Some(flags)) = (by_mode(adapter, target), flags) {
                    assert_eq!(mode, flags, "DISPLAY{number}");
                }
            }
            eprintln!("{seen} displays answered");
            assert_eq!(target_of(r"\\.\NO-SUCH-DISPLAY"), None);
            assert!(!is_active(r"\\.\NO-SUCH-DISPLAY"));
        }
    }
}

#[cfg(test)]
mod tests {
    use wgpu::SurfaceColorSpaces;

    use super::*;

    /// Capabilities shaped like the ones DX12 reports on the author's machine:
    /// four 8-bit formats in sRGB, `Rgb10a2Unorm` also in PQ, and
    /// `Rgba16Float` only in extended linear.
    fn windows_capabilities() -> SurfaceCapabilities {
        SurfaceCapabilities {
            formats: vec![
                TextureFormat::Bgra8UnormSrgb,
                TextureFormat::Rgba8UnormSrgb,
                TextureFormat::Bgra8Unorm,
                TextureFormat::Rgba8Unorm,
                TextureFormat::Rgb10a2Unorm,
                TextureFormat::Rgba16Float,
            ],
            format_capabilities: vec![
                capability(TextureFormat::Bgra8UnormSrgb, SurfaceColorSpaces::SRGB),
                capability(TextureFormat::Rgba8UnormSrgb, SurfaceColorSpaces::SRGB),
                capability(TextureFormat::Bgra8Unorm, SurfaceColorSpaces::SRGB),
                capability(TextureFormat::Rgba8Unorm, SurfaceColorSpaces::SRGB),
                capability(TextureFormat::Rgb10a2Unorm, SurfaceColorSpaces::SRGB | SurfaceColorSpaces::BT2100_PQ),
                capability(TextureFormat::Rgba16Float, SurfaceColorSpaces::EXTENDED_SRGB_LINEAR),
            ],
            ..Default::default()
        }
    }

    fn capability(format: TextureFormat, color_spaces: SurfaceColorSpaces) -> wgpu::SurfaceFormatCapabilities {
        wgpu::SurfaceFormatCapabilities { format, color_spaces }
    }

    #[test]
    fn a_display_with_headroom_gets_the_extended_linear_surface() {
        let output = choose(&windows_capabilities(), Some(7.7), || {
            panic!("a display in HDR was asked whether Windows manages it")
        });

        assert_eq!(output, scrgb(Range::High));
        assert!(output.is_extended());
        // The format is not an `*Srgb` one, so the shader must not hand it
        // sRGB-encoded values.
        assert!(!output.encodes_srgb());
    }

    #[test]
    fn a_display_in_sdr_mode_stays_on_the_srgb_surface() {
        // What the author's laptop reports with the Windows HDR toggle off:
        // the panel is capable, `tone_map_headroom` is 1.0 all the same.
        let output = choose(&windows_capabilities(), Some(1.0), || false);

        assert!(!output.is_extended());
        assert_eq!(output.range, Range::Standard);
        assert!(output.encodes_srgb(), "an SDR surface should let the hardware encode");
    }

    /// Automatic colour management: no light above white, and Windows carries
    /// the picture onto the panel. The wide surface is the only way to say a
    /// colour outside sRGB to it.
    #[test]
    fn a_display_windows_manages_gets_the_extended_surface_without_being_hdr() {
        for headroom in [Some(1.0), None] {
            let output = choose(&windows_capabilities(), headroom, || true);
            assert!(output.is_extended(), "headroom {headroom:?}");
            assert_eq!(output.range, Range::Managed, "headroom {headroom:?}");
        }
    }

    #[test]
    fn an_unknown_headroom_is_treated_as_standard_range() {
        // No platform figure is not a licence to guess: a viewer that decided
        // for itself would show HDR on a display that cannot take it.
        let output = choose(&windows_capabilities(), None, || false);

        assert_eq!(output.range, Range::Standard);
        assert!(!output.is_extended());
    }

    #[test]
    fn headroom_a_hair_over_one_is_not_headroom() {
        // Measurement noise, not a picture. The wider buffer would cost real
        // memory for nothing visible.
        assert_eq!(choose(&windows_capabilities(), Some(1.01), || false).range, Range::Standard);
    }

    #[test]
    fn a_surface_without_the_extended_linear_pair_stays_standard() {
        // A GPU reporting `Rgba16Float` for `Auto` only — the historical
        // arrangement — must not be configured for HDR on the strength of the
        // format alone: the colour space is what makes it extended range.
        let capabilities = SurfaceCapabilities {
            formats: vec![TextureFormat::Bgra8UnormSrgb, TextureFormat::Rgba16Float],
            format_capabilities: vec![
                capability(TextureFormat::Bgra8UnormSrgb, SurfaceColorSpaces::SRGB),
                capability(TextureFormat::Rgba16Float, SurfaceColorSpaces::SRGB),
            ],
            ..Default::default()
        };

        for (headroom, managed) in [(Some(7.7), false), (Some(1.0), true)] {
            let output = choose(&capabilities, headroom, || managed);
            assert!(!output.is_extended());
            assert_eq!(output.format, TextureFormat::Bgra8UnormSrgb);
            // Windows composes the display in scRGB all the same, and takes
            // these eight bits as sRGB.
            assert_eq!(output.range, Range::Managed);
        }
    }

    #[test]
    fn a_surface_with_no_srgb_format_still_yields_something_to_draw_on() {
        let capabilities = SurfaceCapabilities {
            formats: vec![TextureFormat::Bgra8Unorm],
            format_capabilities: vec![capability(TextureFormat::Bgra8Unorm, SurfaceColorSpaces::SRGB)],
            ..Default::default()
        };

        let output = choose(&capabilities, Some(1.0), || false);
        assert_eq!(output.format, TextureFormat::Bgra8Unorm);
        assert!(!output.encodes_srgb(), "a non-sRGB format leaves the encoding to the shader");
    }
}
