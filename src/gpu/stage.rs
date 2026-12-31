//! A window that is not there: the frame a window would be given, drawn into
//! a texture and read back.
//!
//! The device is Windows' own software renderer (WARP), not the graphics card
//! of whoever runs the tests. Two cards round an edge differently, and a test
//! runner has none; WARP is in every Windows and draws the same frame on all
//! of them, so a picture approved on one machine can be held to on another.

use super::{Overlay, Pane, Pictures, Slot, record};
use crate::color;
use crate::hdr::{Output, Range};
use crate::image_source::{DecodedImage, Orientation};
use crate::view::View;

/// What an ordinary display gets, which is what the pictures are approved on.
const OUTPUT: Output = Output {
    format: wgpu::TextureFormat::Rgba8UnormSrgb,
    color_space: wgpu::SurfaceColorSpace::Auto,
    range: Range::Standard,
};

/// A device to draw on, kept from one scene to the next.
pub struct Stage {
    pictures: Pictures,
}

/// One window on it, with an interface of its own.
pub struct Window<'a> {
    pictures: &'a mut Pictures,
    layer: Overlay,
    size: (u32, u32),
    view: View,
    target: wgpu::Texture,
}

impl Stage {
    /// `None` where there is no software renderer: not Windows.
    pub fn new() -> Option<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
        Some(Self {
            pictures: Pictures::new(device, queue, false, OUTPUT, color::assumed_srgb()),
        })
    }

    /// A window `size` pixels large with `image` fitted into it.
    pub fn window(&mut self, size: (u32, u32), image: &DecodedImage) -> Window<'_> {
        self.pictures.set_image(image, None);
        let target = self.pictures.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nitid stage"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OUTPUT.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        Window {
            layer: Overlay::new(&self.pictures.device, OUTPUT, size),
            view: View::new((image.width, image.height), size, 1.0),
            pictures: &mut self.pictures,
            size,
            target,
        }
    }
}

impl Window<'_> {
    /// Draw a frame the way the viewer draws one, and read it back.
    ///
    /// `textures` is what every frame laid out so far has brought: the last
    /// one draws with glyphs an earlier one handed over.
    pub fn look(&mut self, jobs: &[egui::ClippedPrimitive], textures: &egui::TexturesDelta, pixels_per_point: f32) -> image::RgbImage {
        let target = self.target.create_view(&wgpu::TextureViewDescriptor::default());
        let pane = Pane {
            slot: Slot::Main,
            rect: (0, 0, self.size.0, self.size.1),
            view: &self.view,
            orientation: Orientation::Normal,
        };
        self.pictures.compose(
            &target,
            self.size,
            OUTPUT,
            &color::assumed_srgb(),
            &[pane],
            Some(super::Painted {
                layer: &mut self.layer,
                jobs,
                textures,
                pixels_per_point,
            }),
        );
        let pixels = record::read(&self.pictures.device, &self.pictures.queue, &self.target).expect("reading the frame back");
        image::RgbImage::from_raw(self.size.0, self.size.1, pixels).expect("a frame the size of its window")
    }
}
