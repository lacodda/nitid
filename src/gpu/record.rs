//! What reached the window, written to a file.
//!
//! `NITID_FRAME_RECORD=<file>` has every frame of the main window read back
//! from the very texture that is about to be presented and saved over the last
//! one, as a PNG or a BMP by what the file is called: the first is smaller, the
//! second takes no time to write. It is how the chrome is looked at where there is no
//! screen to photograph, and how a colour is measured where it matters: past
//! the shader, past the interface, in what the window was given.
//!
//! Costs a comparison with `None` when it is not asked for: the swapchain is
//! not even made readable then.

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use half::f16;

/// The variable that asks for it.
const VAR: &str = "NITID_FRAME_RECORD";

/// Where the frames go.
pub struct Record {
    path: PathBuf,
}

impl Record {
    /// The record this run was asked for, if it was.
    pub fn asked() -> Option<Self> {
        std::env::var_os(VAR).filter(|path| !path.is_empty()).map(|path| Self { path: path.into() })
    }

    /// Whether frames are recorded in this run: a swapchain has to be told
    /// before its first frame that it will be read.
    pub fn is_asked() -> bool {
        std::env::var_os(VAR).is_some_and(|path| !path.is_empty())
    }

    /// Write the frame drawn on `texture`, which has been submitted and not
    /// presented yet.
    ///
    /// Written beside the file and moved over it, so whoever waits for the
    /// record never reads half of one.
    pub fn take(&self, device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Result<()> {
        let (width, height) = (texture.width(), texture.height());
        let pixels = read(device, queue, texture)?;
        let image = image::RgbImage::from_raw(width, height, pixels).context("the frame is not the size it says it is")?;
        let format = image::ImageFormat::from_path(&self.path).context("a frame is recorded as .png or .bmp")?;
        let mut beside = OsString::from(&self.path);
        beside.push(".part");
        image
            .save_with_format(&beside, format)
            .with_context(|| format!("writing {}", self.path.display()))?;
        std::fs::rename(&beside, &self.path).with_context(|| format!("writing {}", self.path.display()))
    }
}

/// The frame's pixels as eight-bit sRGB, top row first.
pub(super) fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Result<Vec<u8>> {
    let format = texture.format();
    let pixel = format.block_copy_size(None).context("the frame's format has no size")?;
    // Rows of a copy are padded to a boundary the device names.
    let row = (texture.width() * pixel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("nitid frame record"),
        size: u64::from(row) * u64::from(texture.height()),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("nitid frame record"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    queue.submit(Some(encoder.finish()));
    buffer.map_async(wgpu::MapMode::Read, .., |_| {});
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .context("waiting for the frame")?;
    let bytes = buffer.slice(..).get_mapped_range().context("reading the frame")?;

    let mut pixels = Vec::with_capacity((texture.width() * texture.height() * 3) as usize);
    for line in bytes.chunks_exact(row as usize) {
        for texel in line[..(texture.width() * pixel) as usize].chunks_exact(pixel as usize) {
            pixels.extend(eight_bit(format, texel)?);
        }
    }
    Ok(pixels)
}

/// One pixel as it would look written in eight bits.
///
/// A high dynamic range surface carries linear light where 1.0 is the white of
/// a document; anything brighter is held to that white, since a PNG of this
/// kind has nothing above it.
fn eight_bit(format: wgpu::TextureFormat, texel: &[u8]) -> Result<[u8; 3]> {
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb, Rgba16Float};
    Ok(match format {
        Rgba8Unorm | Rgba8UnormSrgb => [texel[0], texel[1], texel[2]],
        Bgra8Unorm | Bgra8UnormSrgb => [texel[2], texel[1], texel[0]],
        Rgba16Float => [0, 2, 4].map(|at| encoded(f16::from_le_bytes([texel[at], texel[at + 1]]).to_f32())),
        other => bail!("a frame in {other:?} cannot be recorded"),
    })
}

/// Linear light as an sRGB byte.
fn encoded(light: f32) -> u8 {
    let light = light.clamp(0.0, 1.0);
    let value = if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055 * light.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three orders a surface hands its channels over in come out as one,
    /// and light is written the way a picture is.
    #[test]
    fn a_pixel_is_the_same_whatever_the_surface_calls_it() {
        use wgpu::TextureFormat::{Bgra8Unorm, Rgb10a2Unorm, Rgba8UnormSrgb, Rgba16Float};
        assert_eq!(eight_bit(Rgba8UnormSrgb, &[11, 14, 17, 255]).unwrap(), [11, 14, 17]);
        assert_eq!(eight_bit(Bgra8Unorm, &[17, 14, 11, 255]).unwrap(), [11, 14, 17]);
        // sRGB #0b0e11 as light, and a highlight past the white of a page.
        let light: Vec<u8> = [0.003_346_5, 0.004_391_4, 0.005_605_4, 1.0]
            .iter()
            .flat_map(|light| f16::from_f32(*light).to_le_bytes())
            .collect();
        assert_eq!(eight_bit(Rgba16Float, &light).unwrap(), [11, 14, 17]);
        let bright: Vec<u8> = [4.0, 1.0, 0.0, 1.0].iter().flat_map(|light| f16::from_f32(*light).to_le_bytes()).collect();
        assert_eq!(eight_bit(Rgba16Float, &bright).unwrap(), [255, 255, 0]);
        assert!(eight_bit(Rgb10a2Unorm, &[0; 4]).is_err(), "a format nobody reads was read as something");
    }
}
