//! The chrome's controls: what a button, a menu line, a choice and a dialog
//! look like, whoever draws one.
//!
//! The forms are dowel's (ADR 0057): the sizes, the corners and which colour a
//! state takes are the ones its components have in the line's other products,
//! drawn here with egui's painter because egui's own widgets have another
//! shape and no way to be told this one. `interface.rs` says what is on the
//! screen and never how a control looks; this file is the other half, and
//! neither names a colour by its numbers (`theme`).
//!
//! Every control says what it is to a screen reader. A drawing on a button is
//! nothing to somebody who is not looking at it, so a button takes its name as
//! an argument and there is no way to make one without.

use egui::{Color32, CornerRadius, Margin, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, vec2};

use crate::icons::{self, Icon};
use crate::theme::{self, dowel};

/// How big a drawing is on a button, and beside a line of text.
const ICON: f32 = 16.0;
const SMALL_ICON: f32 = 14.0;

/// A button that is only a drawing.
pub const ICON_BUTTON: Vec2 = vec2(30.0, 32.0);

/// How tall a control is, and one that sits inside another.
const CONTROL: f32 = 32.0;
const INNER: f32 = 28.0;

/// A box to tick.
const BOX: f32 = 18.0;

/// The corner of a control, and of something that holds controls.
const CORNER: CornerRadius = theme::corner(dowel::radius::SM);
const HOLDER: CornerRadius = theme::corner(dowel::radius::MD);

/// What a control stands on: the ground of a state that is on, the wash of one
/// the pointer is over, or nothing.
fn ground(ui: &Ui, response: &Response, on: bool) -> Color32 {
    let palette = theme::palette(ui);
    if on {
        palette.accent_soft
    } else if response.hovered() || response.has_focus() {
        palette.soft
    } else {
        theme::CLEAR
    }
}

/// The ring around the control the keyboard is on.
fn ring(ui: &Ui, response: &Response, rect: Rect, corner: CornerRadius) {
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, corner, Stroke::new(1.5, theme::palette(ui).accent), StrokeKind::Inside);
    }
}

/// A button that is a drawing, called `name` to a screen reader. `on` is for
/// one that carries a state.
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str, enabled: bool, on: Option<bool>) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(ICON_BUTTON, Sense::click());
        response.widget_info(|| match on {
            Some(on) => WidgetInfo::selected(Role::Button, enabled, on, name),
            None => WidgetInfo::labeled(Role::Button, enabled, name),
        });
        if ui.is_rect_visible(rect) {
            let on = on == Some(true);
            let palette = theme::palette(ui);
            let colour = if on {
                palette.accent_2
            } else if response.hovered() {
                palette.text
            } else {
                palette.dim
            };
            ui.painter().rect_filled(rect, CORNER, ground(ui, &response, on));
            icons::paint(ui, icon, ICON, rect, colour);
            ring(ui, &response, rect, CORNER);
        }
        response
    })
    .inner
}

/// What a control does, said under it when the pointer rests there: the words,
/// then the key.
pub fn tip(response: Response, words: &str, key: &str) -> Response {
    for mut tooltip in [egui::Tooltip::for_enabled(&response), egui::Tooltip::for_disabled(&response)] {
        let palette = theme::palette_of(&response.ctx);
        tooltip.popup = tooltip.popup.frame(
            egui::Frame::new()
                .fill(palette.raise)
                .stroke(Stroke::new(1.0, palette.line_2))
                .corner_radius(CORNER)
                .shadow(theme::shadow(&response.ctx, theme::Lift::Raise))
                .inner_margin(Margin::symmetric(8, 4)),
        );
        tooltip.show(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(egui::RichText::new(words).small()).extend());
                if !key.is_empty() {
                    ui.label(egui::RichText::new("·").small().color(palette.faint));
                    ui.label(egui::RichText::new(key).monospace());
                }
            });
        });
    }
    response
}

/// How much of a bar the line between two groups takes.
pub const DIVIDER: f32 = 11.0;

/// The line between two groups on a bar.
pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(DIVIDER, 18.0), Sense::hover());
    let x = rect.center().x;
    ui.painter().vline(x, rect.y_range(), Stroke::new(1.0, theme::palette(ui).line_2));
}

/// The line between two groups in a menu.
pub fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 11.0), Sense::hover());
    let line = rect.x_range().shrink(2.0);
    ui.painter().hline(line, rect.center().y, Stroke::new(1.0, theme::palette(ui).line));
}

/// What a floating panel is drawn on: a menu, a popup, a toast.
pub fn floating(context: &egui::Context, corner: f32, margin: Margin) -> egui::Frame {
    let palette = theme::palette_of(context);
    egui::Frame::new()
        .fill(palette.raise)
        .stroke(Stroke::new(1.0, palette.line))
        .corner_radius(theme::corner(corner))
        .shadow(theme::shadow(context, theme::Lift::Raise))
        .inner_margin(margin)
}

/// What a menu is drawn on.
pub fn menu_frame(context: &egui::Context) -> egui::Frame {
    floating(context, dowel::radius::MD, Margin::same(6))
}

/// What stands at the left of a menu line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    /// A drawing of what the line does.
    Icon(Icon),
    /// One of several, of which one is chosen: a tick, or the room for it.
    Choice(bool),
}

/// One line of a menu.
pub struct Item<'a> {
    pub mark: Mark,
    pub label: &'a str,
    /// What is set at the right: a key, or a word about the line.
    pub note: &'a str,
    /// Whether the note is a key, which is set the way keys are.
    pub keyed: bool,
    pub enabled: bool,
    /// Whether what the line stands for is on.
    pub on: bool,
    /// Whether it opens a menu of its own.
    pub opens: bool,
    /// Set closer, for a menu of many lines.
    pub tight: bool,
}

impl<'a> Item<'a> {
    pub fn new(mark: Mark, label: &'a str) -> Self {
        Self {
            mark,
            label,
            note: "",
            keyed: false,
            enabled: true,
            on: false,
            opens: false,
            tight: false,
        }
    }

    pub fn key(self, key: &'a str) -> Self {
        Self {
            note: key,
            keyed: true,
            ..self
        }
    }

    pub fn note(self, note: &'a str) -> Self {
        Self { note, keyed: false, ..self }
    }

    pub fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    pub fn on(self, on: bool) -> Self {
        Self { on, ..self }
    }

    pub fn opens(self) -> Self {
        Self { opens: true, ..self }
    }

    pub fn tight(self) -> Self {
        Self { tight: true, ..self }
    }

    /// Draw the line across the menu it is in.
    pub fn show(self, ui: &mut Ui) -> Response {
        ui.add_enabled_ui(self.enabled, |ui| {
            let height = if self.tight { INNER } else { CONTROL };
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
            let chosen = self.mark == Mark::Choice(true);
            response.widget_info(|| match self.mark {
                Mark::Choice(chosen) => WidgetInfo::selected(Role::MenuItemRadio, self.enabled, chosen, self.label),
                Mark::Icon(_) if self.on => WidgetInfo::selected(Role::MenuItemCheckBox, self.enabled, true, self.label),
                Mark::Icon(_) => WidgetInfo::labeled(Role::MenuItem, self.enabled, self.label),
            });
            if ui.is_rect_visible(rect) {
                self.paint(ui, rect, &response, chosen);
            }
            response
        })
        .inner
    }

    fn paint(&self, ui: &Ui, rect: Rect, response: &Response, chosen: bool) {
        let palette = theme::palette(ui);
        let lit = self.on || chosen;
        let painter = ui.painter();
        painter.rect_filled(rect, CORNER, ground(ui, response, lit));
        ring(ui, response, rect, CORNER);

        let inside = rect.shrink2(vec2(8.0, 0.0));
        let icon = Rect::from_min_size(inside.min, vec2(ICON, inside.height()));
        match self.mark {
            Mark::Icon(icon_drawn) => icons::paint(ui, icon_drawn, ICON, icon, if self.on { palette.accent_2 } else { palette.dim }),
            Mark::Choice(true) => icons::paint(ui, Icon::Check, SMALL_ICON, icon, palette.accent_2),
            Mark::Choice(false) => {}
        }

        let mut right = inside.right();
        if self.opens {
            let chevron = Rect::from_min_size(egui::pos2(right - SMALL_ICON, inside.top()), vec2(SMALL_ICON, inside.height()));
            icons::paint(ui, Icon::Next, SMALL_ICON, chevron, palette.dim);
            right = chevron.left() - 8.0;
        }
        if !self.note.is_empty() {
            let font = if self.keyed { theme::tiny_mono() } else { theme::tiny() };
            let colour = if response.hovered() || lit { palette.dim } else { palette.faint };
            let note = painter.text(egui::pos2(right, inside.center().y), egui::Align2::RIGHT_CENTER, self.note, font, colour);
            right = note.left() - 16.0;
        }

        // Cut short rather than drawn over the key: the longest line is a
        // program's file name, which is whatever its maker called it.
        let left = icon.right() + 10.0;
        let font = if chosen {
            theme::strong(ui)
        } else {
            egui::TextStyle::Body.resolve(ui.style())
        };
        let mut job = egui::text::LayoutJob::simple_singleline(self.label.to_owned(), font, palette.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
        let galley = painter.layout_job(job);
        painter.galley(egui::pos2(left, inside.center().y - galley.size().y / 2.0), galley, palette.text);
    }
}

/// An ordinary button, with words on it.
pub fn button(ui: &mut Ui, label: &str) -> Response {
    ui.add(egui::Button::new(label).min_size(vec2(0.0, CONTROL)))
}

/// A row of choices of which one is taken, called `name` to a screen reader.
/// Wraps when the row is longer than the room. Says whether it was changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, &str)]) -> bool {
    let drawn: Vec<(T, Option<Icon>, &str)> = options.iter().map(|(option, label)| (*option, None, *label)).collect();
    segments(ui, name, value, &drawn, false)
}

/// The same, with a drawing on each choice; `fill` stretches the row across
/// the room there is.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, Option<Icon>, &str)], fill: bool) -> bool {
    let mut changed = false;
    let palette = theme::palette(ui);
    // What is left between the holder's line and margin, less the gaps.
    let share = (ui.available_width() - 6.0 - 2.0 * (options.len() as f32 - 1.0)) / options.len() as f32;
    let row = egui::Frame::new()
        .stroke(Stroke::new(1.0, palette.line_2))
        .corner_radius(HOLDER)
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            ui.spacing_mut().interact_size.y = INNER;
            ui.horizontal_wrapped(|ui| {
                for (option, icon, label) in options {
                    let on = *value == *option;
                    if segment(ui, *icon, label, on, fill.then_some(share)).clicked() && !on {
                        *value = *option;
                        changed = true;
                    }
                }
            });
        });
    row.response.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, true, name));
    changed
}

fn segment(ui: &mut Ui, icon: Option<Icon>, label: &str, on: bool, width: Option<f32>) -> Response {
    let palette = theme::palette(ui);
    let colour = if on { palette.text } else { palette.dim };
    let body = egui::TextStyle::Body.resolve(ui.style());
    // As wide as the label is when it is chosen: the chosen one is heavier,
    // and the row must not move under the pointer that chose it.
    let widest = ui.painter().layout_no_wrap(label.to_owned(), theme::strong(ui), colour).size().x;
    let beside = if icon.is_some() && !label.is_empty() {
        SMALL_ICON + 6.0
    } else if icon.is_some() {
        SMALL_ICON
    } else {
        0.0
    };
    let wanted = (widest + beside + 20.0).max(INNER);
    let (rect, response) = ui.allocate_exact_size(vec2(width.unwrap_or(wanted).max(wanted), INNER), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, label));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CORNER, ground(ui, &response, on));
        ring(ui, &response, rect, CORNER);
        let galley = painter.layout_no_wrap(label.to_owned(), if on { theme::strong(ui) } else { body }, colour);
        let left = rect.center().x - (galley.size().x + beside) / 2.0;
        if let Some(icon) = icon {
            icons::paint(
                ui,
                icon,
                SMALL_ICON,
                Rect::from_min_size(egui::pos2(left, rect.top()), vec2(SMALL_ICON, INNER)),
                colour,
            );
        }
        painter.galley(egui::pos2(left + beside, rect.center().y - galley.size().y / 2.0), galley, colour);
    }
    response
}

/// One choice of a row on the toolbar: a drawing, or a short word where no
/// drawing says it.
pub struct Face<'a> {
    pub icon: Option<Icon>,
    pub label: &'a str,
    /// What a screen reader and the tooltip say.
    pub name: &'a str,
    pub on: bool,
}

impl Face<'_> {
    fn width(&self, ui: &Ui) -> f32 {
        match self.icon {
            Some(_) => INNER,
            None => ui.painter().layout_no_wrap(self.label.to_owned(), theme::tiny(), theme::CLEAR).size().x + 12.0,
        }
    }
}

/// The room inside the frame of a row of faces, and between them.
const FACE_GAP: f32 = 2.0;

/// How wide a row of them is.
pub fn faces_width(ui: &Ui, faces: &[Face<'_>]) -> f32 {
    faces.iter().map(|face| face.width(ui) + FACE_GAP).sum::<f32>() + FACE_GAP
}

/// A row of choices on the toolbar, called `name` to a screen reader. Returns
/// which one was pressed.
///
/// Placed by hand rather than through a frame: it is as tall as the buttons
/// beside it, and its choices are drawn a hair closer than a layout would.
pub fn faces(ui: &mut Ui, name: &str, faces: &[Face<'_>]) -> Option<usize> {
    let (row, response) = ui.allocate_exact_size(vec2(faces_width(ui, faces), CONTROL), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, true, name));
    let palette = theme::palette(ui);
    ui.painter().rect_stroke(row, HOLDER, Stroke::new(1.0, palette.line_2), StrokeKind::Inside);
    let mut pressed = None;
    let mut left = row.left() + FACE_GAP;
    for (index, face) in faces.iter().enumerate() {
        let rect = Rect::from_min_size(egui::pos2(left, row.top() + FACE_GAP), vec2(face.width(ui), INNER));
        left = rect.right() + FACE_GAP;
        let response = ui.interact(rect, response.id.with(index), Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, face.on, face.name));
        if ui.is_rect_visible(rect) {
            let colour = if face.on { palette.accent_2 } else { palette.dim };
            ui.painter().rect_filled(rect, CORNER, ground(ui, &response, face.on));
            ring(ui, &response, rect, CORNER);
            match face.icon {
                Some(icon) => icons::paint(ui, icon, ICON, rect, colour),
                None => {
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, face.label, theme::tiny(), colour);
                }
            }
        }
        if response.clicked() && !face.on {
            pressed = Some(index);
        }
        tip(response, face.name, "");
    }
    pressed
}

/// A button that reads as a word of the line it is in until the pointer is over
/// it, with a small drawing after the word.
pub fn quiet_button(ui: &mut Ui, label: &str, icon: Icon, name: &str, on: bool) -> Response {
    let palette = theme::palette(ui);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, palette.text);
    let size = vec2(galley.size().x + 6.0 + SMALL_ICON + 12.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, CORNER, ground(ui, &response, on));
        ring(ui, &response, rect, CORNER);
        let at = egui::pos2(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0);
        let drawn = Rect::from_min_max(
            egui::pos2(rect.right() - 6.0 - SMALL_ICON, rect.top()),
            egui::pos2(rect.right() - 6.0, rect.bottom()),
        );
        ui.painter().galley(at, galley, palette.text);
        icons::paint(ui, icon, SMALL_ICON, drawn, if on { palette.accent_2 } else { palette.dim });
    }
    response
}

/// A word in a pill, for the one that opens an explanation of itself.
pub fn chip(ui: &mut Ui, label: &str, name: &str) -> Response {
    let palette = theme::palette(ui);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::tiny(), palette.accent_2);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 18.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{label}. {name}")));
    if ui.is_rect_visible(rect) {
        let pill = theme::corner(rect.height() / 2.0);
        ui.painter().rect_filled(rect, pill, palette.accent_soft);
        if response.hovered() || response.has_focus() {
            ui.painter().rect_stroke(rect, pill, Stroke::new(1.0, palette.accent), StrokeKind::Inside);
        }
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, palette.accent_2);
    }
    response
}

/// A letter in a square, naming one of two things; lit for the one in front.
pub fn badge(ui: &mut Ui, letter: &str, lit: bool) {
    let palette = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    let (fill, colour) = if lit {
        (palette.accent_soft, palette.accent_2)
    } else {
        (palette.soft, palette.faint)
    };
    ui.painter().rect_filled(rect, theme::corner(dowel::radius::XS), fill);
    ui.painter()
        .text(rect.center(), egui::Align2::CENTER_CENTER, letter, theme::tiny_mono(), colour);
}

/// A slider with its figure beside it.
///
/// The figure is a field, and a field is taller than a rail: egui sets the two
/// in the middle of different lines unless they are given one height.
pub fn slider(ui: &mut Ui, slider: egui::Slider<'_>) -> Response {
    ui.scope(|ui| {
        let style = ui.spacing_mut();
        style.interact_size.y = 24.0;
        style.button_padding.y = 2.0;
        ui.add(slider)
    })
    .inner
}

/// A box to tick, with what it means beside it. The words answer the click as
/// much as the box does.
pub fn check(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    let palette = theme::palette(ui);
    let beside = BOX + 10.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout(label.to_owned(), font, palette.text, (ui.available_width() - beside).max(0.0));
    let size = vec2(beside + galley.size().x, galley.size().y.max(24.0));
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let ticked = *value;
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, ticked, label));
    if ui.is_rect_visible(rect) {
        let line = galley.rows.first().map_or(galley.size().y, |row| row.height());
        let first = rect.top() + (rect.height() - galley.size().y) / 2.0 + line / 2.0;
        let square = Rect::from_center_size(egui::pos2(rect.left() + BOX / 2.0, first), Vec2::splat(BOX));
        let corner = theme::corner(dowel::radius::XS);
        let painter = ui.painter();
        if ticked {
            painter.rect_filled(square, corner, palette.accent);
            icons::paint(ui, Icon::Check, SMALL_ICON, square, palette.on_accent);
        } else {
            let edge = if response.hovered() { palette.text } else { palette.edge };
            painter.rect(square, corner, palette.bg, Stroke::new(1.0, edge), StrokeKind::Inside);
        }
        ring(ui, &response, square.expand(3.0), CORNER);
        let at = egui::pos2(rect.left() + beside, rect.top() + (rect.height() - galley.size().y) / 2.0);
        painter.galley(at, galley, palette.text);
    }
    response
}

/// A line under a control saying what it does, as far in as a tick box's words.
pub fn hint(ui: &mut Ui, words: &str) {
    ui.label(egui::RichText::new(words).small().color(theme::palette(ui).faint));
}

/// The same, set in under the words of a box to tick.
pub fn hint_under(ui: &mut Ui, words: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(BOX + 10.0);
        ui.vertical(|ui| hint(ui, words));
    });
}

/// One name in the list down the side of a dialog.
pub fn nav_row(ui: &mut Ui, label: &str, current: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), CONTROL), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, current, label));
    if ui.is_rect_visible(rect) {
        let palette = theme::palette(ui);
        ui.painter().rect_filled(rect, CORNER, ground(ui, &response, current));
        ring(ui, &response, rect, CORNER);
        let (font, colour) = if current {
            (theme::strong(ui), palette.text)
        } else {
            (egui::TextStyle::Body.resolve(ui.style()), palette.dim)
        };
        ui.painter()
            .text(egui::pos2(rect.left() + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, label, font, colour);
    }
    response
}

/// A line of text to type into.
pub fn field<'a>(text: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(hint.to_owned())
        .margin(Margin::symmetric(10, 6))
        .min_size(vec2(0.0, CONTROL))
        .align(egui::Align2::LEFT_CENTER)
}

/// A row as tall as a control from the start. egui grows a row as it meets
/// something taller, and what was set in the middle before that stays where it
/// was: a title beside a button stood higher than the button did.
pub fn row<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let size = vec2(ui.available_width(), CONTROL);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), content)
}

/// How a dialog sits over the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Over {
    /// The window behind it waits: it is dimmed and takes no clicks.
    Everything,
    /// The picture stays as it is, to be looked at beside what is said.
    Picture,
}

/// A dialog in the middle of the window: its title, a cross that puts it away,
/// and whatever `content` draws under them.
///
/// Returns whether the cross was pressed, and what `content` returned.
///
/// Nothing here fades. egui animates an area's opacity over a fifth of a
/// second and needs a frame for every step, and this viewer lays out only when
/// something asks it to: a dialog that faded stopped half-transparent until the
/// pointer moved.
pub fn dialog<R>(ui: &Ui, name: &'static str, title: &str, close: &str, width: f32, over: Over, content: impl FnOnce(&mut Ui) -> R) -> (bool, R) {
    let context = ui.ctx();
    let id = egui::Id::unique(name);
    let palette = theme::palette(ui);
    let frame = egui::Frame::new()
        .fill(palette.raise)
        .stroke(Stroke::new(1.0, palette.line))
        .corner_radius(theme::PANEL_RADIUS)
        .shadow(theme::shadow(context, theme::Lift::Float));
    let draw = |ui: &mut Ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let closed = egui::Frame::new()
            .inner_margin(Margin {
                left: 16,
                right: 8,
                top: 8,
                bottom: 8,
            })
            .show(ui, |ui| {
                row(ui, |ui| {
                    ui.label(egui::RichText::new(title).font(theme::heading(ui)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        icon_button(ui, Icon::Close, close, true, None).clicked()
                    })
                    .inner
                })
                .inner
            })
            .inner;
        edge(ui);
        ui.spacing_mut().item_spacing = theme::ITEM_SPACING;
        (closed, content(ui))
    };
    match over {
        Over::Everything => {
            egui::Modal::new(id)
                .area(egui::Modal::default_area(id).fade_in(false))
                .backdrop_color(theme::SCRIM)
                .frame(frame)
                .show(context, draw)
                .inner
        }
        Over::Picture => {
            egui::Area::new(id)
                .fade_in(false)
                .order(egui::Order::Foreground)
                .sense(Sense::CLICK | Sense::DRAG)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(context, |ui| frame.show(ui, draw).inner)
                .inner
        }
    }
}

/// A line across a dialog, from one edge to the other.
pub fn edge(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::palette(ui).line);
}

/// The key a line is about, drawn as a key.
pub fn key(ui: &mut Ui, key: &str) {
    let palette = theme::palette(ui);
    egui::Frame::new()
        .stroke(Stroke::new(1.0, palette.line_2))
        .corner_radius(theme::corner(dowel::radius::XS))
        .inner_margin(Margin::symmetric(4, 0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(key).font(theme::tiny_mono()).color(palette.dim));
        });
}
