//! The command palette overlay (Mod+K): fuzzy search over every action.

use egui::{Align2, Key, RichText};

use crate::actions::Action;
use crate::app::Core;
use crate::i18n::{Lang, tr, tr_in};
use crate::palette::{PaletteEntry, Ranked, rank};

/// Palette state.
#[derive(Clone, Debug, Default)]
pub struct PaletteState {
    /// Visible.
    pub open: bool,
    /// Query text.
    pub query: String,
    /// Highlighted row.
    pub selected: usize,
    /// Focus the text field on the next frame.
    pub focus: bool,
}

impl PaletteState {
    /// Opens (resetting the query) or closes the palette.
    pub fn toggle(&mut self) {
        if self.open {
            self.open = false;
        } else {
            *self = Self {
                open: true,
                focus: true,
                ..Default::default()
            };
        }
    }
}

/// Whether `action` belongs in the palette for this layout.
/// The palette itself is excluded. A new wave view is a docking-layout pane, so the
/// clean layout does not list it.
pub fn in_palette(action: Action, layout: crate::config::LayoutMode) -> bool {
    if action == Action::OpenPalette {
        return false;
    }
    if layout == crate::config::LayoutMode::Clean && action == Action::NewWaveView {
        return false;
    }
    true
}

/// Every action as a palette entry (the palette itself excluded).
pub fn entries(core: &Core) -> Vec<PaletteEntry> {
    let layout = core.config.layout.mode;
    Action::ALL
        .iter()
        .copied()
        .filter(|a| in_palette(*a, layout))
        .map(|a| PaletteEntry {
            action: a,
            label: tr(a.i18n_key()).to_string(),
            english: tr_in(Lang::En, a.i18n_key()).to_string(),
            chord: core.keys.label(a),
        })
        .collect()
}

/// One full-width row: highlighted label on the left, category and shortcut on the right.
fn palette_row(
    ui: &mut egui::Ui,
    job: egui::text::LayoutJob,
    e: &PaletteEntry,
    selected: bool,
    accent: egui::Color32,
) -> egui::Response {
    let h = ui.spacing().interact_size.y + 6.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, selected, &e.label)
    });
    let visuals = ui.visuals();
    if selected || resp.hovered() {
        let fill = if selected {
            visuals.selection.bg_fill
        } else {
            visuals.widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(rect, 4.0, fill);
    }
    let galley = ui.painter().layout_job(job);
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(
        egui::pos2(rect.left() + 10.0, y),
        galley,
        visuals.text_color(),
    );
    let mut x = rect.right() - 10.0;
    if let Some(c) = &e.chord {
        let g = ui
            .painter()
            .layout_no_wrap(c.clone(), egui::FontId::monospace(11.5), accent);
        x -= g.size().x;
        ui.painter()
            .galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, accent);
        x -= 12.0;
    }
    let cat = tr(e.action.category().i18n_key()).to_string();
    let g = ui.painter().layout_no_wrap(
        cat,
        egui::FontId::proportional(11.0),
        visuals.weak_text_color(),
    );
    ui.painter().galley(
        egui::pos2(x - g.size().x, rect.center().y - g.size().y / 2.0),
        g,
        visuals.weak_text_color(),
    );
    resp
}

/// Draws the palette when open; runs the chosen action.
pub fn show(ctx: &egui::Context, core: &mut Core) {
    if !core.ui.palette.open {
        return;
    }
    let all = entries(core);
    let ranked: Vec<Ranked> = rank(&core.ui.palette.query, &all);
    let n = ranked.len();
    let (up, down, enter) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, Key::Enter),
        )
    });
    let st = &mut core.ui.palette;
    if down && n > 0 {
        st.selected = (st.selected + 1) % n;
    }
    if up && n > 0 {
        st.selected = (st.selected + n - 1) % n;
    }
    st.selected = st.selected.min(n.saturating_sub(1));
    let mut run: Option<Action> = None;
    if enter && let Some(r) = ranked.get(st.selected) {
        run = Some(all[r.index].action);
    }
    let accent = crate::theme::accent(&core.config.appearance);
    let screen = ctx.content_rect();
    let width = (screen.width() * 0.5).clamp(360.0, 640.0);
    let mut close = false;
    let id = egui::Id::unique("command-palette");
    let area = egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, egui::vec2(0.0, 70.0));
    let modal = egui::Modal::new(id).area(area).show(ctx, |ui| {
        ui.set_width(width);
        let st = &mut core.ui.palette;
        let edit = ui.add(
            egui::TextEdit::singleline(&mut st.query)
                .hint_text(tr("palette.placeholder"))
                .desired_width(f32::INFINITY)
                .font(egui::TextStyle::Heading),
        );
        if st.focus {
            edit.request_focus();
            st.focus = false;
        }
        if edit.changed() {
            st.selected = 0;
        }
        ui.add_space(6.0);
        if ranked.is_empty() {
            ui.label(RichText::new(tr("palette.no_results")).weak());
        }
        let normal = ui.visuals().text_color();
        let font = egui::TextStyle::Body.resolve(ui.style());
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| {
                for (row, r) in ranked.iter().enumerate() {
                    let e = &all[r.index];
                    let selected = row == st.selected;
                    let job = crate::ui::widgets::highlighted(
                        &e.label,
                        &r.label_indices,
                        font.clone(),
                        normal,
                        accent,
                    );
                    let resp = palette_row(ui, job, e, selected, accent);
                    if selected {
                        resp.scroll_to_me(None);
                    }
                    if resp.clicked() {
                        run = Some(e.action);
                    }
                }
            });
    });
    if modal.should_close() {
        close = true;
    }
    if let Some(a) = run {
        core.ui.palette.open = false;
        core.push_action(a);
    } else if close {
        core.ui.palette.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_resets_query() {
        let mut p = PaletteState {
            open: false,
            query: "old".into(),
            selected: 3,
            focus: false,
        };
        p.toggle();
        assert!(p.open && p.focus && p.query.is_empty() && p.selected == 0);
        p.toggle();
        assert!(!p.open);
    }

    #[test]
    fn clean_palette_hides_a_dock_only_action() {
        use crate::config::LayoutMode;
        assert!(!in_palette(Action::NewWaveView, LayoutMode::Clean));
        assert!(in_palette(Action::NewWaveView, LayoutMode::Custom));
        assert!(in_palette(Action::ShowCatalog, LayoutMode::Clean));
        assert!(in_palette(Action::ShowEvent, LayoutMode::Clean));
        assert!(!in_palette(Action::OpenPalette, LayoutMode::Custom));
    }
}
