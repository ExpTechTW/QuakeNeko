//! Small reusable widgets: status dots, pills, section headers, highlighted text.

use egui::text::LayoutJob;
use egui::{Color32, FontId, Response, RichText, Sense, TextFormat};

/// A filled status dot.
pub fn dot(ui: &mut egui::Ui, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(9.0, 9.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
    resp
}

/// Horizontal padding inside a [`pill`], points.
const PILL_PAD_X: f32 = 8.0;
/// Dot diameter plus the gap to the text in a [`pill`], points.
const PILL_DOT: f32 = 9.0 + 5.0;

/// The width a [`pill`] with this text width takes.
pub fn pill_width(text_width: f32) -> f32 {
    2.0 * PILL_PAD_X + PILL_DOT + text_width
}

/// A rounded "pill" with a dot and text: one line, never wrapped. It is laid out as one
/// fixed-size widget (so it never overflows its layout and wraps as a whole in wrapping
/// layouts); text wider than `max_width` is elided with "…" (the full text is then shown
/// on hover).
pub fn pill(ui: &mut egui::Ui, color: Color32, text: &str) -> Response {
    pill_max(ui, color, text, f32::INFINITY)
}

/// [`pill`] at most `max_width` points wide.
pub fn pill_max(ui: &mut egui::Ui, color: Color32, text: &str, max_width: f32) -> Response {
    pill_inner(ui, color, text, max_width, false)
}

/// A [`pill`] that is a button (the connection pill: click opens Sources).
pub fn pill_button(ui: &mut egui::Ui, color: Color32, text: &str, max_width: f32) -> Response {
    pill_inner(ui, color, text, max_width, true)
}

fn pill_inner(
    ui: &mut egui::Ui,
    color: Color32,
    text: &str,
    max_width: f32,
    clickable: bool,
) -> Response {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let text_color = ui.visuals().text_color();
    let full = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), text_color);
    let max_text = (max_width - pill_width(0.0)).max(12.0);
    let elided = full.size().x > max_text;
    let galley = if elided {
        let mut job = LayoutJob::simple_singleline(text.to_string(), font, text_color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_text);
        ui.painter().layout_job(job)
    } else {
        full
    };
    let h = (galley.size().y + 4.0).max(18.0);
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(pill_width(galley.size().x), h), sense);
    if clickable {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text.to_string()));
    }
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let p = ui.painter();
        let r = egui::CornerRadius::same((h / 2.0).round() as u8);
        p.rect(
            rect.shrink(0.5),
            r,
            crate::theme::mix(v.widgets.inactive.bg_fill, color, 0.12),
            egui::Stroke::new(
                1.0,
                crate::theme::mix(v.widgets.noninteractive.bg_stroke.color, color, 0.5),
            ),
            egui::StrokeKind::Inside,
        );
        let dot_c = egui::pos2(rect.left() + PILL_PAD_X + 4.5, rect.center().y);
        p.circle_filled(dot_c, 4.0, color);
        let text_pos = egui::pos2(
            rect.left() + PILL_PAD_X + PILL_DOT,
            rect.center().y - galley.size().y / 2.0,
        );
        p.galley(text_pos, galley, text_color);
    }
    if elided {
        resp.on_hover_text(text)
    } else {
        resp
    }
}

/// A segmented control: one rounded track with an item per choice, the chosen one raised.
/// Returns whether `current` changed. Items are `(value, label, tooltip)`.
pub fn segmented<T: PartialEq + Copy, L: AsRef<str>, H: AsRef<str>>(
    ui: &mut egui::Ui,
    id_salt: &str,
    current: &mut T,
    items: &[(T, L, H)],
) -> bool {
    let mut changed = false;
    let v = ui.visuals().clone();
    let track = crate::theme::mix(v.extreme_bg_color, v.widgets.inactive.bg_fill, 0.5);
    let raised = v.widgets.hovered.bg_fill;
    egui::Frame::new()
        .fill(track)
        .corner_radius(v.widgets.inactive.corner_radius)
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.push_id(id_salt, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.spacing_mut().button_padding = egui::vec2(10.0, 2.0);
                    for (value, label, tip) in items {
                        let on = *current == *value;
                        let text = RichText::new(label.as_ref()).color(if on {
                            v.strong_text_color()
                        } else {
                            v.weak_text_color()
                        });
                        let b = egui::Button::new(text)
                            .fill(if on { raised } else { Color32::TRANSPARENT })
                            .stroke(egui::Stroke::NONE)
                            .frame_when_inactive(on);
                        let r = ui.add(b).on_hover_text(tip.as_ref());
                        if r.clicked() && !on {
                            *current = *value;
                            changed = true;
                        }
                    }
                });
            });
        });
    changed
}

/// A small, weak, upper-case section title.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(
        RichText::new(text.to_uppercase())
            .small()
            .strong()
            .color(ui.visuals().weak_text_color()),
    );
}

/// A label with some characters highlighted (for fuzzy matches).
pub fn highlighted(
    text: &str,
    indices: &[usize],
    font: FontId,
    normal: Color32,
    highlight: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (i, ch) in text.chars().enumerate() {
        let hit = indices.contains(&i);
        let format = TextFormat {
            font_id: font.clone(),
            color: if hit { highlight } else { normal },
            underline: if hit {
                egui::Stroke::new(1.0, highlight)
            } else {
                egui::Stroke::NONE
            },
            ..Default::default()
        };
        let mut buf = [0u8; 4];
        job.append(ch.encode_utf8(&mut buf), 0.0, format);
    }
    job
}

/// A key-value row in a two-column grid.
pub fn kv(ui: &mut egui::Ui, key: &str, value: impl Into<egui::WidgetText>) {
    ui.label(RichText::new(key).color(ui.visuals().weak_text_color()));
    ui.label(value);
    ui.end_row();
}

/// An "empty state" message centred in the available space.
pub fn empty_state(ui: &mut egui::Ui, icon: &str, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.3).min(80.0));
        ui.label(RichText::new(icon).size(28.0).weak());
        ui.label(RichText::new(text).weak());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_marks_selected_chars() {
        let job = highlighted(
            "Locate",
            &[0, 2],
            FontId::default(),
            Color32::GRAY,
            Color32::RED,
        );
        assert_eq!(job.text, "Locate");
        // Adjacent characters with the same format are merged: L | o | c | ate.
        let colors: Vec<Color32> = job.sections.iter().map(|s| s.format.color).collect();
        assert_eq!(
            colors,
            vec![Color32::RED, Color32::GRAY, Color32::RED, Color32::GRAY]
        );
    }
}
