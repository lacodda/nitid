//! Where the image sits inside the window: zoom, pan, and the fit rules.
//!
//! The state here is deliberately free of any GPU or windowing type — it is
//! plain geometry, so the rules that users feel (zoom lands where the cursor
//! is, a small image is not blown up to fill the window) are testable without
//! a device or a surface.

/// Zoom limits. Below the floor an image is a speck; above the ceiling the
/// screen shows a handful of texels and further zoom carries no information.
const MIN_SCALE: f32 = 0.02;
const MAX_SCALE: f32 = 64.0;

/// How large, on its longer side, any picture may be made whatever its size: an
/// icon drawn for sixteen pixels is looked at closely by its author, and a
/// vector one stays sharp all the way here.
const MAX_SIDE: f32 = 8192.0;

/// One notch of the wheel multiplies the scale by this factor, which keeps
/// zooming geometric: every notch covers the same visual distance whether the
/// image is tiny or huge.
const WHEEL_STEP: f32 = 1.1;

/// How the image should be scaled when it is loaded or the window resizes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FitMode {
    /// Fit inside the window, never enlarging beyond 100%.
    #[default]
    Fit,
    /// One image pixel per logical screen pixel — "100%" as the user reads it.
    Actual,
    /// The user has zoomed or panned; the viewer leaves the framing alone.
    Free,
}

/// The placement of one image inside one window, in physical pixels.
///
/// Compared whole by the second screen, which draws only when what it shows
/// has moved; no field is ever NaN, so equality means what it says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Size of the image after its EXIF orientation is applied.
    image: (f32, f32),
    /// Size of the drawing surface.
    window: (f32, f32),
    /// Image pixels per physical screen pixel.
    scale: f32,
    /// Physical pixels per logical pixel, as the display reports it.
    ///
    /// "100%" means one image pixel per *logical* pixel: on a 200% display an
    /// image shown at one texel per physical pixel is half the size the user
    /// sees it at everywhere else, which reads as a bug rather than fidelity.
    scale_factor: f32,
    /// Offset of the image centre from the window centre.
    offset: (f32, f32),
    mode: FitMode,
    /// The framing the loupe interrupted, kept while it is held down.
    ///
    /// `Some` means the loupe is up. What is stored is the whole framing the
    /// user had — scale, offset and mode — because that is what letting go has
    /// to put back, and reconstructing it from a rule ("go back to fit") would
    /// be right only for the framing that happens to be the default.
    held: Option<Held>,
}

/// A framing set aside for the loupe to give back.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    scale: f32,
    offset: (f32, f32),
    mode: FitMode,
}

impl View {
    /// Frame a freshly loaded image: fit it to the window.
    ///
    /// `window` is in physical pixels; `scale_factor` is what the display
    /// reports, so 1.0 on a standard monitor and 2.0 at 200%.
    pub fn new(image: (u32, u32), window: (u32, u32), scale_factor: f32) -> Self {
        let mut view = Self {
            image: (image.0.max(1) as f32, image.1.max(1) as f32),
            window: (window.0.max(1) as f32, window.1.max(1) as f32),
            scale: 1.0,
            scale_factor: if scale_factor.is_finite() && scale_factor > 0.0 { scale_factor } else { 1.0 },
            offset: (0.0, 0.0),
            mode: FitMode::Fit,
            held: None,
        };
        view.fit();
        view
    }

    /// Zoom as the user reads it: 1.0 is one image pixel per logical pixel.
    pub fn scale(&self) -> f32 {
        self.scale / self.scale_factor
    }

    /// Image pixels per physical pixel.
    ///
    /// The renderer works from [`scaled_size`](Self::scaled_size), which folds
    /// this in already; the raw factor is what the geometry tests check.
    #[cfg(test)]
    pub fn physical_scale(&self) -> f32 {
        self.scale
    }

    pub fn mode(&self) -> FitMode {
        self.mode
    }

    /// Offset of the image centre from the window centre, in physical pixels.
    pub fn offset(&self) -> (f32, f32) {
        self.offset
    }

    /// The image size on screen at the current scale.
    pub fn scaled_size(&self) -> (f32, f32) {
        (self.image.0 * self.scale, self.image.1 * self.scale)
    }

    /// Which part of the picture the window is showing, as fractions of the
    /// whole image: `(left, top, width, height)`, each in 0..=1.
    ///
    /// This is what the minimap draws its frame from, and it is stated in
    /// fractions rather than pixels for the reason the zoom lock states its
    /// position that way: the minimap is a picture of the image at whatever
    /// size it happens to be drawn, and a rectangle in image pixels would have
    /// to be converted at every call site that has a different size.
    ///
    /// The whole image visible — fitted, or zoomed out past the window — is
    /// `(0.0, 0.0, 1.0, 1.0)`, which is what tells a minimap that its frame
    /// would cover everything and there is nothing to point at.
    ///
    /// Measured on the framing that is on screen, not the one the loupe is
    /// holding aside: the minimap answers "what am I looking at", and while
    /// the loupe is down what the user is looking at is the loupe.
    pub fn visible_fraction(&self) -> (f32, f32, f32, f32) {
        let (width, height) = self.scaled_size();
        if width <= 0.0 || height <= 0.0 {
            return (0.0, 0.0, 1.0, 1.0);
        }

        // How much of each axis fits in the window, as a fraction of the
        // image. Clamped at 1: an image smaller than the window shows all of
        // itself, and the surplus window is not part of the picture.
        let span_x = (self.window.0 / width).min(1.0);
        let span_y = (self.window.1 / height).min(1.0);

        // The window's centre, as a fraction of the image. A positive offset
        // moves the image right, which moves the window left over it — hence
        // the minus.
        let centre_x = 0.5 - self.offset.0 / width;
        let centre_y = 0.5 - self.offset.1 / height;

        // Held inside the picture, so a frame never hangs off the minimap.
        // Panning is clamped already, but an image narrower than the window on
        // one axis is centred by that clamp rather than pinned, and the
        // arithmetic above has to agree with what is on screen.
        let left = (centre_x - span_x / 2.0).clamp(0.0, 1.0 - span_x);
        let top = (centre_y - span_y / 2.0).clamp(0.0, 1.0 - span_y);
        (left, top, span_x, span_y)
    }

    /// Carry this framing onto a different picture, for the zoom lock.
    ///
    /// Unlike [`rebase`](Self::rebase), the two images are not the same
    /// picture: they are neighbours in a folder, and may be any size. What
    /// carries over is what the user set — the zoom as they read it, and where
    /// in the frame they were looking, as a fraction of the image.
    ///
    /// The fraction is what makes a series comparable. Holding the pixel
    /// offset instead would drift across images of different sizes; holding
    /// the fraction puts the same part of each picture under the same part of
    /// the window, which is the whole point of stepping through frames of one
    /// scene.
    ///
    /// `Fit` is not carried: it is the default rather than a choice, and each
    /// image answers it for itself. `Actual` is a choice — "show me this
    /// pixel for pixel" — so it carries, which is how a series is walked at
    /// 100% to compare sharpness.
    ///
    /// A loupe held down at the moment of the step carries nothing of itself:
    /// what is carried is the framing underneath it. Looking closely at one
    /// frame is not a decision about the next one.
    pub fn carry_onto(&self, image: (u32, u32), window: (u32, u32), scale_factor: f32) -> Self {
        let (scale, offset, mode) = self.settled();
        let mut next = Self::new(image, window, scale_factor);
        match mode {
            FitMode::Fit => return next,
            FitMode::Actual => {
                next.set_actual();
                return next;
            }
            FitMode::Free => {}
        }

        // The zoom the user reads, restated in the new view's physical terms.
        next.scale = (scale / self.scale_factor * next.scale_factor).clamp(MIN_SCALE, MAX_SCALE);
        next.mode = FitMode::Free;

        // Where they were looking, as a fraction of the image, mapped onto
        // whatever the new image's overhang allows.
        let fraction = self.looking_at_with(scale, offset);
        let (width, height) = next.scaled_size();
        let limit_x = ((width - next.window.0) / 2.0).max(0.0);
        let limit_y = ((height - next.window.1) / 2.0).max(0.0);
        next.offset = (fraction.0 * limit_x, fraction.1 * limit_y);
        next.clamp_offset();
        next
    }

    /// Frame another picture over the same part of the scene this one shows,
    /// at the same size on screen — the framing of the pinned picture in a
    /// comparison, worked out from the one the person is steering.
    ///
    /// Matched by content rather than by pixel scale. Two frames of a burst
    /// are the same size and come out identical either way; the difference
    /// is a cover exported at 2000 pixels beside its 4000-pixel original,
    /// where holding the pixel scale would show twice as much of one as of the
    /// other and a blink between them would be a jump rather than a
    /// difference. So the zoom carried is the zoom *relative to the whole
    /// picture filling the pane* — uncapped, unlike `fit`, whose 100% ceiling
    /// would put a small picture and a large one at different sizes — and the
    /// place carried is the point of the picture at the pane's centre, as a
    /// fraction of the image.
    ///
    /// Taken from the framing on screen, the loupe included: a look through
    /// it is a look at both pictures, which is what the loupe is for while
    /// comparing sharpness. The result holds no loupe of its own — it is
    /// worked out again for every frame, and nothing lets go of it.
    pub fn matched(&self, image: (u32, u32)) -> Self {
        self.framed_as(image, (self.window.0 as u32, self.window.1 as u32), self.scale_factor)
    }

    /// The same framing on another screen: the same part of the picture,
    /// taking the same share of a window of another size — what the other
    /// display shows of what the main window shows.
    ///
    /// By content, for the reason a comparison is: a laptop and a television
    /// differ in pixels many times over, and holding the pixel scale would
    /// show the room a corner of what the person at the laptop sees. Holding
    /// the share means "what I see is what they see", which is the promise a
    /// second screen has to keep — a zoom into a face at the laptop is the
    /// same face, filling the television the way it fills the laptop.
    pub fn on_screen(&self, window: (u32, u32), scale_factor: f32) -> Self {
        self.framed_as((self.image.0 as u32, self.image.1 as u32), window, scale_factor)
    }

    /// The general form of the two above: `image` framed in `window` over the
    /// part of the scene this view shows, at the same share of its window.
    fn framed_as(&self, image: (u32, u32), window: (u32, u32), scale_factor: f32) -> Self {
        let mut other = Self {
            image: (image.0.max(1) as f32, image.1.max(1) as f32),
            window: (window.0.max(1) as f32, window.1.max(1) as f32),
            scale: 1.0,
            scale_factor: if scale_factor.is_finite() && scale_factor > 0.0 {
                scale_factor
            } else {
                self.scale_factor
            },
            offset: (0.0, 0.0),
            mode: self.mode,
            held: None,
        };

        let relative = self.scale / self.filling_scale();
        other.scale = (relative * other.filling_scale()).clamp(MIN_SCALE, other.deepest());

        let (width, height) = self.scaled_size();
        let centre = (0.5 - self.offset.0 / width, 0.5 - self.offset.1 / height);
        let (other_width, other_height) = other.scaled_size();
        other.offset = ((0.5 - centre.0) * other_width, (0.5 - centre.1) * other_height);
        other.clamp_offset();
        other
    }

    /// The largest scale this picture may be zoomed to.
    fn deepest(&self) -> f32 {
        MAX_SCALE.max(MAX_SIDE / self.image.0.max(self.image.1))
    }

    /// The scale at which the whole picture just fills the window, with no
    /// ceiling: the ruler a matched framing is measured against.
    fn filling_scale(&self) -> f32 {
        (self.window.0 / self.image.0).min(self.window.1 / self.image.1).max(f32::MIN_POSITIVE)
    }

    /// Where in the frame the user is looking, as a fraction of the pan range.
    ///
    /// Zero is centred; ±1 is against an edge. Expressed this way it means the
    /// same thing on an image of any size, which is what the zoom lock needs.
    #[cfg(test)]
    fn looking_at(&self) -> (f32, f32) {
        let (scale, offset, _) = self.settled();
        self.looking_at_with(scale, offset)
    }

    /// The same, for a framing that is not the one on screen — the one the
    /// loupe is holding.
    fn looking_at_with(&self, scale: f32, offset: (f32, f32)) -> (f32, f32) {
        let (width, height) = (self.image.0 * scale, self.image.1 * scale);
        let limit_x = ((width - self.window.0) / 2.0).max(0.0);
        let limit_y = ((height - self.window.1) / 2.0).max(0.0);
        (
            if limit_x > 0.0 { offset.0 / limit_x } else { 0.0 },
            if limit_y > 0.0 { offset.1 / limit_y } else { 0.0 },
        )
    }

    /// Swap in an image of the same picture at a different resolution,
    /// keeping the framing the user is looking at.
    ///
    /// This is the thumbnail-to-full-image handover. The two differ in pixel
    /// count but show the same thing, so the scale is rebased to keep the
    /// picture the same size on screen: a thumbnail at 8x becomes a full image
    /// at 1x without anything appearing to move.
    pub fn rebase(&mut self, image: (u32, u32)) {
        let width = image.0.max(1) as f32;
        let height = image.1.max(1) as f32;
        let ratio = self.image.0 / width;

        self.image = (width, height);
        // The framing the loupe is holding is in the old resolution's terms
        // too, so it is rebased alongside the one on screen — otherwise
        // letting go after a thumbnail-to-full handover would restore a zoom
        // meant for an image several times smaller.
        if let Some(held) = self.held.as_mut() {
            match held.mode {
                FitMode::Free => held.scale = (held.scale * ratio).clamp(MIN_SCALE, MAX_SCALE),
                // Recomputed on release from the size that is current then.
                FitMode::Fit | FitMode::Actual => {}
            }
        }

        // `Fit` and `Actual` are recomputed from the new size; only a framing
        // the user chose has to be carried across by hand.
        match self.mode {
            FitMode::Fit => self.fit(),
            FitMode::Actual => self.set_actual(),
            FitMode::Free => {
                self.scale = (self.scale * ratio).clamp(MIN_SCALE, MAX_SCALE);
                self.clamp_offset();
            }
        }
    }

    /// React to a resized window, preserving whatever framing is in force.
    ///
    /// A window dragged to another monitor changes both size and scale factor
    /// in one event, so both are taken here.
    pub fn resize(&mut self, window: (u32, u32), scale_factor: f32) {
        self.window = (window.0.max(1) as f32, window.1.max(1) as f32);
        if scale_factor.is_finite() && scale_factor > 0.0 {
            self.scale_factor = scale_factor;
        }
        match self.mode {
            FitMode::Fit => self.fit(),
            FitMode::Actual => self.set_actual(),
            // Free framing is the user's; only the clamp is re-applied.
            FitMode::Free => self.clamp_offset(),
        }
    }

    /// Scale the image to fit the window, never enlarging past 100%.
    ///
    /// Enlarging a thumbnail to fill a 4K window shows nothing but
    /// interpolation, so "fit" means "fit if it is too large".
    pub fn fit(&mut self) {
        let by_width = self.window.0 / self.image.0;
        let by_height = self.window.1 / self.image.1;
        // The ceiling is 100% as the user reads it, which on a scaled display
        // is more than one texel per physical pixel.
        self.scale = by_width.min(by_height).min(self.scale_factor).clamp(MIN_SCALE, MAX_SCALE);
        self.offset = (0.0, 0.0);
        self.mode = FitMode::Fit;
    }

    /// Show the image at one image pixel per logical pixel.
    pub fn set_actual(&mut self) {
        self.scale = self.scale_factor.clamp(MIN_SCALE, MAX_SCALE);
        self.offset = (0.0, 0.0);
        self.mode = FitMode::Actual;
        self.clamp_offset();
    }

    /// Toggle between fitting the window and 100%.
    pub fn toggle_fit_actual(&mut self) {
        if self.mode == FitMode::Actual {
            self.fit();
        } else {
            self.set_actual();
        }
    }

    /// Zoom by `notches` wheel steps, keeping the image point under the cursor
    /// stationary. `cursor` is in physical pixels from the window's top-left.
    ///
    /// Anchoring to the cursor is what makes zoom feel like moving a loupe
    /// rather than resizing a picture: without it every zoom is followed by a
    /// corrective pan.
    pub fn zoom_at(&mut self, notches: f32, cursor: (f32, f32)) {
        self.zoom_at_step(notches, cursor, WHEEL_STEP);
    }

    /// The same, with the per-notch factor the settings ask for.
    ///
    /// Kept multiplicative whatever the step: zooming stays geometric, so
    /// every notch covers the same visual distance whether the image is tiny
    /// or huge, and only how far one notch goes is a matter of taste.
    pub fn zoom_at_step(&mut self, notches: f32, cursor: (f32, f32), step: f32) {
        let target = (self.scale * step.powf(notches)).clamp(MIN_SCALE, self.deepest());
        self.zoom_to_at(target, cursor);
    }

    /// Zoom to an absolute scale, keeping the point under `cursor` fixed.
    pub fn zoom_to_at(&mut self, scale: f32, cursor: (f32, f32)) {
        let target = scale.clamp(MIN_SCALE, self.deepest());
        if (target - self.scale).abs() < f32::EPSILON {
            return;
        }

        // Cursor relative to the window centre, where the image is anchored.
        let from_centre = (cursor.0 - self.window.0 / 2.0, cursor.1 - self.window.1 / 2.0);
        // The image-space point under the cursor must not move, so the offset
        // absorbs the change in scale around that point.
        let ratio = target / self.scale;
        self.offset = (
            from_centre.0 - (from_centre.0 - self.offset.0) * ratio,
            from_centre.1 - (from_centre.1 - self.offset.1) * ratio,
        );
        self.scale = target;
        self.mode = FitMode::Free;
        self.clamp_offset();
    }

    /// Which pixel of the displayed image sits under a window position.
    ///
    /// `cursor` is in physical pixels from the window's top-left; the answer
    /// is in pixels of the image *as shown*, so it follows the zoom, the pan
    /// and — because `image` is the oriented size — a turned picture. `None`
    /// when the position is not over the image at all, which is what stops the
    /// eyedropper reporting a colour for the scene beside a fitted photograph.
    ///
    /// Plain geometry, kept here with the rest of it: the renderer knows where
    /// the picture is drawn but has no business answering questions about it,
    /// and this way the mapping is tested without a device.
    pub fn pixel_under(&self, cursor: (f32, f32)) -> Option<(u32, u32)> {
        let (width, height) = self.scaled_size();
        if width <= 0.0 || height <= 0.0 || self.scale <= 0.0 {
            return None;
        }
        let top_left = (
            self.window.0 / 2.0 + self.offset.0 - width / 2.0,
            self.window.1 / 2.0 + self.offset.1 - height / 2.0,
        );
        let point = ((cursor.0 - top_left.0) / self.scale, (cursor.1 - top_left.1) / self.scale);

        // Outside the picture is not a pixel of it. Checked before the cast,
        // because a negative float becomes a very large `u32`.
        if point.0 < 0.0 || point.1 < 0.0 || point.0 >= self.image.0 || point.1 >= self.image.1 {
            return None;
        }
        Some((point.0 as u32, point.1 as u32))
    }

    /// Where a screen position falls in the picture, held inside it.
    ///
    /// Unlike [`pixel_under`](Self::pixel_under), a position outside the image
    /// is not `None` but the nearest edge. The two answer different questions
    /// and both are wanted: the eyedropper must refuse to name a colour for
    /// the scene beside a fitted photograph, while a crop drag that runs past
    /// the edge means "to the edge" and would be maddening if it stopped
    /// responding there.
    ///
    /// The result may equal the image's width or height — it is a position
    /// *between* pixels, which is what an edge of a rectangle is. A crop of
    /// the whole picture has its far corner at `(width, height)`, and a
    /// mapping that clamped to the last pixel could never express it.
    pub fn point_in_image(&self, cursor: (f32, f32)) -> (f32, f32) {
        let (width, height) = self.scaled_size();
        if width <= 0.0 || height <= 0.0 || self.scale <= 0.0 {
            return (0.0, 0.0);
        }
        let top_left = (
            self.window.0 / 2.0 + self.offset.0 - width / 2.0,
            self.window.1 / 2.0 + self.offset.1 - height / 2.0,
        );
        (
            ((cursor.0 - top_left.0) / self.scale).clamp(0.0, self.image.0),
            ((cursor.1 - top_left.1) / self.scale).clamp(0.0, self.image.1),
        )
    }

    /// Where a point of the picture is drawn on screen.
    ///
    /// The inverse of [`point_in_image`](Self::point_in_image), so the crop
    /// box can be kept in image coordinates — where the file is cropped — and
    /// still be drawn in the right place after a zoom or a pan.
    pub fn point_on_screen(&self, point: (f32, f32)) -> (f32, f32) {
        let (width, height) = self.scaled_size();
        let top_left = (
            self.window.0 / 2.0 + self.offset.0 - width / 2.0,
            self.window.1 / 2.0 + self.offset.1 - height / 2.0,
        );
        (top_left.0 + point.0 * self.scale, top_left.1 + point.1 * self.scale)
    }

    /// Whether the loupe is up.
    pub fn loupe_held(&self) -> bool {
        self.held.is_some()
    }

    /// Hold the current framing aside and jump to 100% under the cursor.
    ///
    /// The loupe answers the question a fitted photograph cannot: is this
    /// actually sharp? At fit, a 24-megapixel frame is shown at a tenth of its
    /// size and every picture looks sharp — the check needs one image pixel per
    /// screen pixel, at the place the eye is already on, without the pan and
    /// zoom and pan back that would otherwise cost.
    ///
    /// Holding rather than toggling is what makes it a loupe: the framing
    /// comes back by itself, so there is no mode to be left in and nothing to
    /// undo. A second call while it is up does nothing — a key repeat is one
    /// press held down, and taking the held framing from itself would leave
    /// 100% as the thing to return to.
    pub fn hold_loupe(&mut self, cursor: (f32, f32)) {
        if self.held.is_some() {
            return;
        }
        self.held = Some(Held {
            scale: self.scale,
            offset: self.offset,
            mode: self.mode,
        });

        // 100% as the user reads it, which on a scaled display is more than
        // one texel per physical pixel — the same rule `set_actual` follows.
        let target = self.scale_factor.clamp(MIN_SCALE, MAX_SCALE);
        // `zoom_to_at` returns early when the scale is already there, which
        // would leave the cursor unanswered on an image already at 100%. The
        // framing is still held, so letting go still restores the place.
        self.zoom_to_at(target, cursor);
    }

    /// Give back the framing the loupe interrupted.
    ///
    /// Does nothing if the loupe was not up, so a key release with no press
    /// behind it — the window regained focus mid-press, say — cannot invent a
    /// framing to jump to.
    pub fn release_loupe(&mut self) {
        let Some(held) = self.held.take() else {
            return;
        };
        // `Fit` and `Actual` are rules rather than numbers, so they are asked
        // again: the window may have been resized or moved to another display
        // while the loupe was up, and a stored scale would restore the framing
        // that window used to have.
        match held.mode {
            FitMode::Fit => self.fit(),
            FitMode::Actual => self.set_actual(),
            FitMode::Free => {
                self.scale = held.scale;
                self.offset = held.offset;
                self.mode = FitMode::Free;
                self.clamp_offset();
            }
        }
    }

    /// The framing the user set, which is the held one while the loupe is up.
    ///
    /// What the loupe shows is a look, not a decision: stepping to the next
    /// image or resizing the window must act on the framing the user chose,
    /// or a glance through the loupe would silently become the new framing of
    /// everything after it.
    fn settled(&self) -> (f32, (f32, f32), FitMode) {
        match self.held {
            Some(held) => (held.scale, held.offset, held.mode),
            None => (self.scale, self.offset, self.mode),
        }
    }

    /// Drag the image by a mouse delta in physical pixels.
    pub fn pan(&mut self, delta: (f32, f32)) {
        if delta.0 == 0.0 && delta.1 == 0.0 {
            return;
        }
        self.offset = (self.offset.0 + delta.0, self.offset.1 + delta.1);
        self.mode = FitMode::Free;
        self.clamp_offset();
    }

    /// Keep the image from being dragged off-screen.
    ///
    /// An axis smaller than the window stays centred on that axis; a larger one
    /// may be panned until its edge meets the window edge, and no further.
    fn clamp_offset(&mut self) {
        let (width, height) = self.scaled_size();
        let limit_x = ((width - self.window.0) / 2.0).max(0.0);
        let limit_y = ((height - self.window.1) / 2.0).max(0.0);
        self.offset = (self.offset.0.clamp(-limit_x, limit_x), self.offset.1.clamp(-limit_y, limit_y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    /// A view on an ordinary, unscaled display.
    fn view(image: (u32, u32), window: (u32, u32)) -> View {
        View::new(image, window, 1.0)
    }

    /// The crop box is stored in image coordinates and drawn in screen ones,
    /// so the two mappings have to be exact inverses. If they are not, the box
    /// drifts away from the pointer that is dragging it — by a little at fit,
    /// and by a lot zoomed in, which is the case a person would actually hit.
    ///
    /// Checked across zoom, pan and a scaled display together, because each of
    /// the three enters the arithmetic at a different place.
    #[test]
    fn a_point_of_the_picture_survives_the_trip_to_the_screen_and_back() {
        for scale_factor in [1.0, 1.5, 2.0] {
            let mut view = View::new((1600, 1200), (900, 700), scale_factor);
            for (zoom, pan) in [(0.0, (0.0, 0.0)), (5.0, (30.0, -40.0)), (-4.0, (-120.0, 90.0))] {
                if zoom != 0.0 {
                    view.zoom_at(zoom, (450.0, 350.0));
                }
                view.pan(pan);

                for point in [(0.0, 0.0), (1.0, 1.0), (800.0, 600.0), (1599.0, 1199.0), (1600.0, 1200.0)] {
                    let there_and_back = view.point_in_image(view.point_on_screen(point));
                    assert!(
                        about(there_and_back.0, point.0) && about(there_and_back.1, point.1),
                        "at {scale_factor}x, zoom {zoom}, pan {pan:?}: {point:?} came back as {there_and_back:?}",
                    );
                }
            }
        }
    }

    /// Off the picture is the nearest edge, not a refusal and not a wild
    /// number: a crop drag that runs past the edge means "to the edge".
    #[test]
    fn a_point_outside_the_picture_is_held_at_its_edge() {
        let view = view((1600, 1200), (900, 700));
        let far = view.point_in_image((-5000.0, -5000.0));
        assert_eq!(far, (0.0, 0.0), "a point above and left of the picture was not held at its corner");

        let beyond = view.point_in_image((99999.0, 99999.0));
        assert_eq!(beyond, (1600.0, 1200.0), "a point past the far corner was not held there");

        // The far edge is the picture's size, not its last pixel: a crop of
        // the whole picture has its corner there, and clamping to 1599 could
        // never express it.
        assert!(beyond.0 > 1599.0, "the far edge was clamped to the last pixel rather than to the edge");
    }

    #[test]
    fn fit_shrinks_a_large_image_to_the_window() {
        let view = view((2000, 1000), (1000, 1000));
        assert!(about(view.scale(), 0.5));
        assert_eq!(view.offset(), (0.0, 0.0));
    }

    #[test]
    fn fit_never_enlarges_a_small_image() {
        let view = view((100, 80), (1000, 1000));
        assert!(about(view.scale(), 1.0));
        assert_eq!(view.mode(), FitMode::Fit);
    }

    #[test]
    fn actual_size_is_one_to_one() {
        let mut view = view((4000, 3000), (800, 600));
        view.set_actual();
        assert!(about(view.scale(), 1.0));
        assert_eq!(view.mode(), FitMode::Actual);
    }

    /// The bug this guards against was visible on a 200% display: an image
    /// smaller than the surface in physical pixels sat at a quarter of the
    /// window, because "do not enlarge" was measured in physical pixels.
    #[test]
    fn a_scaled_display_shows_an_image_at_the_size_the_user_expects() {
        // 1200x800 image, 1280x800 logical window at 200% -> 2560x1600.
        let view = View::new((1200, 800), (2560, 1600), 2.0);

        // Read as 100% by the user...
        assert!(about(view.scale(), 1.0));
        // ...which is two texels per logical pixel on this display.
        assert!(about(view.physical_scale(), 2.0));
        // The image covers most of the window rather than a quarter of it.
        let (width, _) = view.scaled_size();
        assert!(width > 2000.0, "the image spans only {width} physical pixels");
    }

    #[test]
    fn a_scaled_display_still_fits_an_image_too_large_for_the_window() {
        let view = View::new((8000, 6000), (2560, 1600), 2.0);
        assert!(view.physical_scale() < 1.0);
        // A pixel of slack: fitting divides and multiplies by the same size,
        // so the fitted axis lands a rounding step either side of exact.
        let (width, height) = view.scaled_size();
        assert!(width <= 2561.0 && height <= 1601.0, "the fitted image spans {width}x{height}");
    }

    #[test]
    fn toggling_returns_to_the_fitted_framing() {
        let mut view = view((4000, 3000), (800, 600));
        let fitted = view.scale();

        view.toggle_fit_actual();
        assert!(about(view.scale(), 1.0));
        view.toggle_fit_actual();
        assert!(about(view.scale(), fitted));
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor_in_place() {
        let mut view = view((1000, 1000), (1000, 1000));
        let cursor = (250.0, 400.0);

        // The image point under the cursor before zooming...
        let before = image_point_under(&view, cursor);
        view.zoom_at(6.0, cursor);
        let after = image_point_under(&view, cursor);

        assert!(view.scale() > 1.0);
        assert!(about(before.0, after.0), "{before:?} vs {after:?}");
        assert!(about(before.1, after.1), "{before:?} vs {after:?}");
    }

    /// Which image-space pixel sits beneath a window position.
    fn image_point_under(view: &View, cursor: (f32, f32)) -> (f32, f32) {
        let (width, height) = view.scaled_size();
        let (offset_x, offset_y) = view.offset();
        let top_left = (view.window.0 / 2.0 + offset_x - width / 2.0, view.window.1 / 2.0 + offset_y - height / 2.0);
        ((cursor.0 - top_left.0) / view.physical_scale(), (cursor.1 - top_left.1) / view.physical_scale())
    }

    /// A bigger step per notch moves further in one notch, and the zoom
    /// stays geometric either way: two notches are one notch squared.
    #[test]
    fn the_zoom_step_setting_decides_how_far_one_notch_goes() {
        let centre = (500.0, 400.0);

        let mut gentle = View::new((4000, 3000), (1000, 800), 1.0);
        gentle.zoom_at_step(1.0, centre, 1.1);

        let mut brisk = View::new((4000, 3000), (1000, 800), 1.0);
        brisk.zoom_at_step(1.0, centre, 1.5);

        assert!(brisk.scale() > gentle.scale(), "the larger step did not zoom further");

        let mut twice = View::new((4000, 3000), (1000, 800), 1.0);
        twice.zoom_at_step(2.0, centre, 1.5);
        let once = brisk.scale();
        let fitted = View::new((4000, 3000), (1000, 800), 1.0).scale();
        // Two notches from the same start is the one-notch factor squared.
        let expected = fitted * 1.5 * 1.5;
        assert!(
            (twice.scale() - expected).abs() < 0.001,
            "two notches came out at {} rather than {expected} (one notch reached {once})",
            twice.scale()
        );
    }

    /// Sixty-four times a sixteen-pixel icon is still smaller than the window.
    #[test]
    fn a_small_picture_is_zoomed_until_it_is_large() {
        let mut view = view((16, 8), (1000, 1000));
        view.zoom_at(500.0, (500.0, 500.0));
        assert!(about(view.scaled_size().0, MAX_SIDE), "it stopped at {:?}", view.scaled_size());
    }

    #[test]
    fn zoom_is_bounded_at_both_ends() {
        let mut view = view((1000, 1000), (1000, 1000));
        view.zoom_at(500.0, (500.0, 500.0));
        assert!(view.physical_scale() <= MAX_SCALE);

        view.zoom_at(-5000.0, (500.0, 500.0));
        assert!(view.physical_scale() >= MIN_SCALE);
    }

    #[test]
    fn an_image_smaller_than_the_window_stays_centred_when_panned() {
        let mut view = view((200, 200), (1000, 1000));
        view.pan((300.0, -200.0));
        assert_eq!(view.offset(), (0.0, 0.0));
    }

    #[test]
    fn a_zoomed_image_pans_no_further_than_its_edge() {
        let mut view = view((1000, 1000), (500, 500));
        view.set_actual();
        view.pan((10_000.0, 10_000.0));

        // Half the overhang on each axis: (1000 - 500) / 2.
        assert!(about(view.offset().0, 250.0));
        assert!(about(view.offset().1, 250.0));
    }

    #[test]
    fn resizing_reflows_a_fitted_image_but_leaves_a_free_one() {
        let mut fitted = view((2000, 2000), (1000, 1000));
        fitted.resize((500, 500), 1.0);
        assert!(about(fitted.scale(), 0.25));

        let mut free = view((2000, 2000), (1000, 1000));
        free.zoom_at(3.0, (500.0, 500.0));
        let scale = free.scale();
        free.resize((500, 500), 1.0);
        assert!(about(free.scale(), scale));
    }

    #[test]
    fn moving_to_another_monitor_rescales_a_fitted_image() {
        let mut view = View::new((400, 400), (1000, 1000), 1.0);
        assert!(about(view.physical_scale(), 1.0));

        // The same window dragged onto a 200% display.
        view.resize((2000, 2000), 2.0);
        assert!(about(view.scale(), 1.0));
        assert!(about(view.physical_scale(), 2.0));
    }

    /// The zoom lock's whole purpose: step through frames of one scene and
    /// each arrives at the same magnification over the same part of the
    /// picture, so the difference between them is what moves.
    #[test]
    fn the_lock_carries_the_zoom_and_the_place_onto_the_next_image() {
        let mut first = view((4000, 3000), (1000, 800));
        first.set_actual();
        // Look at the top-left corner rather than the middle.
        first.pan((10_000.0, 10_000.0));
        let zoom = first.scale();
        let place = first.looking_at();

        // The next frame of the same shoot: identical dimensions.
        let next = first.carry_onto((4000, 3000), (1000, 800), 1.0);

        assert!(about(next.scale(), zoom), "the zoom changed: {} vs {zoom}", next.scale());
        assert!(about(next.looking_at().0, place.0), "the horizontal place moved");
        assert!(about(next.looking_at().1, place.1), "the vertical place moved");
        // Same size, same framing: the offsets themselves match too.
        assert!(about(next.offset().0, first.offset().0));
        assert!(about(next.offset().1, first.offset().1));
    }

    /// The place is held as a fraction, so a neighbour of another size shows
    /// the corresponding part of itself rather than drifting by pixels.
    #[test]
    fn the_lock_holds_the_same_part_of_a_differently_sized_neighbour() {
        let mut first = view((4000, 3000), (1000, 800));
        first.zoom_to_at(2.0, (500.0, 400.0));
        first.pan((10_000.0, 0.0));
        assert!(about(first.looking_at().0, 1.0), "the fixture is not against the edge");

        // Half the size, same aspect: still against the same edge.
        let next = first.carry_onto((2000, 1500), (1000, 800), 1.0);
        assert!(about(next.scale(), first.scale()), "the zoom did not carry");
        assert!(about(next.looking_at().0, 1.0), "the place did not carry onto a smaller neighbour");
    }

    /// `Fit` is the default rather than a choice, so it is not carried: each
    /// image is fitted for itself. `Actual` *is* a choice — "show me this
    /// pixel for pixel" — and carries, which is how a series is walked at
    /// 100% to compare sharpness.
    #[test]
    fn the_lock_carries_a_choice_but_not_the_default() {
        let fitted = view((4000, 3000), (1000, 800));
        assert_eq!(fitted.mode(), FitMode::Fit);
        let next = fitted.carry_onto((800, 600), (1000, 800), 1.0);
        assert_eq!(next.mode(), FitMode::Fit, "a fitted framing was carried instead of recomputed");
        // A small neighbour is shown at 100%, not shrunk to the big one's fit.
        assert!(about(next.scale(), 1.0), "the small neighbour came out at {}", next.scale());

        let mut actual = view((4000, 3000), (1000, 800));
        actual.set_actual();
        let next = actual.carry_onto((800, 600), (1000, 800), 1.0);
        assert_eq!(next.mode(), FitMode::Actual, "100% did not carry to the next image");
        assert!(about(next.scale(), 1.0));
    }

    /// A neighbour that fits in the window has nothing to pan, so the carried
    /// place has nowhere to go — and must not push it off centre.
    #[test]
    fn the_lock_does_not_shift_a_neighbour_that_fits() {
        let mut first = view((4000, 3000), (1000, 800));
        first.set_actual();
        first.pan((10_000.0, 10_000.0));

        let next = first.carry_onto((200, 150), (1000, 800), 1.0);
        assert_eq!(next.offset(), (0.0, 0.0), "a neighbour smaller than the window was pushed off centre");
    }

    /// The zoom the user reads is what carries, not the physical scale: the
    /// same series stepped through on a 200% display must not double.
    #[test]
    fn the_lock_carries_the_zoom_the_user_reads() {
        let mut first = View::new((4000, 3000), (1000, 800), 1.0);
        first.zoom_to_at(2.0, (500.0, 400.0));

        let next = first.carry_onto((4000, 3000), (2000, 1600), 2.0);
        assert!(about(next.scale(), 2.0), "the zoom read {} on the scaled display", next.scale());
        assert!(about(next.physical_scale(), 4.0), "the physical scale did not follow the display");
    }

    /// Two frames of one burst are the same size, and the pinned one has to
    /// sit exactly under the framing of the one being steered — any drift is
    /// a difference the comparison would invent.
    #[test]
    fn a_matched_picture_of_the_same_size_is_framed_identically() {
        let mut steered = view((6000, 4000), (900, 800));
        steered.zoom_at(9.0, (200.0, 300.0));
        steered.pan((-140.0, 60.0));

        let pinned = steered.matched((6000, 4000));
        assert!(
            about(pinned.scale(), steered.scale()),
            "the zoom drifted: {} vs {}",
            pinned.scale(),
            steered.scale()
        );
        assert!(about(pinned.offset().0, steered.offset().0) && about(pinned.offset().1, steered.offset().1));
    }

    /// A cover exported at half the size of its original shows the same part
    /// of the picture at the same size on screen — matched by content, not by
    /// pixel scale, or a blink between them would be a jump.
    #[test]
    fn a_matched_picture_of_another_size_shows_the_same_part_at_the_same_size() {
        let mut steered = view((4000, 3000), (1000, 800));
        steered.zoom_at(6.0, (700.0, 250.0));
        steered.pan((90.0, -40.0));

        let pinned = steered.matched((2000, 1500));
        let (steered_width, steered_height) = steered.scaled_size();
        let (pinned_width, pinned_height) = pinned.scaled_size();
        assert!(
            about(steered_width, pinned_width) && about(steered_height, pinned_height),
            "the two are drawn at different sizes"
        );

        let (a, b) = (steered.visible_fraction(), pinned.visible_fraction());
        for (left, right) in [(a.0, b.0), (a.1, b.1), (a.2, b.2), (a.3, b.3)] {
            assert!((left - right).abs() < 0.001, "the panes show different parts: {a:?} vs {b:?}");
        }
    }

    /// `fit` stops at 100%, so a small picture fitted into a pane is drawn at
    /// its own size while a large one fills it. Matched against that ceiling
    /// the two would come out at different sizes; matched against the pane
    /// they do not.
    #[test]
    fn a_small_picture_fitted_is_matched_at_its_size_on_screen() {
        let steered = view((500, 400), (1000, 800));
        assert!(about(steered.scale(), 1.0), "the fixture is not held at 100%");

        let pinned = steered.matched((5000, 4000));
        assert!(
            about(pinned.scaled_size().0, 500.0),
            "the large picture came out {} wide",
            pinned.scaled_size().0
        );
    }

    /// Pictures of different shapes cannot overlap exactly, but the point
    /// at the centre of the pane is the same point of each.
    #[test]
    fn a_matched_picture_of_another_shape_keeps_the_point_at_the_centre() {
        let mut steered = view((3000, 2000), (800, 800));
        steered.zoom_to_at(1.0, (400.0, 400.0));
        steered.pan((600.0, 300.0));

        let pinned = steered.matched((2000, 3000));
        let centre = |view: &View| {
            let (width, height) = view.scaled_size();
            (0.5 - view.offset().0 / width, 0.5 - view.offset().1 / height)
        };
        let (a, b) = (centre(&steered), centre(&pinned));
        assert!((a.0 - b.0).abs() < 0.001 && (a.1 - b.1).abs() < 0.001, "the centres differ: {a:?} vs {b:?}");
    }

    /// What the eyedropper is built on: a window position names a pixel of
    /// the picture, and the answer follows the framing.
    #[test]
    fn a_window_position_names_the_pixel_under_it() {
        // A 100x100 image centred in a 300x300 window at 100%: it occupies
        // 100..200 on both axes.
        let mut view = view((100, 100), (300, 300));
        view.set_actual();

        assert_eq!(view.pixel_under((150.0, 150.0)), Some((50, 50)), "the middle of the picture");
        assert_eq!(view.pixel_under((100.0, 100.0)), Some((0, 0)), "the top-left pixel");
        // The last pixel, not one past it: 199.x still lands on pixel 99.
        assert_eq!(view.pixel_under((199.9, 199.9)), Some((99, 99)), "the bottom-right pixel");
    }

    /// The scene beside a fitted photograph is not part of it, and reporting a
    /// colour there would be reporting the viewer's own background as if it
    /// were the picture's.
    #[test]
    fn a_position_off_the_picture_names_no_pixel() {
        let mut view = view((100, 100), (300, 300));
        view.set_actual();

        assert_eq!(view.pixel_under((50.0, 150.0)), None, "left of the picture");
        assert_eq!(view.pixel_under((250.0, 150.0)), None, "right of the picture");
        assert_eq!(view.pixel_under((150.0, 50.0)), None, "above the picture");
        assert_eq!(view.pixel_under((150.0, 250.0)), None, "below the picture");
        // And exactly one past the last pixel is already outside.
        assert_eq!(view.pixel_under((200.0, 150.0)), None, "one past the right edge");
    }

    /// Zooming and panning move the picture under the cursor, so the same
    /// window position names a different pixel — which is the whole point.
    #[test]
    fn the_pixel_named_follows_the_zoom_and_the_pan() {
        let mut view = view((400, 400), (200, 200));
        view.set_actual();
        // Centred: the middle of the window is the middle of the image.
        assert_eq!(view.pixel_under((100.0, 100.0)), Some((200, 200)));

        // Panned to the top-left corner of the picture.
        view.pan((10_000.0, 10_000.0));
        assert_eq!(view.pixel_under((0.0, 0.0)), Some((0, 0)), "the corner did not follow the pan");

        // At 2x every image pixel covers two window pixels. A fresh view,
        // built before the shadowing binding above is in scope.
        let mut zoomed = View::new((400, 400), (200, 200), 1.0);
        zoomed.zoom_to_at(2.0, (100.0, 100.0));
        let first = zoomed.pixel_under((100.0, 100.0)).expect("over the picture");
        let second = zoomed.pixel_under((102.0, 100.0)).expect("over the picture");
        assert_eq!(second.0 - first.0, 1, "two window pixels should be one image pixel at 2x");
    }

    /// A fitted picture is shown smaller than it is, so one window pixel
    /// covers several of the image's — the answer has to be in the image's own
    /// pixels, not the screen's.
    #[test]
    fn the_pixel_named_is_the_images_own_even_when_shrunk() {
        // 1000x1000 fitted into a 250x250 window: a quarter scale.
        let view = view((1000, 1000), (250, 250));
        assert!(view.scale() < 0.3, "the fixture is not actually shrunk");

        let middle = view.pixel_under((125.0, 125.0)).expect("over the picture");
        assert!(
            (490..=510).contains(&middle.0) && (490..=510).contains(&middle.1),
            "the middle of a shrunk picture named {middle:?} rather than its centre pixel",
        );
    }

    /// A scaled display multiplies the physical pixels without changing which
    /// pixel of the file is under the cursor.
    #[test]
    fn a_scaled_display_names_the_same_pixel() {
        // The same picture and logical framing on a 200% display.
        let mut plain = View::new((400, 400), (800, 800), 1.0);
        plain.set_actual();
        let mut scaled = View::new((400, 400), (1600, 1600), 2.0);
        scaled.set_actual();

        // The centre of the window, in each one's physical pixels.
        assert_eq!(plain.pixel_under((400.0, 400.0)), scaled.pixel_under((800.0, 800.0)));
    }

    #[test]
    fn a_degenerate_view_names_no_pixel_rather_than_panicking() {
        let view = view((0, 0), (0, 0));
        // Whatever it answers, it must not panic or invent a pixel outside a
        // picture that has none.
        if let Some((x, y)) = view.pixel_under((0.0, 0.0)) {
            assert!(x < 1 && y < 1, "a degenerate view named pixel ({x}, {y})");
        }
    }

    /// What the loupe is for: a fitted photograph is shown too small to judge
    /// sharpness, and holding the key answers the question at the place the
    /// eye is already on.
    #[test]
    fn the_loupe_shows_a_fitted_image_at_a_hundred_percent_under_the_cursor() {
        let mut view = view((4000, 3000), (1000, 800));
        assert!(view.scale() < 0.3, "the fixture is not actually fitted small");

        let cursor = (250.0, 200.0);
        let before = image_point_under(&view, cursor);
        view.hold_loupe(cursor);

        assert!(about(view.scale(), 1.0), "the loupe came out at {}", view.scale());
        let after = image_point_under(&view, cursor);
        assert!(about(before.0, after.0), "the loupe moved the picture sideways: {before:?} vs {after:?}");
        assert!(about(before.1, after.1), "the loupe moved the picture vertically: {before:?} vs {after:?}");
    }

    /// Letting go puts back what was there, exactly — the loupe is a look,
    /// not a change.
    #[test]
    fn letting_go_restores_the_framing_exactly() {
        let mut view = view((4000, 3000), (1000, 800));
        view.zoom_to_at(0.4, (500.0, 400.0));
        view.pan((120.0, -60.0));
        let (scale, offset, mode) = (view.scale(), view.offset(), view.mode());

        view.hold_loupe((250.0, 200.0));
        assert!(view.loupe_held());
        view.release_loupe();

        assert!(!view.loupe_held());
        assert!(about(view.scale(), scale), "the zoom came back as {} rather than {scale}", view.scale());
        assert!(about(view.offset().0, offset.0), "the horizontal place moved");
        assert!(about(view.offset().1, offset.1), "the vertical place moved");
        assert_eq!(view.mode(), mode);
    }

    /// A key held down repeats. Every repeat but the first must be ignored, or
    /// the second one would store 100% as the framing to return to and letting
    /// go would leave the user where the loupe put them.
    #[test]
    fn a_repeated_press_does_not_swallow_the_framing_to_return_to() {
        let mut view = view((4000, 3000), (1000, 800));
        let fitted = view.scale();

        view.hold_loupe((250.0, 200.0));
        view.hold_loupe((250.0, 200.0));
        view.hold_loupe((300.0, 250.0));
        view.release_loupe();

        assert!(
            about(view.scale(), fitted),
            "the loupe kept its own zoom: {} rather than {fitted}",
            view.scale()
        );
        assert_eq!(view.mode(), FitMode::Fit);
    }

    /// A release with no press behind it — the window regained focus
    /// mid-press, say — must not invent a framing to jump to.
    #[test]
    fn a_release_without_a_press_changes_nothing() {
        let mut view = view((4000, 3000), (1000, 800));
        view.zoom_to_at(0.4, (500.0, 400.0));
        let (scale, offset) = (view.scale(), view.offset());

        view.release_loupe();

        assert!(about(view.scale(), scale));
        assert_eq!(view.offset(), offset);
    }

    /// An image already at 100% has nothing to zoom, but the loupe still holds
    /// the framing — so letting go restores the place, which is what the pan
    /// underneath it was.
    #[test]
    fn the_loupe_on_an_image_already_at_a_hundred_percent_still_gives_the_place_back() {
        let mut view = view((4000, 3000), (1000, 800));
        view.set_actual();
        // Panning is what makes this a place worth giving back — and it is
        // also what makes the framing `Free` rather than `Actual`.
        view.pan((10_000.0, 10_000.0));
        let (offset, mode) = (view.offset(), view.mode());

        view.hold_loupe((900.0, 700.0));
        assert!(about(view.scale(), 1.0));
        view.release_loupe();

        assert!(
            about(view.offset().0, offset.0),
            "the place was not given back: {:?} vs {offset:?}",
            view.offset()
        );
        assert!(about(view.offset().1, offset.1));
        assert_eq!(view.mode(), mode);
    }

    /// The loupe reads 100% the way the rest of the viewer does: one image
    /// pixel per *logical* pixel, so a scaled display does not halve it.
    #[test]
    fn the_loupe_reads_a_hundred_percent_on_a_scaled_display() {
        let mut view = View::new((4000, 3000), (2560, 1600), 2.0);
        view.hold_loupe((1280.0, 800.0));

        assert!(about(view.scale(), 1.0), "the loupe read {} to the user", view.scale());
        assert!(about(view.physical_scale(), 2.0), "the loupe did not follow the display");
    }

    /// A glance through the loupe is not a decision about the next picture:
    /// stepping while it is held carries the framing underneath it.
    #[test]
    fn a_step_taken_through_the_loupe_carries_the_framing_underneath_it() {
        let mut first = view((4000, 3000), (1000, 800));
        first.zoom_to_at(0.4, (500.0, 400.0));
        let settled = first.scale();
        first.hold_loupe((250.0, 200.0));
        assert!(about(first.scale(), 1.0), "the fixture is not actually magnified");

        let next = first.carry_onto((4000, 3000), (1000, 800), 1.0);

        assert!(
            about(next.scale(), settled),
            "the loupe's own zoom was carried onto the next image: {} rather than {settled}",
            next.scale()
        );
        assert!(!next.loupe_held(), "the next image arrived with a loupe held on it");
    }

    /// A fitted framing glanced at through the loupe is still fitted, so the
    /// neighbour is fitted for itself rather than shown at the loupe's 100%.
    #[test]
    fn a_step_taken_through_the_loupe_does_not_turn_a_fitted_framing_into_a_choice() {
        let mut first = view((4000, 3000), (1000, 800));
        first.hold_loupe((250.0, 200.0));

        let next = first.carry_onto((8000, 6000), (1000, 800), 1.0);

        assert_eq!(next.mode(), FitMode::Fit, "the loupe made a fitted framing look like a chosen one");
        assert!(next.scale() < 0.3, "the neighbour came up at {} rather than fitted", next.scale());
    }

    /// The thumbnail-to-full handover can land while the loupe is held: the
    /// held framing is in the thumbnail's terms and has to be rebased too, or
    /// letting go restores a zoom meant for an image eight times smaller.
    #[test]
    fn a_handover_under_the_loupe_rebases_the_framing_it_will_give_back() {
        // A thumbnail standing in for a 4000-pixel picture.
        let mut view = view((500, 375), (1000, 800));
        view.zoom_to_at(1.6, (500.0, 400.0));
        // What the user sees: the picture at this size on screen.
        let (on_screen, _) = view.scaled_size();

        view.hold_loupe((400.0, 300.0));
        view.rebase((4000, 3000));
        view.release_loupe();

        let (restored, _) = view.scaled_size();
        assert!(
            about(restored, on_screen),
            "the picture changed size across the handover: {restored} rather than {on_screen}",
        );
    }

    /// The window can be resized while the loupe is up. A fitted framing is a
    /// rule, not a number, so it is asked again rather than restored stale.
    #[test]
    fn a_resize_under_the_loupe_gives_back_a_framing_that_fits_the_new_window() {
        let mut view = view((4000, 3000), (1000, 800));
        view.hold_loupe((250.0, 200.0));
        view.resize((500, 400), 1.0);
        view.release_loupe();

        assert_eq!(view.mode(), FitMode::Fit);
        let (width, height) = view.scaled_size();
        assert!(width <= 501.0 && height <= 401.0, "the restored framing does not fit: {width}x{height}");
    }

    #[test]
    fn a_degenerate_size_does_not_divide_by_zero() {
        let view = view((0, 0), (0, 0));
        assert!(view.scale().is_finite());
        assert!(view.scale() > 0.0);
    }

    #[test]
    fn a_nonsense_scale_factor_falls_back_to_one() {
        let view = View::new((100, 100), (1000, 1000), 0.0);
        assert!(about(view.scale(), view.physical_scale()));
    }

    /// A fitted picture is entirely on screen, so its frame covers everything
    /// — which is what tells the minimap it has nothing to point at.
    #[test]
    fn a_fitted_picture_is_wholly_visible() {
        let view = view((2000, 1000), (1000, 1000));
        let (left, top, width, height) = view.visible_fraction();
        assert!(about(left, 0.0) && about(top, 0.0));
        assert!(about(width, 1.0) && about(height, 1.0));
    }

    /// An image smaller than the window is wholly visible too: the surplus
    /// window around it is not part of the picture, and a frame that counted
    /// it would report less than the whole image as being on screen.
    #[test]
    fn a_small_picture_is_wholly_visible() {
        let view = view((100, 80), (1000, 1000));
        let (_, _, width, height) = view.visible_fraction();
        assert!(about(width, 1.0) && about(height, 1.0));
    }

    /// Zoomed to twice the fitted size, half of each axis is on screen, and it
    /// is the middle half: zooming does not move what is being looked at.
    #[test]
    fn zooming_in_shows_a_centred_half() {
        let mut view = view((1000, 1000), (1000, 1000));
        view.zoom_to_at(2.0, (500.0, 500.0));

        let (left, top, width, height) = view.visible_fraction();
        assert!(about(width, 0.5), "width {width}");
        assert!(about(height, 0.5), "height {height}");
        assert!(about(left, 0.25), "left {left}");
        assert!(about(top, 0.25), "top {top}");
    }

    /// The property the minimap exists for: panning moves the frame the same
    /// way the eye moves over the picture. Dragging the image left — which is
    /// how a mouse moves the view rightwards — has to move the frame right.
    ///
    /// This is the sign the arithmetic is easiest to get backwards on, and a
    /// frame that tracks the pan inverted is a minimap that lies while looking
    /// perfectly plausible.
    #[test]
    fn panning_moves_the_frame_the_way_the_eye_moves() {
        let mut view = view((1000, 1000), (1000, 1000));
        view.zoom_to_at(2.0, (500.0, 500.0));
        let (before, _, _, _) = view.visible_fraction();

        // Drag the image leftwards: the window travels right over the picture.
        view.pan((-200.0, 0.0));
        let (after, _, _, _) = view.visible_fraction();

        assert!(after > before, "the frame went the wrong way: {before} -> {after}");
    }

    /// Panned against an edge, the frame sits against that edge of the minimap
    /// rather than hanging off it.
    #[test]
    fn a_frame_stays_inside_the_picture() {
        let mut view = view((1000, 1000), (1000, 1000));
        view.zoom_to_at(4.0, (500.0, 500.0));
        view.pan((10_000.0, 10_000.0));

        let (left, top, width, height) = view.visible_fraction();
        assert!(about(left, 0.0) && about(top, 0.0), "not against the top left: {left}, {top}");
        assert!(left + width <= 1.001 && top + height <= 1.001, "the frame runs past the picture");
    }

    /// A picture zoomed on one axis only — a panorama in a square window —
    /// reports the whole of the axis that fits and a slice of the one that
    /// does not.
    #[test]
    fn an_axis_that_fits_reports_all_of_itself() {
        let mut view = view((4000, 500), (1000, 1000));
        view.zoom_to_at(1.0, (500.0, 500.0));

        let (_, top, width, height) = view.visible_fraction();
        assert!(about(height, 1.0), "the short axis is not wholly visible: {height}");
        assert!(about(top, 0.0));
        assert!(width < 0.5, "the long axis should be a slice: {width}");
    }

    #[test]
    fn a_degenerate_size_yields_the_whole_picture() {
        let view = view((0, 0), (0, 0));
        let (left, top, width, height) = view.visible_fraction();
        assert!(left.is_finite() && top.is_finite());
        assert!(width > 0.0 && height > 0.0);
    }

    /// The other display shows the same part of the picture as the laptop,
    /// whatever its size — zoomed in on a face, it is the same face.
    #[test]
    fn another_screen_shows_the_same_part_of_the_picture() {
        let mut laptop = view((6000, 4000), (1600, 1000));
        laptop.zoom_at(6.0, (400.0, 300.0));
        laptop.pan((-120.0, 80.0));

        let television = laptop.on_screen((3840, 2160), 1.5);
        let (left, top, width, height) = laptop.visible_fraction();
        let (other_left, other_top, other_width, other_height) = television.visible_fraction();
        // The same centre exactly; the same extent along the axis that
        // limits it, the other axis showing more or less as the shape allows.
        assert!(about(left + width / 2.0, other_left + other_width / 2.0), "the centre moved across");
        assert!(about(top + height / 2.0, other_top + other_height / 2.0), "the centre moved down");
        assert!(
            about(height, other_height),
            "the television showed {other_height} of the height, the laptop {height}"
        );
    }

    /// Fitted at the laptop, fitted on the television: the whole picture,
    /// filling it the way it fills the laptop.
    #[test]
    fn a_fitted_picture_fills_the_other_screen_the_same_way() {
        let laptop = view((6000, 4000), (1600, 1000));
        let television = laptop.on_screen((3840, 2160), 1.0);
        assert_eq!(television.visible_fraction(), (0.0, 0.0, 1.0, 1.0));
        let share = |view: &View| view.scaled_size().1 / view.window.1;
        assert!(about(share(&laptop), share(&television)), "the picture took another share of the screen");
        assert_eq!(television.mode(), FitMode::Fit);
    }

    /// The other screen is worked out from the laptop's framing, not stored:
    /// on the same screen it is the framing itself.
    #[test]
    fn on_its_own_screen_a_framing_is_itself() {
        let mut laptop = view((4000, 3000), (1600, 1000));
        laptop.zoom_at(3.0, (900.0, 200.0));
        let again = laptop.on_screen((1600, 1000), 1.0);
        assert!(about(again.scale, laptop.scale) && about(again.offset.0, laptop.offset.0) && about(again.offset.1, laptop.offset.1));
    }
}
