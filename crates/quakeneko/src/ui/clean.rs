//! The default "clean" layout: one slim top bar (menu, logo, Monitor | Analyze, command
//! search, connection), an activity rail on the left that opens one side drawer at a time
//! (sources, catalog, event, log), the canvas (waves, helicorder or map) and, while
//! analysing an event, an inspector on the right. The docking layout stays available as
//! [`crate::config::LayoutMode::Custom`].
//!
//! Monitor shows the first wave view, following live data; Analyze shows an event's view
//! (one loaded from the catalog, or a snapshot of the live window). A view that becomes
//! active elsewhere (loading a catalog event, the palette) switches the mode with it.

use egui::{Align, Color32, Layout, RichText};
use qn_core::Epoch;

use crate::actions::Action;
use crate::app::Core;
use crate::config::{CanvasView, Drawer, WorkspaceMode};
use crate::i18n::{tr, tr_args};
use crate::state::workspace::{ViewId, ViewWindow};
use crate::theme::{self, status};
use crate::ui::widgets;

/// Width of the activity rail, points.
pub const RAIL_WIDTH: f32 = 48.0;
/// Default width of the side drawer, points.
pub const DRAWER_WIDTH: f32 = 300.0;
/// Below this canvas width the canvas switcher shows icons only, points.
pub const CANVAS_COMPACT_WIDTH: f32 = 900.0;
/// Default width of the inspector, points. Wide enough for one label and one value.
pub const INSPECTOR_WIDTH: f32 = 420.0;
/// The inspector never shrinks below this: a label such as "GAP (azimuthal gap)" plus a value.
pub const INSPECTOR_MIN: f32 = 380.0;

/// The rail icon of a drawer.
pub fn drawer_icon(d: Drawer) -> &'static str {
    match d {
        Drawer::Sources => "🗄",
        Drawer::Catalog => "📋",
        Drawer::Event => "📍",
        Drawer::Log => "📜",
    }
}

/// The i18n key of a drawer's title.
pub fn drawer_title(d: Drawer) -> &'static str {
    match d {
        Drawer::Sources => "panel.sources",
        Drawer::Catalog => "panel.catalog",
        Drawer::Event => "panel.event",
        Drawer::Log => "panel.log",
    }
}

/// Opens `d`, or closes it when it is the open one.
pub fn toggle_drawer(core: &mut Core, d: Drawer) {
    let next = if core.config.layout.drawer == Some(d) {
        None
    } else {
        Some(d)
    };
    set_drawer(core, next);
}

/// Opens a drawer (`None` closes it).
pub fn set_drawer(core: &mut Core, d: Option<Drawer>) {
    if core.config.layout.drawer != d {
        core.config.layout.drawer = d;
        core.config_changed();
    }
}

/// The view Monitor shows: the first one (created live when there is none).
pub fn monitor_view(core: &mut Core) -> ViewId {
    if core.state.workspace.views.is_empty() {
        let span = core.config.data.live_span_s;
        core.state
            .workspace
            .new_view(String::new(), Vec::new(), ViewWindow::Live { span_s: span });
    }
    core.state.workspace.views[0].id
}

/// The view Analyze shows: the active one unless it is the monitor view, else the newest
/// other view; `None` when there is none.
pub fn analysis_view(core: &Core) -> Option<ViewId> {
    let ws = &core.state.workspace;
    let first = ws.views.first().map(|v| v.id);
    ws.active_view
        .filter(|id| Some(*id) != first && ws.view(*id).is_some())
        .or_else(|| ws.views.iter().skip(1).last().map(|v| v.id))
}

/// Switches between Monitor and Analyze. Monitor follows live data in the first view;
/// Analyze opens the event's view, or a snapshot of the live window when there is none.
pub fn set_mode(core: &mut Core, mode: WorkspaceMode, now: Epoch) {
    let live_end = core.live_end(now);
    let id = match mode {
        WorkspaceMode::Monitor => {
            let id = monitor_view(core);
            if let Some(v) = core.state.workspace.view_mut(id)
                && !v.is_live()
            {
                v.follow_live(live_end);
            }
            id
        }
        WorkspaceMode::Analyze => match analysis_view(core) {
            Some(id) => {
                if let Some(v) = core.state.workspace.view_mut(id)
                    && v.is_live()
                {
                    let w = v.resolve(live_end);
                    v.window = ViewWindow::Fixed(w);
                }
                id
            }
            None => {
                let first = monitor_view(core);
                let (channels, window) = {
                    let v = core
                        .state
                        .workspace
                        .view(first)
                        .cloned()
                        .unwrap_or_default();
                    let window = match core.state.event_span() {
                        Some((a, b)) if !core.state.event.picks.is_empty() => {
                            crate::backend::TimeWindow::new(a, b).not_after(now)
                        }
                        _ => v.resolve(live_end),
                    };
                    (v.channels, window)
                };
                let title = tr_args(
                    "layout.snapshot_title",
                    &[("t", &qn_core::time::format(window.end, "%H:%M:%S"))],
                );
                core.state
                    .workspace
                    .new_view(title, channels, ViewWindow::Fixed(window))
            }
        },
    };
    core.state.workspace.active_view = Some(id);
    core.ui.seen_active_view = Some(Some(id));
    if core.config.layout.workspace != mode {
        core.config.layout.workspace = mode;
        core.config_changed();
    }
}

/// Opens Analyze on `window` (shifted back so it ends at the clock) with the same
/// channels as `view_id`, and a new empty event.
pub fn analyze_range(
    core: &mut Core,
    view_id: ViewId,
    window: crate::backend::TimeWindow,
    now: Epoch,
) {
    let window = window.not_after(core.live_end(now));
    if window.duration() < 1.0 {
        return;
    }
    let channels = core
        .state
        .workspace
        .view(view_id)
        .map(|v| v.channels.clone())
        .unwrap_or_default();
    core.state.new_event();
    let title = tr_args(
        "layout.snapshot_title",
        &[("t", &qn_core::time::format(window.end, "%H:%M:%S"))],
    );
    let id = core
        .state
        .workspace
        .new_view(title, channels, ViewWindow::Fixed(window));
    core.state.workspace.active_view = Some(id);
    core.ui.seen_active_view = Some(Some(id));
    if core.config.layout.mode == crate::config::LayoutMode::Clean {
        set_mode(core, WorkspaceMode::Analyze, now);
    }
}

/// Monitor's "Analyze this window": the visible span plus a short lead-in, ending at now.
pub fn analyze_visible(core: &mut Core, view_id: ViewId, now: Epoch) {
    let Some(v) = core.state.workspace.view(view_id) else {
        return;
    };
    let w = v.resolve(core.live_end(now));
    let margin = (w.duration() * 0.1).clamp(5.0, 30.0);
    analyze_range(
        core,
        view_id,
        crate::backend::TimeWindow::new(w.start - margin, w.end),
        now,
    );
}

/// Keeps the mode and the active view in step: on the first frame the remembered mode
/// picks its view; afterwards a view made active elsewhere sets the mode.
pub fn sync_mode(core: &mut Core, now: Epoch) {
    let active = core.state.workspace.active().map(|v| v.id);
    match core.ui.seen_active_view {
        None => {
            let mode = core.config.layout.workspace;
            set_mode(core, mode, now);
        }
        Some(seen) if seen != active => {
            core.ui.seen_active_view = Some(active);
            let first = core.state.workspace.views.first().map(|v| v.id);
            let mode = if active == first {
                WorkspaceMode::Monitor
            } else {
                WorkspaceMode::Analyze
            };
            if core.config.layout.workspace != mode {
                core.config.layout.workspace = mode;
                core.config_changed();
            }
        }
        _ => {}
    }
    enforce_mode(core, now);
}

/// Makes the mode and the visible view agree. Monitor shows the first view (live or
/// paused). Analyze shows the event view and, if that view is still following, freezes it.
pub fn enforce_mode(core: &mut Core, now: Epoch) {
    if core.config.layout.mode != crate::config::LayoutMode::Clean {
        return;
    }
    match core.config.layout.workspace {
        WorkspaceMode::Monitor => {
            if !core.state.workspace.views.is_empty() {
                let id = core.state.workspace.views[0].id;
                if core.state.workspace.active_view != Some(id) {
                    core.state.workspace.active_view = Some(id);
                }
            }
        }
        WorkspaceMode::Analyze => {
            if let Some(id) = analysis_view(core) {
                core.state.workspace.active_view = Some(id);
                let live_end = core.live_end(now);
                if let Some(v) = core.state.workspace.view_mut(id)
                    && v.is_live()
                {
                    let w = v.resolve(live_end);
                    v.window = ViewWindow::Fixed(w);
                }
            }
        }
    }
}

/// Whether the event has anything to inspect.
pub fn has_event(core: &Core) -> bool {
    let e = &core.state.event;
    !e.picks.is_empty() || e.origin.is_some() || !e.magnitudes.is_empty()
}

/// Whether the inspector is shown: the whole time Analyze is open, including
/// before the first pick.
pub fn inspector_visible(core: &Core) -> bool {
    core.config.layout.workspace == WorkspaceMode::Analyze
}

/// Monitor may follow or be paused. Analyze is always the event's fixed window:
/// a live flag on that view is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeBehaviour {
    /// Monitor, following the newest data.
    Following,
    /// Monitor, frozen by Pause or by scrolling back.
    Paused,
    /// Analyze: the event window, never following live data.
    Event,
}

/// The time behaviour the mode allows. Analyze is [`TimeBehaviour::Event`] even when
/// the view's flag still says live; the frame then freezes that view.
pub fn time_behaviour(mode: WorkspaceMode, view_is_live: bool) -> TimeBehaviour {
    match mode {
        WorkspaceMode::Monitor if view_is_live => TimeBehaviour::Following,
        WorkspaceMode::Monitor => TimeBehaviour::Paused,
        WorkspaceMode::Analyze => TimeBehaviour::Event,
    }
}

/// The Live/Paused button exists only in Monitor.
pub fn live_button_visible(mode: WorkspaceMode) -> bool {
    mode == WorkspaceMode::Monitor
}

/// A fixed window around the picks, padded. One pick (or picks at one instant) gets
/// 30 s centred on it. `None` when there are no picks.
pub fn fit_to_picks_window(times: &[Epoch]) -> Option<crate::backend::TimeWindow> {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for &t in times {
        if t.is_finite() {
            min = min.min(t);
            max = max.max(t);
        }
    }
    if !min.is_finite() {
        return None;
    }
    let window = if max - min < 1.0 {
        let c = (min + max) * 0.5;
        crate::backend::TimeWindow::new(c - 15.0, c + 15.0)
    } else {
        let pad = ((max - min) * 0.2).clamp(2.0, 30.0);
        crate::backend::TimeWindow::new(min - pad, max + pad)
    };
    Some(window)
}

/// Title of the event being analysed: the analysis view's title, else the origin.
pub fn event_title(core: &Core) -> String {
    if let Some(title) = analysis_view(core)
        .and_then(|id| core.state.workspace.view(id))
        .map(|v| v.title.clone())
        .filter(|t| !t.is_empty())
    {
        return title;
    }
    if let Some(o) = &core.state.event.origin {
        let mag = core
            .state
            .event
            .magnitudes
            .first()
            .map(|m| format!(" M{:.1}", m.value))
            .unwrap_or_default();
        return format!("{}{mag}", qn_core::time::format(o.hypo.time, "%m-%d %H:%M"));
    }
    tr("panel.event").to_string()
}

/// The slim top bar: ☰ menu, logo, Monitor | Analyze, the centred command search, and the
/// connection pill with the settings gear on the right.
pub fn top_bar(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let h = ui.spacing().interact_size.y.max(24.0);
    let rect = egui::Rect::from_min_size(
        ui.available_rect_before_wrap().min,
        egui::vec2(ui.available_width(), h),
    );
    // Right side first (it always fits), then the left; the search sits centred in what
    // is left between them.
    let mut right = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    if right
        .add(egui::Button::new("⚙").frame_when_inactive(false))
        .on_hover_text(tr("action.settings"))
        .clicked()
    {
        core.push_action(Action::OpenSettings);
    }
    let (color, text) = crate::ui::status_color_text(&core.active_status());
    let label = format!("{} · {}", core.active_source().name(), text);
    if widgets::pill_button(&mut right, color, &label, (rect.width() * 0.28).max(110.0))
        .on_hover_text(tr("tip.connection"))
        .clicked()
    {
        core.push_action(Action::ShowSources);
    }
    let right_left = right.min_rect().left();

    let mut left = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    left.spacing_mut().item_spacing.x = 8.0;
    left.menu_button(RichText::new("☰").size(16.0), |ui| {
        crate::ui::app_menus(ui, core);
    })
    .response
    .on_hover_text(tr("tip.menu"));
    let accent = theme::accent(&core.config.appearance);
    left.label(
        RichText::new("🐱 QuakeNeko")
            .family(crate::fonts::heading_family())
            .size(16.0)
            .color(accent),
    )
    .on_hover_text(tr("app.tagline"));
    left.add_space(4.0);
    let mut mode = core.config.layout.workspace;
    if widgets::segmented(
        &mut left,
        "qn-mode",
        &mut mode,
        &[
            (
                WorkspaceMode::Monitor,
                tr("layout.monitor"),
                tr("tip.monitor"),
            ),
            (
                WorkspaceMode::Analyze,
                tr("layout.analyze"),
                tr("tip.analyze"),
            ),
        ],
    ) {
        set_mode(core, mode, now);
    }
    let left_right = left.min_rect().right();

    // The command search, centred in the bar when there is room.
    let room = (right_left - left_right - 24.0).max(0.0);
    let w = crate::ui::palette_button_width(rect.width()).min(room);
    if w >= 80.0 {
        let cx = rect
            .center()
            .x
            .clamp(left_right + 12.0 + w / 2.0, right_left - 12.0 - w / 2.0);
        let r = egui::Rect::from_center_size(egui::pos2(cx, rect.center().y), egui::vec2(w, h));
        let chord = core.keys.label(Action::OpenPalette).unwrap_or_default();
        let weak = ui.visuals().weak_text_color();
        let btn =
            egui::Button::new(RichText::new(format!("🔍 {}", tr("palette.hint"))).color(weak))
                .right_text(RichText::new(chord).color(weak))
                .truncate();
        if ui.put(r, btn).on_hover_text(tr("tip.palette")).clicked() {
            core.push_action(Action::OpenPalette);
        }
    }
    ui.advance_cursor_after_rect(rect);
}

/// One icon button of the rail; `badge` > 0 draws a count in the corner.
fn rail_button(
    ui: &mut egui::Ui,
    icon: &str,
    active: bool,
    badge: Option<(usize, Color32)>,
    tip: &str,
) -> egui::Response {
    let size = egui::vec2(RAIL_WIDTH - 12.0, RAIL_WIDTH - 14.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let v = ui.visuals();
    let accent = ui.visuals().selection.stroke.color;
    let bg = if active {
        v.selection.bg_fill
    } else if resp.hovered() {
        v.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    p.rect_filled(rect, v.widgets.inactive.corner_radius, bg);
    if active {
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left() - 6.0, rect.top() + 6.0),
            egui::pos2(rect.left() - 3.0, rect.bottom() - 6.0),
        );
        p.rect_filled(bar, 1.5, accent);
    }
    let color = if active {
        accent
    } else if resp.hovered() {
        v.text_color()
    } else {
        v.weak_text_color()
    };
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(18.0),
        color,
    );
    if let Some((n, c)) = badge.filter(|(n, _)| *n > 0) {
        let text = if n > 99 {
            "99+".to_string()
        } else {
            n.to_string()
        };
        let font = egui::FontId::proportional(9.5);
        let g = p.layout_no_wrap(text, font, Color32::WHITE);
        let w = (g.size().x + 6.0).max(14.0);
        let b = egui::Rect::from_center_size(
            rect.right_top() + egui::vec2(-w / 2.0 + 2.0, 7.0),
            egui::vec2(w, 14.0),
        );
        p.rect_filled(b, 7.0, c);
        p.galley(b.center() - g.size() / 2.0, g, Color32::WHITE);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_text(tip)
}

/// The log's unread badge: the count and its colour (errors red, else warnings amber).
pub fn log_badge(core: &Core) -> Option<(usize, Color32)> {
    let (w, e) = core.state.notify.unread();
    if e > 0 {
        Some((w + e, status::ERROR))
    } else if w > 0 {
        Some((w, status::WARN))
    } else {
        None
    }
}

/// The activity rail.
pub fn rail(ui: &mut egui::Ui, core: &mut Core) {
    let fill = theme::mix(ui.visuals().panel_fill, ui.visuals().extreme_bg_color, 0.5);
    egui::Panel::left("qn-rail")
        .exact_size(RAIL_WIDTH)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(6, 8)),
        )
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                for d in Drawer::ALL {
                    let badge = if d == Drawer::Log {
                        log_badge(core)
                    } else {
                        None
                    };
                    let open = core.config.layout.drawer == Some(d);
                    let tip = match (d, badge) {
                        (Drawer::Log, Some((n, _))) => format!("{} {n}", tr(drawer_title(d))),
                        _ => tr(drawer_title(d)).to_string(),
                    };
                    if rail_button(ui, drawer_icon(d), open, badge, &tip).clicked() {
                        toggle_drawer(core, d);
                    }
                }
            });
        });
}

/// The side drawer with the open tool (nothing when closed). Esc closes it while the
/// pointer is not over a wave view (where Esc deselects picks).
pub fn drawer(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    // `Drawer::Event` is kept so old files deserialize; the inspector is the event's home.
    let Some(d) = core.config.layout.drawer.filter(|d| *d != Drawer::Event) else {
        return;
    };
    let ctx = ui.ctx().clone();
    if !core.ui.palette.open
        && !core.ui.settings_open
        && core.ui.hover_view.is_none()
        && !ctx.egui_wants_keyboard_input()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        set_drawer(core, None);
        return;
    }
    if d == Drawer::Log {
        core.state.notify.mark_read();
    }
    egui::Panel::left("qn-drawer")
        .resizable(true)
        .default_size(DRAWER_WIDTH)
        .size_range(240.0..=560.0)
        .frame(
            egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 10)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr(drawer_title(d))).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("🗙").frame_when_inactive(false))
                        .on_hover_text(tr("tip.close_drawer"))
                        .clicked()
                    {
                        set_drawer(core, None);
                    }
                });
            });
            ui.add_space(4.0);
            match d {
                Drawer::Sources => crate::ui::sources::show(ui, core, now),
                Drawer::Catalog => crate::ui::catalog::show(ui, core, now),
                Drawer::Event => {}
                Drawer::Log => crate::ui::log::show(ui, core),
            }
        });
}

/// The event inspector on the right (Analyze with an event only).
pub fn inspector(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    if !inspector_visible(core) {
        core.ui.inspector_rect = egui::Rect::NOTHING;
        return;
    }
    egui::Panel::right("qn-inspector")
        .resizable(true)
        .default_size(INSPECTOR_WIDTH)
        .size_range(INSPECTOR_MIN..=720.0)
        .frame(
            egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 10)),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            core.ui.inspector_rect = rect;
            ui.set_clip_rect(rect);
            ui.set_max_width(rect.width());
            ui.interact(
                rect,
                ui.scope_id().with("qn-inspector-bounds"),
                egui::Sense::hover(),
            )
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Region, false, "inspector-bounds")
            });
            crate::ui::event::inspector(ui, core, now);
        });
}

/// The canvas switcher (Waves · Helicorder · Map) and, in Analyze, the event view picker.
fn canvas_header(ui: &mut egui::Ui, core: &mut Core) {
    let mut canvas = core.config.layout.canvas;
    // Icons only when the canvas is narrow, so the view's toolbar keeps one row.
    let compact = ui.available_width() < CANVAS_COMPACT_WIDTH;
    let item = |icon: &str, key: &str, tip: &str| {
        let text = if compact {
            icon.to_string()
        } else {
            format!("{icon} {}", tr(key))
        };
        let tip = if compact {
            format!("{} — {}", tr(key), tr(tip))
        } else {
            tr(tip).to_string()
        };
        (text, tip)
    };
    let (w, wt) = item("〰", "panel.waves", "tip.canvas_waves");
    let (h, ht) = item("☰", "panel.helicorder", "tip.canvas_helicorder");
    let (m, mt) = item("🗺", "panel.map", "tip.canvas_map");
    if widgets::segmented(
        ui,
        "qn-canvas",
        &mut canvas,
        &[
            (CanvasView::Waves, w, wt),
            (CanvasView::Helicorder, h, ht),
            (CanvasView::Map, m, mt),
        ],
    ) {
        core.config.layout.canvas = canvas;
        core.config_changed();
    }
    ui.separator();
}

/// The canvas: the chosen view with its toolbar.
pub fn canvas(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let mut header = |ui: &mut egui::Ui, core: &mut Core| canvas_header(ui, core);
    match core.config.layout.canvas {
        CanvasView::Waves => {
            let id = match core.config.layout.workspace {
                WorkspaceMode::Monitor => Some(monitor_view(core)),
                WorkspaceMode::Analyze => analysis_view(core),
            };
            match id {
                Some(id) => crate::ui::waveview::show_with(ui, core, id, now, &mut header),
                None => {
                    ui.horizontal(|ui| header(ui, core));
                    if ui.button(tr("action.load_event")).clicked() {
                        core.push_action(Action::LoadEvent);
                    }
                    widgets::empty_state(ui, "🔍", tr("layout.no_event"));
                }
            }
        }
        CanvasView::Helicorder => crate::ui::helicorder::show_with(ui, core, now, &mut header),
        CanvasView::Map => crate::ui::map::show_with(ui, core, now, &mut header),
    }
}

/// Lays out the clean body (rail, drawer, inspector, canvas); returns the canvas rect.
pub fn body(ui: &mut egui::Ui, core: &mut Core, now: Epoch) -> egui::Rect {
    sync_mode(core, now);
    rail(ui, core);
    drawer(ui, core, now);
    inspector(ui, core, now);
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(egui::Margin::symmetric(10, 8)),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            ui.set_min_size(ui.available_size());
            canvas(ui, core, now);
            rect
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WorkspaceMode;

    #[test]
    fn time_behaviour_follows_the_mode() {
        assert_eq!(
            time_behaviour(WorkspaceMode::Monitor, true),
            TimeBehaviour::Following
        );
        assert_eq!(
            time_behaviour(WorkspaceMode::Monitor, false),
            TimeBehaviour::Paused
        );
        assert_eq!(
            time_behaviour(WorkspaceMode::Analyze, true),
            TimeBehaviour::Event
        );
        assert!(!live_button_visible(WorkspaceMode::Analyze));
        assert!(live_button_visible(WorkspaceMode::Monitor));
    }

    #[test]
    fn fit_to_picks_pads_the_span() {
        assert!(fit_to_picks_window(&[]).is_none());
        let w = fit_to_picks_window(&[10.0, 20.0]).unwrap();
        assert!(w.start < 10.0 && w.end > 20.0);
        let tight = fit_to_picks_window(&[10.0, 10.2]).unwrap();
        assert!((tight.end - tight.start) >= 30.0 - 1e-6);
        let now = 100.0;
        let recent = fit_to_picks_window(&[now - 1.0, now])
            .unwrap()
            .not_after(now);
        assert!((recent.end - now).abs() < 1e-9);
        assert!(recent.start < now);
    }
}
