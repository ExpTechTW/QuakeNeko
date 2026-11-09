//! Headless UI flows with egui_kittest: the whole `App` is driven through egui's
//! accessibility tree, with a scripted backend and no window.

mod common;

use std::sync::{Arc, Mutex, MutexGuard};

use common::NullBackend;
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use qn_core::{Hypocenter, Nslc, Origin, Phase, Pick, PickSource, Trace};
use quakeneko::app::{App, AppOptions};
use quakeneko::backend::{Command, Message, PickAssociation};
use quakeneko::config::Config;
use quakeneko::i18n::{self, Lang};

/// The UI language is process-global; serialise tests that render text.
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const NOW: f64 = 1_700_000_000.0;

fn app(backend: &NullBackend) -> App {
    let mut config = Config::default();
    config.general.auto_connect = false;
    App::new(config, Box::new(backend.clone()), AppOptions::default()).with_clock(Arc::new(|| NOW))
}

/// The app in the docking ("custom") layout, where every panel is a tab.
fn custom_app(backend: &NullBackend) -> App {
    let mut a = app(backend);
    a.core.config.layout.mode = quakeneko::config::LayoutMode::Custom;
    a
}

fn harness(app: App) -> Harness<'static, App> {
    // The default source name is CJK. These tests install only the embedded Latin fonts,
    // so a missing glyph is tofu rather than a panic.
    Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .build_ui_state(|ui, app: &mut App| app.ui(ui), app)
}

/// Like [`harness`], for CJK text: tests do not load system CJK fonts, so tofu is allowed.
fn cjk_harness(app: App) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .build_ui_state(|ui, app: &mut App| app.ui(ui), app)
}

/// Platform command modifier (⌘ on macOS, Ctrl elsewhere) as kittest sends it.
fn command() -> Modifiers {
    if quakeneko::keybindings::IS_MAC {
        Modifiers::MAC_CMD
    } else {
        Modifiers::CTRL
    }
}

#[test]
fn samples_ahead_of_the_clock_raise_the_skew_mark_and_the_edge_stays_now() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut app = app(&b);
    let nslc = Nslc::new("TW", "YULB", "", "BHZ");
    app.core
        .state
        .workspace
        .open_channels(std::slice::from_ref(&nslc));
    // 25 s at 20 Hz, starting 20 s before the clock: the trace ends 5 s ahead.
    app.core.state.streams.insert(
        Trace::new(nslc, NOW - 20.0, 20.0, vec![1.0; 500]),
        true,
        NOW,
    );
    let mut h = harness(app);
    h.run();
    h.get_by_label("⚠");
    let end = h
        .state()
        .core
        .state
        .workspace
        .active()
        .unwrap()
        .resolve(NOW)
        .end;
    assert!((end - NOW).abs() < 1e-6);
}

#[test]
fn a_stale_helicorder_is_replaced_when_the_listing_arrives() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut app = app(&b);
    let demo = Nslc::new("TW", "DEMO", "", "BHZ");
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    app.core
        .state
        .workspace
        .open_channels(std::slice::from_ref(&nacb));
    app.core.state.workspace.helicorder = Some(demo);
    let mut st = qn_core::Station::new("TW", "NACB", 25.0, 121.0, 10.0);
    st.channels.push(qn_core::ChannelInfo {
        cha: "BHZ".into(),
        ..Default::default()
    });
    b.push(Message::Stations {
        id: None,
        source_name: quakeneko::backend::TAIWAN_SOURCE_NAME.into(),
        stations: vec![st],
    });
    let mut h = harness(app);
    h.run();
    assert_eq!(
        h.state().core.state.workspace.helicorder.as_ref(),
        Some(&nacb)
    );
}

#[test]
fn picking_a_helicorder_channel_fetches_its_span() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut app = app(&b);
    app.core.config.layout.canvas = quakeneko::config::CanvasView::Helicorder;
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let yulb = Nslc::new("TW", "YULB", "", "BHZ");
    for (sta, lat) in [("NACB", 25.0), ("YULB", 22.0)] {
        let mut s = qn_core::Station::new("TW", sta, lat, 121.0, 10.0);
        s.channels.push(qn_core::ChannelInfo {
            cha: "BHZ".into(),
            ..Default::default()
        });
        app.core.state.stations.insert(s.id.clone(), s);
    }
    app.core.state.workspace.helicorder = Some(nacb.clone());
    let mut h = harness(app);
    h.step();
    b.take_sent();
    h.get_by_label(&nacb.to_string()).click();
    h.step();
    h.get_by_label(&yulb.to_string()).click();
    h.step();
    let windows: Vec<_> = b
        .take_sent()
        .into_iter()
        .filter_map(|c| match c {
            Command::FetchWaveforms { window, nslcs, .. } if nslcs == vec![yulb.clone()] => {
                Some(window)
            }
            _ => None,
        })
        .collect();
    assert!(!windows.is_empty(), "choosing a channel requests its hour");
    assert!(windows.iter().all(|w| w.end <= NOW + 1e-6));
    assert!(
        windows
            .iter()
            .any(|w| w.start <= NOW - 3600.0 && (w.end - NOW).abs() < 1.0),
        "{windows:?}"
    );
}

#[test]
fn analyze_this_window_guides_a_pick_and_a_location() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    let z = Nslc::new("TW", "YULB", "", "BHZ");
    a.core
        .state
        .workspace
        .open_channels(std::slice::from_ref(&z));
    a.core.state.streams.insert(
        Trace::new(z.clone(), NOW - 60.0, 20.0, vec![1.0; 800]),
        true,
        NOW,
    );
    let mut h = harness(a);
    h.step();
    h.get_by_label_contains("Found an earthquake");
    h.get_by_label("x").click();
    h.step();
    assert!(h.state().core.config.general.analyze_hint_dismissed);
    h.step();
    h.get_by_label("🔍 Analyze this window").click();
    h.step();
    assert_eq!(
        h.state().core.config.layout.workspace,
        quakeneko::config::WorkspaceMode::Analyze
    );
    assert!(h.state().core.state.event.picks.is_empty());
    h.step();
    h.get_by_label_contains("1. Pick P/S");
    assert!(
        h.query_by_label_contains("No picks").is_none()
            && h.query_by_label_contains("Not located yet").is_none()
            && h.query_by_label_contains("No magnitude yet").is_none(),
        "the empty origin, magnitude and pick texts stay hidden while the steps are showing"
    );
    assert_eq!(
        h.query_all_by_label("P").count(),
        1,
        "the pick tool is only in the wave toolbar"
    );
    h.get_by_label("P").click();
    h.step();
    assert_eq!(h.state().core.ui.pick_tool, quakeneko::ui::PickTool::P);
    let pos = egui::pos2(700.0, 300.0);
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.step();
    assert_eq!(h.state().core.state.event.picks.len(), 1);
    assert_eq!(h.state().core.state.event.picks[0].phase, Phase::P);
    for (sta, phase) in [("NACB", Phase::P), ("SSLB", Phase::P), ("YULB", Phase::S)] {
        h.state_mut().core.state.event.picks.push(Pick::manual(
            Nslc::new("TW", sta, "", "BHZ"),
            phase,
            NOW - 10.0,
        ));
    }
    h.step();
    h.get_by_label_contains("Event: 3 P / 1 S").click();
    h.step();
    assert_eq!(
        h.state().core.config.layout.workspace,
        quakeneko::config::WorkspaceMode::Analyze
    );
    b.take_sent();
    h.get_by_label("🎯 Locate").click();
    h.step();
    assert!(
        b.take_sent()
            .iter()
            .any(|c| matches!(c, Command::Locate { .. })),
        "Locate sends the command once four picks on three stations exist"
    );
    b.push(Message::Origin {
        id: 1,
        origin: qn_core::Origin {
            hypo: qn_core::Hypocenter {
                time: NOW - 20.0,
                lat: 23.5,
                lon: 121.0,
                depth_km: 10.0,
            },
            quality: 'C',
            ..Default::default()
        },
    });
    h.step();
    h.get_by_label_contains("23.5000");
    h.get_by_label_contains("located C");
}

/// At 1280 px the inspector is open, so the wave toolbar has to collapse rather than
/// draw underneath it, and every origin/arrival label has to stay inside the inspector.
#[test]
fn analyze_layout_stays_inside_the_inspector_at_1280() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    let z = Nslc::new("TW", "YULB", "", "BHZ");
    a.core
        .state
        .workspace
        .open_channels(std::slice::from_ref(&z));
    a.core
        .state
        .streams
        .insert(Trace::new(z, NOW - 60.0, 20.0, vec![1.0; 800]), true, NOW);
    for (sta, phase, dt) in [
        ("NACB", Phase::P, -30.0),
        ("NACB", Phase::S, -22.0),
        ("YULB", Phase::P, -28.0),
        ("SSLB", Phase::P, -26.0),
        ("TWGB", Phase::P, -24.0),
        ("TATO", Phase::P, -21.0),
    ] {
        a.core.state.event.picks.push(Pick::manual(
            Nslc::new("TW", sta, "", "BHZ"),
            phase,
            NOW + dt,
        ));
    }
    let arrival = |sta: &str, phase: Phase, residual: f64| qn_core::Arrival {
        nslc: Nslc::new("TW", sta, "", "BHZ"),
        phase: Some(phase),
        residual,
        ..Default::default()
    };
    a.core.state.event.origin = Some(qn_core::Origin {
        hypo: qn_core::Hypocenter {
            time: NOW - 40.0,
            lat: 23.5,
            lon: 121.0,
            depth_km: 10.0,
        },
        quality: 'C',
        rms: 0.42,
        erh_km: f64::NAN,
        erz_km: f64::NAN,
        gap_deg: 188.0,
        dmin_km: 16.5,
        n_p: 5,
        n_s: 1,
        n_stations: 5,
        velocity_model: "TW-PS-H14".into(),
        method: "HYPO71/Geiger".into(),
        arrivals: vec![
            arrival("NACB", Phase::P, 105.31),
            arrival("YULB", Phase::P, -318.78),
        ],
        ..Default::default()
    });
    a.core.config.layout.workspace = quakeneko::config::WorkspaceMode::Analyze;
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .build_ui_state(|ui, app: &mut App| app.ui(ui), a);
    for _ in 0..4 {
        h.step();
    }
    use egui_kittest::kittest::NodeT;
    h.get_by_label_contains("23.5000");
    for label in ["+105.3", "−318.8"] {
        let node = h.get_by_label_contains(label);
        let bounds = node.accesskit_node().bounding_box().expect(label);
        assert!(
            bounds.y1 - bounds.y0 < 22.0,
            "{label} stays on one line ({bounds:?})"
        );
    }
    assert!(
        h.query_all_by_label_contains("—").count() >= 2,
        "undetermined ERH and ERZ are an em dash, not NaN"
    );

    let inspector = h.state().core.ui.inspector_rect;
    let toolbar = h.state().core.ui.toolbar_rect;
    assert!(
        inspector.width() >= 380.0,
        "inspector keeps a width that fits its columns: {inspector:?}"
    );
    assert!(toolbar.width() > 0.0, "the wave toolbar was drawn");
    let overlap = toolbar.intersect(inspector);
    assert!(
        overlap.width() <= 1.0 || overlap.height() <= 1.0,
        "toolbar {toolbar:?} overlaps inspector {inspector:?}"
    );

    let mut crossed = Vec::new();
    let mut spilled = Vec::new();
    for node in h.root().children_recursive() {
        let Some(bounds) = node.accesskit_node().bounding_box() else {
            continue;
        };
        let rect = egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        );
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            continue;
        }
        let label = node.accesskit_node().label().unwrap_or_default();
        let on_toolbar = toolbar.expand(2.0).contains_rect(rect) && rect.height() <= 48.0;
        if on_toolbar {
            let cross = rect.intersect(inspector);
            if cross.width() > 1.0 && cross.height() > 1.0 {
                crossed.push(format!("{label:?} {rect:?}"));
            }
        }
        if inspector.contains(rect.center())
            && label != "inspector-bounds"
            && !inspector.expand(1.0).contains_rect(rect)
        {
            spilled.push(format!("{label:?} {rect:?}"));
        }
    }
    assert!(
        crossed.is_empty(),
        "toolbar widgets intersect the inspector: {crossed:?}"
    );
    assert!(
        spilled.is_empty(),
        "inspector labels extend outside the inspector: {spilled:?}"
    );
    assert!(
        h.query_by_label_contains("C ()").is_none(),
        "unknown sub-qualities are not shown as empty parentheses"
    );
}

/// The overflow button has its own slot: at a narrow Analyze window it must not
/// cover the span label, and no two toolbar widgets may overlap.
#[test]
fn toolbar_widgets_do_not_overlap_when_the_row_is_narrow() {
    use egui_kittest::kittest::NodeT;
    for width in [1280.0, 1000.0, 800.0] {
        let _g = lock();
        i18n::set_language(Lang::En);
        let b = NullBackend::new();
        let mut a = app(&b);
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        a.core
            .state
            .workspace
            .open_channels(std::slice::from_ref(&z));
        a.core
            .state
            .streams
            .insert(Trace::new(z, NOW - 60.0, 20.0, vec![1.0; 800]), true, NOW);
        a.core.config.layout.workspace = quakeneko::config::WorkspaceMode::Analyze;
        let mut h = Harness::builder()
            .with_size(egui::vec2(width, 800.0))
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .build_ui_state(|ui, app: &mut App| app.ui(ui), a);
        for _ in 0..3 {
            h.step();
        }
        let toolbar = h.state().core.ui.toolbar_rect;
        assert!(toolbar.width() > 0.0, "{width}: toolbar missing");
        let mut widgets = Vec::new();
        for node in h.root().children_recursive() {
            let Some(bounds) = node.accesskit_node().bounding_box() else {
                continue;
            };
            let rect = egui::Rect::from_min_max(
                egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
            );
            if rect.width() <= 1.0 || rect.height() <= 1.0 || rect.height() > 40.0 {
                continue;
            }
            if toolbar.expand(1.0).contains_rect(rect) {
                let ak = node.accesskit_node();
                // Role::Label stores its text in the value, buttons in the label.
                let label = ak.label().or_else(|| ak.value()).unwrap_or_default();
                widgets.push((label, rect));
            }
        }
        for i in 0..widgets.len() {
            for j in (i + 1)..widgets.len() {
                let (left, right) = (&widgets[i], &widgets[j]);
                if left.1.contains_rect(right.1) || right.1.contains_rect(left.1) {
                    continue;
                }
                let cross = left.1.intersect(right.1);
                assert!(
                    cross.width() <= 1.0 || cross.height() <= 1.0,
                    "{width}: {:?} overlaps {:?}\n{widgets:?}",
                    left,
                    right
                );
            }
        }
        if width >= 1000.0 {
            assert!(
                widgets.iter().any(|(label, _)| label.contains("min")),
                "{width}: the span label left the toolbar {widgets:?}"
            );
            assert!(
                widgets.iter().any(|(label, _)| label.contains("More")),
                "{width}: the overflow button has no slot {widgets:?}"
            );
        }
    }
}

#[test]
fn shell_renders_menus_and_panels() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut h = harness(custom_app(&b));
    h.run();
    h.get_by_label("File");
    h.get_by_label("Event");
    h.get_by_label_contains("Sources");
    h.get_by_label_contains("Catalog");
    h.get_by_label_contains("Search commands");
}

#[test]
fn command_palette_runs_an_action() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut h = harness(app(&b));
    h.run();
    h.key_press_modifiers(command(), Key::K);
    h.run();
    assert!(h.state().core.ui.palette.open, "palette opens with Mod+K");
    // The query field has keyboard focus as soon as the palette opens.
    // A new wave view is a dock pane, so the clean palette does not list it.
    h.event(egui::Event::Text("about".into()));
    h.run();
    h.get_by_label("About");
    h.key_press(Key::Enter);
    h.run();
    assert!(!h.state().core.ui.palette.open);
    assert!(h.state().core.ui.about_open);
}

#[test]
fn language_switches_live() {
    let _g = lock();
    let b = NullBackend::new();
    let mut h = cjk_harness(custom_app(&b));
    h.run();
    h.get_by_label("File");
    h.state_mut().core.config.general.language = Lang::ZhTw;
    h.run();
    h.get_by_label("檔案");
    h.get_by_label_contains("地圖");
    h.state_mut().core.config.general.language = Lang::Ja;
    h.run();
    h.get_by_label("ファイル");
    h.state_mut().core.config.general.language = Lang::ZhCn;
    h.run();
    h.get_by_label("文件");
    h.state_mut().core.config.general.language = Lang::En;
    h.run();
    h.get_by_label("File");
}

#[test]
fn event_panel_lists_automatic_picks() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    // The custom layout's event pane is the home for picks, so the result toast is skipped.
    let a = custom_app(&b);
    let mut h = harness(a);
    h.run();
    let mut p = Pick::manual(Nslc::new("TW", "HWA", "", "HHZ"), Phase::P, NOW - 30.0);
    p.source = PickSource::Ml("PhaseNet ETHZ".into());
    p.probability = Some(0.87);
    b.push(Message::Picks {
        id: 1,
        picks: vec![p.clone()],
        association: None,
    });
    h.run();
    h.run();
    assert_eq!(h.state().core.state.event.picks.len(), 1);
    h.get_by_label("HWA.HHZ");
    h.get_by_label("0.87");
    assert_eq!(
        h.query_all_by_label_contains("1 automatic picks").count(),
        0,
        "the event pane is showing, so there is no toast"
    );
    // Monitor hides the inspector, so the same result is a toast.
    let b = NullBackend::new();
    let mut h = harness(app(&b));
    h.run();
    b.push(Message::Picks {
        id: 1,
        picks: vec![p],
        association: None,
    });
    h.run();
    h.run();
    assert!(
        h.query_all_by_label_contains("1 automatic picks").count() >= 1,
        "toast shown while the inspector is hidden"
    );
}

/// Auto-pick that associates nothing leaves the inspector message, not a toast.
#[test]
fn unassociated_auto_pick_is_a_message_in_the_inspector() {
    let _g = lock();
    assert_eq!(
        i18n::tr_in(Lang::ZhTw, "event.none_found"),
        "此時段未偵測到地震"
    );
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    a.core.config.layout.workspace = quakeneko::config::WorkspaceMode::Analyze;
    let mut h = harness(a);
    h.step();
    b.push(Message::Picks {
        id: 1,
        picks: vec![],
        association: Some(PickAssociation {
            rejected: 4,
            events: 0,
            start: None,
        }),
    });
    h.step();
    assert!(h.state().core.state.event.picks.is_empty());
    assert!(h.state().core.state.autopick_miss);
    assert!(h.state().core.state.notify.toasts().is_empty());
    h.get_by_label_contains("No earthquake in this window");
    h.get_by_label_contains("4 picks were not part of an event and were dropped");
}

/// RMS above 3 s, and a D solution whose errors were not determined, are warnings.
#[test]
fn high_rms_origin_shows_the_warning() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    a.core.config.layout.workspace = quakeneko::config::WorkspaceMode::Analyze;
    a.core.state.event.origin = Some(Origin {
        hypo: Hypocenter {
            time: NOW - 20.0,
            lat: 23.5,
            lon: 121.0,
            depth_km: 10.0,
        },
        rms: 137.6,
        erh_km: f64::NAN,
        erz_km: f64::NAN,
        quality: 'D',
        ..Default::default()
    });
    let mut h = harness(a);
    h.step();
    h.get_by_label_contains("Unreliable location: RMS is too large");
    h.state_mut().core.state.event.origin.as_mut().unwrap().rms = 0.4;
    h.step();
    h.get_by_label_contains("Unreliable location: the errors are undetermined");
    assert!(
        h.query_by_label_contains("Unreliable location: RMS is too large")
            .is_none()
    );
}

#[test]
fn settings_open_with_shortcut_and_locate_button_sends_command() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut h = harness(app(&b));
    h.run();
    h.key_press_modifiers(command(), Key::Comma);
    h.run();
    assert!(h.state().core.ui.settings_open);
    h.get_by_label("Keyboard shortcuts").click();
    h.run();
    h.get_by_label_contains("Command palette");
    h.key_press_modifiers(command(), Key::K);
    h.run();
    assert!(
        !h.state().core.ui.palette.open,
        "the palette does not open over Settings"
    );
    h.key_press(Key::Escape);
    h.run();
    assert!(!h.state().core.ui.settings_open, "Esc closes Settings");
    for (sta, phase) in [
        ("HWA", Phase::P),
        ("HWA", Phase::S),
        ("NACB", Phase::P),
        ("YULB", Phase::P),
    ] {
        h.state_mut().core.state.event.picks.push(Pick::manual(
            Nslc::new("TW", sta, "", "BHZ"),
            phase,
            NOW - 30.0,
        ));
    }
    h.get_by_label("Analyze").click();
    h.run();
    b.take_sent();
    h.get_by_label("🎯 Locate").click();
    h.run_steps(3); // the status-bar spinner keeps repainting while the request is in flight
    assert!(b.sent().iter().any(|c| matches!(c, Command::Locate { .. })));
}

#[test]
fn keyboard_picking_over_a_trace() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    let z = Nslc::new("TW", "HWA", "", "HHZ");
    a.core
        .state
        .workspace
        .open_channels(std::slice::from_ref(&z));
    let mut h = harness(a);
    h.run();
    // Hover the middle of the wave view (centre of the window is inside it).
    h.hover_at(egui::pos2(700.0, 300.0));
    h.run();
    assert!(h.state().core.ui.hover.is_some(), "pointer is over a trace");
    h.key_press(Key::P);
    h.run();
    let picks = &h.state().core.state.event.picks;
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].phase, Phase::P);
    assert_eq!(picks[0].nslc, z);
    h.key_press(Key::U);
    h.run();
    assert_eq!(
        h.state().core.state.event.picks[0].polarity,
        qn_core::Polarity::Up
    );
    h.key_press_modifiers(command(), Key::Z);
    h.run();
    assert_eq!(
        h.state().core.state.event.picks[0].polarity,
        qn_core::Polarity::Unknown
    );
}

/// The same keyboard picking through every renderer setting: one picking state machine
/// (qn-waveview's PickController) behind the GPU/CPU stacks and the basic painter.
#[test]
fn keyboard_picking_with_every_renderer() {
    let _g = lock();
    i18n::set_language(Lang::En);
    for kind in quakeneko::config::WaveRendererKind::ALL {
        let b = NullBackend::new();
        let mut a = app(&b);
        a.core.config.performance.wave_renderer = kind;
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        a.core
            .state
            .workspace
            .open_channels(std::slice::from_ref(&z));
        let mut h = harness(a);
        h.run();
        h.hover_at(egui::pos2(700.0, 300.0));
        h.run();
        h.key_press(Key::S);
        h.run();
        h.key_press(Key::Num3);
        h.run();
        h.key_press(Key::D);
        h.run();
        let picks = &h.state().core.state.event.picks;
        assert_eq!(picks.len(), 1, "{kind:?}");
        assert_eq!(picks[0].phase, Phase::S, "{kind:?}");
        assert_eq!(picks[0].weight, 3, "{kind:?}");
        assert_eq!(picks[0].polarity, qn_core::Polarity::Down, "{kind:?}");
        // Deleting goes through the same machine.
        h.key_press(Key::Delete);
        h.run();
        assert!(h.state().core.state.event.picks.is_empty(), "{kind:?}");
        h.key_press_modifiers(command(), Key::Z);
        h.run();
        assert_eq!(h.state().core.state.event.picks.len(), 1, "{kind:?}");
    }
}

/// Dragging a pick marker moves the pick (one undoable edit); rebinding a key in the
/// shortcut table rebinds it in the wave view.
#[test]
fn dragging_a_marker_and_rebinding_keys() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    let z = Nslc::new("TW", "HWA", "", "HHZ");
    a.core
        .state
        .workspace
        .open_channels(std::slice::from_ref(&z));
    // P on F2 instead of P.
    let mut o = std::collections::BTreeMap::new();
    o.insert("pick_p".to_string(), vec!["F2".to_string()]);
    a.core.keys = quakeneko::keybindings::KeyBindings::from_overrides(&o).0;
    let mut h = harness(a);
    h.run();
    let at = egui::pos2(700.0, 300.0);
    h.hover_at(at);
    h.run();
    h.key_press(Key::P);
    h.run();
    assert!(h.state().core.state.event.picks.is_empty(), "P is unbound");
    h.key_press(Key::F2);
    h.run();
    let t0 = h.state().core.state.event.picks[0].time;
    // Press on the marker, drag right, release.
    let to = egui::pos2(760.0, 300.0);
    h.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.run();
    for x in [710.0, 730.0, 760.0] {
        h.event(egui::Event::PointerMoved(egui::pos2(x, 300.0)));
        h.run();
    }
    h.event(egui::Event::PointerButton {
        pos: to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run();
    let t1 = h.state().core.state.event.picks[0].time;
    assert!(t1 > t0, "moved later: {t0} → {t1}");
    h.key_press_modifiers(command(), Key::Z);
    h.run();
    assert_eq!(
        h.state().core.state.event.picks[0].time,
        t0,
        "one undo step"
    );
}

/// The data-sources workflow with a SeedLink source: list the server's streams (INFO),
/// filter them by channel, open a station → the app connects with those streams and
/// backfills the view's window from the FDSN waveform provider; the FDSN station query
/// refuses an unrestricted query and sends a restricted one.
#[test]
fn seedlink_station_browser_lists_filters_and_opens() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    a.core.config.layout.drawer = Some(quakeneko::config::Drawer::Sources);
    let mut h = harness(a);
    h.run_steps(3);
    b.take_sent();
    h.get_by_label("📡 List server streams").click();
    h.run_steps(3);
    let sent = b.take_sent();
    let Some(quakeneko::backend::Command::FetchStations { id, source, .. }) = sent
        .iter()
        .find(|c| matches!(c, quakeneko::backend::Command::FetchStations { .. }))
        .cloned()
    else {
        panic!("{sent:?}")
    };
    assert_eq!(source.name(), quakeneko::backend::TAIWAN_SOURCE_NAME);
    // The server answers with two stations (no coordinates from INFO STREAMS).
    let st = |net: &str, sta: &str, chans: &[&str]| {
        let mut s = qn_core::Station::new(net, sta, f64::NAN, f64::NAN, 0.0);
        for c in chans {
            s.channels.push(qn_core::ChannelInfo {
                loc: "00".into(),
                cha: c.to_string(),
                ..Default::default()
            });
        }
        s
    };
    b.push(Message::Stations {
        id: Some(id),
        source_name: quakeneko::backend::TAIWAN_SOURCE_NAME.into(),
        stations: vec![
            st("IU", "ANMO", &["BHZ", "LHZ"]),
            st("IU", "COLA", &["LHZ"]),
        ],
    });
    b.push(Message::Done { id });
    h.run_steps(3);
    h.run_steps(3);
    h.get_by_label("ANMO");
    h.get_by_label("COLA");
    // Filter by channel: COLA disappears, ANMO shows only BHZ.
    h.state_mut().core.ui.sources.channel = "BH?".into();
    h.run_steps(3);
    assert!(h.query_by_label("COLA").is_none());
    assert!(h.query_by_label("LHZ").is_none());
    // One row per station: the channels are behind the row, its actions appear on hover.
    assert!(h.query_by_label("⊕").is_none());
    h.get_by_label("ANMO").hover();
    h.run_steps(2);
    // Open the station: connect with its (filtered) channel and backfill. (The row is in
    // the accessibility tree but may be scrolled out of the list's view.)
    h.get_by_label("⊕").click_accesskit();
    h.run_steps(3);
    let sent = b.take_sent();
    let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
    assert!(
        sent.iter().any(|c| matches!(c, quakeneko::backend::Command::Connect { streams, .. } if streams == &vec![anmo.clone()])),
        "{sent:?}"
    );
    assert!(sent.iter().any(|c| matches!(c,
        quakeneko::backend::Command::FetchWaveforms { source: quakeneko::backend::DataSource::Fdsn(p), nslcs, .. }
            if p.name == "EarthScope" && nslcs == &vec![anmo.clone()])));
    assert_eq!(
        h.state().core.state.workspace.active().unwrap().channels,
        vec![anmo]
    );
    // An unrestricted FDSN station query is refused; with a network it is sent.
    h.state_mut().core.ui.sources.channel.clear();
    h.run_steps(3);
    h.get_by_label("🌐 Query EarthScope").click();
    h.run_steps(3);
    assert!(
        !b.take_sent()
            .iter()
            .any(|c| matches!(c, quakeneko::backend::Command::FetchStations { .. }))
    );
    h.state_mut().core.ui.sources.network = "IU".into();
    h.run_steps(3);
    h.get_by_label("🌐 Query EarthScope").click();
    h.run_steps(3);
    assert!(b.take_sent().iter().any(|c| matches!(c,
        quakeneko::backend::Command::FetchStations { source: quakeneko::backend::DataSource::Fdsn(_), query, .. }
            if query.network == "IU")));
}

fn spectrogram_commands(cmds: &[Command]) -> Vec<(u64, Nslc, quakeneko::backend::TimeWindow)> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::ComputeSpectrogram {
                id, nslc, window, ..
            } => Some((*id, nslc.clone(), *window)),
            _ => None,
        })
        .collect()
}

fn answer_spectrogram(b: &NullBackend, id: u64, nslc: &Nslc) {
    b.push(Message::Spectrogram {
        id,
        grid: quakeneko::backend::SpectrogramGrid {
            nslc: nslc.clone(),
            t0: 0.0,
            dt: 1.0,
            f0: 1.0,
            df: 1.0,
            n_time: 4,
            n_freq: 2,
            db: vec![0.0; 8],
        },
    });
    b.push(Message::Done { id });
}

fn spectrogram_strip_present(h: &Harness<'static, App>) -> bool {
    h.query_all_by_label_contains("Computing spectrogram")
        .count()
        > 0
        || h.query_all_by_label_contains("TW.HWA..HHZ").count() > 0
        || h.query_all_by_label_contains("TW.TTN..HHZ").count() > 0
}

/// A live spectrogram stays on screen as the axis moves, and follows the selected channel.
#[test]
fn live_spectrogram_strip_stays_visible_and_refreshes() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let clock = Arc::new(Mutex::new(NOW));
    let tick = clock.clone();
    let mut config = Config::default();
    config.general.auto_connect = false;
    let app = App::new(config, Box::new(b.clone()), AppOptions::default()).with_clock(Arc::new(
        move || *tick.lock().unwrap_or_else(|e| e.into_inner()),
    ));
    let mut h = harness(app);
    let z1 = Nslc::new("TW", "HWA", "", "HHZ");
    let z2 = Nslc::new("TW", "TTN", "", "HHZ");
    {
        let ws = &mut h.state_mut().core.state.workspace;
        ws.open_channels(&[z1.clone(), z2.clone()]);
        ws.selected = None;
    }
    h.run();
    b.take_sent();
    assert!(
        h.state().core.state.workspace.selected.is_none(),
        "nothing is selected yet"
    );
    assert!(h.state().core.state.workspace.active().unwrap().is_live());

    // No row is selected: the view type applies to every row.
    h.state_mut()
        .core
        .push_action(quakeneko::actions::Action::ViewSpectrogram);
    h.run_steps(2);
    let views = h
        .state()
        .core
        .state
        .workspace
        .active()
        .unwrap()
        .channel_views
        .clone();
    assert_eq!(
        views,
        vec![
            quakeneko::state::workspace::ChannelView::Spectrogram,
            quakeneko::state::workspace::ChannelView::Spectrogram,
        ]
    );
    assert!(
        h.query_all_by_label_contains("Computing spectrogram")
            .count()
            >= 2,
        "each spectrogram row shows the computing hint"
    );

    let specs = spectrogram_commands(&b.take_sent());
    assert_eq!(specs.len(), 2, "every row is requested: {specs:?}");
    assert!(specs.iter().any(|(_, n, _)| n == &z1));
    assert!(specs.iter().any(|(_, n, _)| n == &z2));
    let first_end = specs.iter().find(|(_, n, _)| n == &z1).unwrap().2.end;
    for spec in &specs {
        answer_spectrogram(&b, spec.0, &spec.1);
    }
    h.run_steps(2);
    assert!(h.state().core.state.spectrogram_pending.is_empty());
    assert_eq!(
        h.query_all_by_label_contains("Computing spectrogram")
            .count(),
        0
    );
    h.get_by_label_contains("TW.HWA..HHZ");

    let span = {
        let now = *clock.lock().unwrap_or_else(|e| e.into_inner());
        h.state()
            .core
            .state
            .workspace
            .active()
            .unwrap()
            .resolve(now)
            .duration()
    };
    // Past the window the first grid was computed for, and past one refresh interval.
    *clock.lock().unwrap_or_else(|e| e.into_inner()) +=
        span + quakeneko::ui::waveview::SPECTROGRAM_REFRESH_S;
    h.run_steps(2);
    assert!(
        spectrogram_strip_present(&h),
        "the strip stays after the live window has moved on"
    );
    let specs = spectrogram_commands(&b.take_sent());
    assert!(
        specs
            .iter()
            .any(|(_, n, w)| n == &z1 && w.end > first_end + span * 0.5),
        "a refresh ComputeSpectrogram was sent for the new window: {specs:?}"
    );
    let refresh = specs.iter().find(|(_, n, _)| n == &z1).unwrap();
    answer_spectrogram(&b, refresh.0, &z1);
    h.run_steps(2);

    let kinds = h
        .state()
        .core
        .state
        .workspace
        .active()
        .unwrap()
        .channel_views
        .clone();
    assert!(
        kinds
            .iter()
            .all(|k| *k == quakeneko::state::workspace::ChannelView::Spectrogram),
        "both rows stay spectrograms"
    );
}

/// Selecting two of three rows and pressing `/` makes those two spectrograms; `,` restores
/// waveforms; `S` still places an S pick.
#[test]
fn view_type_keys_apply_to_the_selection_and_s_still_picks() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut a = app(&b);
    let z1 = Nslc::new("TW", "HWA", "", "HHZ");
    let z2 = Nslc::new("TW", "TTN", "", "HHZ");
    let z3 = Nslc::new("TW", "SSLB", "", "HHZ");
    a.core
        .state
        .workspace
        .open_channels(&[z1.clone(), z2.clone(), z3.clone()]);
    let view = a.core.state.workspace.active().unwrap().id;
    // Opening channels selects the first one; the stack would otherwise collapse a
    // multi-selection down to that channel on the next frame.
    a.core.state.workspace.selected = None;
    a.core
        .ui
        .wave_selection
        .insert(view, vec![z1.clone(), z2.clone()]);
    let mut h = harness(a);
    h.run_steps(2);
    b.take_sent();
    h.key_press(Key::Slash);
    h.run_steps(2);
    let kinds = h
        .state()
        .core
        .state
        .workspace
        .active()
        .unwrap()
        .channel_views
        .clone();
    use quakeneko::state::workspace::ChannelView;
    assert_eq!(
        kinds,
        vec![
            ChannelView::Spectrogram,
            ChannelView::Spectrogram,
            ChannelView::Wave
        ]
    );
    let specs = spectrogram_commands(&b.take_sent());
    assert!(specs.iter().any(|(_, n, _)| n == &z1), "{specs:?}");
    assert!(specs.iter().any(|(_, n, _)| n == &z2), "{specs:?}");
    assert!(!specs.iter().any(|(_, n, _)| n == &z3), "{specs:?}");
    h.key_press(Key::Comma);
    h.run_steps(2);
    let kinds = h
        .state()
        .core
        .state
        .workspace
        .active()
        .unwrap()
        .channel_views
        .clone();
    assert!(kinds.iter().all(|k| *k == ChannelView::Wave));
    h.hover_at(egui::pos2(700.0, 300.0));
    h.run_steps(2);
    h.key_press(Key::S);
    h.run_steps(2);
    let picks = &h.state().core.state.event.picks;
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].phase, Phase::S);
    assert!(
        h.state()
            .core
            .state
            .workspace
            .active()
            .unwrap()
            .channel_views
            .iter()
            .all(|k| *k == ChannelView::Wave),
        "S places a pick and does not switch the row to spectra"
    );
}

/// Steps the harness (with real time passing) until `done` holds or `secs` elapse.
fn step_until(h: &mut Harness<'static, App>, secs: f64, done: impl Fn(&App) -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed().as_secs_f64() < secs {
        h.step();
        if done(h.state()) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

/// The clean layout: Monitor/Analyze, one drawer at a time from the rail (toggling, Esc),
/// the inspector throughout Analyze (a guide before the first pick), and the log's unread badge.
#[test]
fn clean_layout_modes_drawers_inspector_and_log_badge() {
    use egui::accesskit::Role;
    use quakeneko::config::{Drawer, LayoutMode, WorkspaceMode};
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut h = harness(app(&b));
    h.run();
    let layout = |h: &Harness<'static, App>| h.state().core.config.layout.clone();
    assert_eq!(layout(&h).mode, LayoutMode::Clean);
    assert_eq!(layout(&h).workspace, WorkspaceMode::Monitor);
    assert_eq!(layout(&h).drawer, None);
    assert!(h.query_by_label("File").is_none(), "menus live in ☰");
    h.get_by_label_contains("Search commands");

    // One drawer at a time; the icon toggles it.
    h.get_by_role_and_label(Role::Button, "Sources").click();
    h.run();
    assert_eq!(layout(&h).drawer, Some(Drawer::Sources));
    h.get_by_label("DATA SOURCE");
    h.get_by_role_and_label(Role::Button, "Catalog").click();
    h.run();
    assert_eq!(layout(&h).drawer, Some(Drawer::Catalog));
    assert!(h.query_by_label("DATA SOURCE").is_none());
    h.get_by_role_and_label(Role::Button, "Catalog").click();
    h.run();
    assert_eq!(layout(&h).drawer, None);
    // Esc closes the drawer. The event has no rail button: the inspector is its home.
    h.get_by_role_and_label(Role::Button, "Sources").click();
    h.run();
    assert_eq!(layout(&h).drawer, Some(Drawer::Sources));
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(layout(&h).drawer, None);
    assert!(h.query_by_role_and_label(Role::Button, "Event").is_none());

    // Analyze without an event: a snapshot of the live window and the empty guide.
    let views = h.state().core.state.workspace.views.len();
    h.get_by_label("Analyze").click();
    h.run();
    assert_eq!(layout(&h).workspace, WorkspaceMode::Analyze);
    let ws = &h.state().core.state.workspace;
    assert_eq!(ws.views.len(), views + 1, "a snapshot view");
    assert_ne!(ws.active_view, Some(ws.views[0].id));
    assert!(!ws.active().unwrap().is_live());
    h.get_by_label_contains("1. Pick P/S");
    // With a pick the guide gives way to the origin and the processing buttons.
    h.state_mut().core.state.event.picks.push(Pick::manual(
        Nslc::new("TW", "HWA", "", "HHZ"),
        Phase::P,
        NOW - 30.0,
    ));
    h.run();
    h.get_by_label_contains("Magnitude");
    h.get_by_label_contains("Auto-pick");
    h.state_mut().core.state.event_dirty = true;
    h.run();
    h.get_by_label("Unsaved");
    // A drawer does not replace the inspector.
    h.get_by_role_and_label(Role::Button, "Log").click();
    h.run();
    assert_eq!(layout(&h).drawer, Some(Drawer::Log));
    assert!(h.query_by_label_contains("Magnitude").is_some());
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(layout(&h).drawer, None);
    // Back to Monitor: the first (live) view, no inspector.
    h.get_by_label("Monitor").click();
    h.run();
    assert_eq!(layout(&h).workspace, WorkspaceMode::Monitor);
    let ws = &h.state().core.state.workspace;
    assert_eq!(ws.active_view, Some(ws.views[0].id));
    assert!(ws.views[0].is_live());
    assert!(h.query_by_label_contains("Magnitude").is_none());

    // The log badge counts unread warnings and errors until the log is opened.
    // Info never counts, even when it is logged beside them.
    h.state_mut().core.state.notify.log(
        quakeneko::backend::LogLevel::Info,
        "catalog refreshed",
        NOW,
    );
    h.state_mut()
        .core
        .state
        .notify
        .log(quakeneko::backend::LogLevel::Warn, "careful", NOW);
    h.state_mut()
        .core
        .state
        .notify
        .log(quakeneko::backend::LogLevel::Error, "broken", NOW);
    h.run();
    assert_eq!(h.state().core.state.notify.unread(), (1, 1));
    h.get_by_label("Log 2").click();
    h.run();
    h.run();
    assert_eq!(layout(&h).drawer, Some(Drawer::Log));
    assert_eq!(h.state().core.state.notify.unread(), (0, 0));
    assert!(h.query_by_label("Log 2").is_none());
}

/// The custom layout is opt-in and switches live; "Reset layout" keeps the mode.
#[test]
fn custom_layout_is_opt_in() {
    use quakeneko::config::LayoutMode;
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut h = harness(app(&b));
    h.run();
    h.state_mut()
        .core
        .push_action(quakeneko::actions::Action::ToggleLayout);
    h.run();
    h.run();
    assert_eq!(h.state().core.config.layout.mode, LayoutMode::Custom);
    h.get_by_label("File");
    h.get_by_label_contains("Catalog");
    h.state_mut()
        .core
        .push_action(quakeneko::actions::Action::ResetLayout);
    h.run();
    assert_eq!(h.state().core.config.layout.mode, LayoutMode::Custom);
    h.state_mut()
        .core
        .push_action(quakeneko::actions::Action::ToggleLayout);
    h.run();
    h.run();
    assert_eq!(h.state().core.config.layout.mode, LayoutMode::Clean);
    assert!(h.query_by_label("File").is_none());
}

/// Toasts are opaque cards stacked above the status bar without overlapping, at most three,
/// newest at the bottom; a click dismisses one.
#[test]
fn toasts_stack_above_the_status_bar() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let b = NullBackend::new();
    let mut h = harness(app(&b));
    h.run();
    for i in 0..5 {
        h.state_mut().core.state.notify.toast(
            quakeneko::backend::LogLevel::Info,
            format!("toast number {i}"),
            NOW,
        );
    }
    h.run();
    h.run();
    assert!(
        h.query_by_label("toast number 0").is_none(),
        "only three kept"
    );
    assert!(h.query_by_label("toast number 1").is_none());
    let rects: Vec<egui::Rect> = (2..5)
        .map(|i| h.get_by_label(&format!("toast number {i}")).rect())
        .collect();
    for w in rects.windows(2) {
        assert!(
            w[0].bottom() < w[1].top(),
            "stacked, oldest on top: {rects:?}"
        );
    }
    let status = h.get_by_label_contains("packets/s").rect();
    assert!(
        rects[2].bottom() < status.top(),
        "above the status bar: {rects:?} vs {status:?}"
    );
    assert!(rects.iter().all(|r| r.right() <= 1400.0 - 8.0));
    h.get_by_label("toast number 4").click();
    h.run();
    h.run();
    assert!(h.query_by_label("toast number 4").is_none(), "dismissed");
    assert_eq!(h.state().core.state.notify.toasts().len(), 2);
}

/// BH channels from the recorded station text, for the off-screen render.
fn recorded_bh_stations(path: &std::path::Path) -> Vec<qn_core::Station> {
    let text = std::fs::read_to_string(path).expect("station.txt");
    let mut map: std::collections::BTreeMap<(String, String), qn_core::Station> =
        std::collections::BTreeMap::new();
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let c: Vec<&str> = line.split('|').collect();
        if c.len() < 15 {
            continue;
        }
        let cha = c[3];
        if !(cha.len() == 3 && cha.starts_with("BH")) {
            continue;
        }
        let net = c[0].to_string();
        let sta = c[1].to_string();
        let loc = if c[2] == "--" {
            String::new()
        } else {
            c[2].to_string()
        };
        let lat: f64 = c[4].parse().unwrap_or(f64::NAN);
        let lon: f64 = c[5].parse().unwrap_or(f64::NAN);
        let elev: f64 = c[6].parse().unwrap_or(0.0);
        let rate: f64 = c[14].parse().unwrap_or(0.0);
        let st = map
            .entry((net.clone(), sta.clone()))
            .or_insert_with(|| qn_core::Station::new(&net, &sta, lat, lon, elev));
        st.channels.push(qn_core::ChannelInfo {
            loc,
            cha: cha.to_string(),
            rate,
            ..Default::default()
        });
    }
    map.into_values().collect()
}

/// Monitor showing the recorded Taiwan miniSEED, clock parked at the end of the record.
fn app_showing_recorded_taiwan(mut config: Config, options: AppOptions) -> App {
    config.general.auto_connect = false;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let traces =
        qn_mseed::read_traces(&std::fs::read(root.join("taiwan.mseed")).expect("taiwan.mseed"))
            .expect("decode taiwan.mseed");
    let end = traces.iter().map(|t| t.end()).fold(0.0_f64, f64::max);
    // QN_CLOCK_AFTER moves the clock past the record so the live edge shows a latency gap.
    let after = std::env::var("QN_CLOCK_AFTER")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let clock = end + after;
    let present: std::collections::HashSet<Nslc> = traces.iter().map(|t| t.nslc.clone()).collect();
    let stations = recorded_bh_stations(&root.join("station.txt"));
    let mut app =
        App::new(config, Box::new(NullBackend::new()), options).with_clock(Arc::new(move || clock));
    quakeneko::state::apply(
        &mut app.core.state,
        Message::Stations {
            id: None,
            source_name: quakeneko::backend::TAIWAN_SOURCE_NAME.into(),
            stations,
        },
        clock,
    );
    for t in traces {
        app.core.state.streams.insert(t, true, clock);
    }
    let mut rows: Vec<(f64, Nslc)> = app
        .core
        .state
        .stations
        .values()
        .flat_map(|s| {
            s.channels
                .iter()
                .filter(|c| c.cha == "BHZ")
                .map(|c| (s.lat, Nslc::new(&s.id.net, &s.id.sta, &c.loc, &c.cha)))
        })
        .filter(|(_, n)| present.contains(n))
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    let chans: Vec<Nslc> = rows.into_iter().map(|(_, n)| n).collect();
    app.core.state.workspace.open_channels(&chans);
    app
}

#[test]
fn recorded_monitor_opens_only_streams_that_have_samples() {
    let app = app_showing_recorded_taiwan(Config::default(), AppOptions::default());
    let chans = &app.core.state.workspace.active().unwrap().channels;
    assert!(
        chans
            .iter()
            .any(|n| *n == Nslc::new("IU", "TATO", "00", "BHZ"))
    );
    assert!(chans.iter().all(|n| n.cha == "BHZ"));
    assert!(chans.iter().all(|n| n.loc != "10"));
    assert!(chans.iter().all(|n| !(n.sta == "TATO" && n.loc.is_empty())));
    for n in chans {
        assert!(
            app.core.state.streams.live(n).is_some(),
            "{n} is open without samples"
        );
    }
}

/// With `QN_VIEWTYPE` set, the Monitor shows one wave, one spectrum, one spectrogram and one
/// particle-motion row from the recorded Taiwan streams.
fn mixed_view_rows(app: &mut App) {
    if std::env::var("QN_VIEWTYPE").is_err() {
        return;
    }
    use quakeneko::state::workspace::ChannelView;
    let z = Nslc::new("TW", "NACB", "", "BHZ");
    let n = Nslc::new("TW", "NACB", "", "BHN");
    let e = Nslc::new("TW", "NACB", "", "BHE");
    let s = Nslc::new("TW", "SSLB", "", "BHZ");
    let view = app.core.state.workspace.active().expect("monitor").id;
    let now = app.core.now();
    let window = app
        .core
        .state
        .workspace
        .view(view)
        .unwrap()
        .resolve(app.core.live_end(now));
    let params = {
        let v = app.core.state.workspace.view_mut(view).unwrap();
        v.channels = vec![z, n, e.clone(), s];
        v.channel_views = vec![
            ChannelView::Wave,
            ChannelView::Spectra,
            ChannelView::Spectrogram,
            ChannelView::ParticleMotion,
        ];
        v.spectrogram.params()
    };
    let compute = quakeneko::backend::dsp::spectrogram_compute_window(window, params.window_s);
    let traces: Vec<qn_core::Trace> = app
        .core
        .state
        .streams
        .segments(&e, compute.start, compute.end)
        .into_iter()
        .cloned()
        .collect();
    let grid = quakeneko::backend::dsp::spectrogram_grid(&e, &traces, &compute, &params)
        .expect("recorded spectrogram");
    app.core.state.view_spectrograms.insert(
        (view, e.clone()),
        quakeneko::state::ViewSpectrogram {
            grid: grid.clone(),
            t0: window.start,
            t1: window.end,
            window_len: window.duration(),
        },
    );
    app.core.state.spectrograms.insert(e.clone(), grid);
    // The held grid already covers this live window, so the snapshot does not
    // immediately ask for another one.
    app.core.ui.spectrogram_requested.insert((view, e), now);
}

/// With `QN_SPECTRO2` set, four BHZ rows: two waveforms, a 20 Hz spectrogram and
/// the 40 Hz TATO spectrogram. The renderer caps each row at its own Nyquist.
fn spectro2_rows(app: &mut App) {
    if std::env::var("QN_SPECTRO2").is_err() {
        return;
    }
    use quakeneko::state::workspace::ChannelView;
    let nacb = Nslc::new("TW", "NACB", "", "BHZ");
    let yulb = Nslc::new("TW", "YULB", "", "BHZ");
    let tato = Nslc::new("IU", "TATO", "00", "BHZ");
    let sslb = Nslc::new("TW", "SSLB", "", "BHZ");
    let view = app.core.state.workspace.active().expect("monitor").id;
    let now = app.core.now();
    let window = app
        .core
        .state
        .workspace
        .view(view)
        .unwrap()
        .resolve(app.core.live_end(now));
    let params = {
        let v = app.core.state.workspace.view_mut(view).unwrap();
        v.channels = vec![nacb.clone(), yulb.clone(), tato.clone(), sslb.clone()];
        v.channel_views = vec![
            ChannelView::Wave,
            ChannelView::Spectrogram,
            ChannelView::Spectrogram,
            ChannelView::Wave,
        ];
        v.spectrogram.auto_db = true;
        v.spectrogram.fmax = 25.0;
        v.spectrogram.params()
    };
    let compute = quakeneko::backend::dsp::spectrogram_compute_window(window, params.window_s);
    for nslc in [yulb, tato] {
        let traces: Vec<qn_core::Trace> = app
            .core
            .state
            .streams
            .segments(&nslc, compute.start, compute.end)
            .into_iter()
            .cloned()
            .collect();
        let grid = quakeneko::backend::dsp::spectrogram_grid(&nslc, &traces, &compute, &params)
            .expect("recorded spectrogram");
        app.core.state.view_spectrograms.insert(
            (view, nslc.clone()),
            quakeneko::state::ViewSpectrogram {
                grid: grid.clone(),
                t0: window.start,
                t1: window.end,
                window_len: window.duration(),
            },
        );
        app.core.state.spectrograms.insert(nslc.clone(), grid);
        app.core.ui.spectrogram_requested.insert((view, nslc), now);
    }
}

/// Renders the Monitor with recorded Taiwan data to a PNG (no network, no window).
/// Run with `QN_SNAPSHOT=/path/to/out.png cargo test -p quakeneko --test ui_flows -- --ignored`.
#[test]
#[ignore = "renders with the GPU; writes a PNG when QN_SNAPSHOT is set"]
fn render_demo_snapshot() {
    let _g = lock();
    let lang = std::env::var("QN_LANG")
        .ok()
        .and_then(|l| Lang::from_code(&l))
        .unwrap_or(Lang::En);
    let mut config = Config::default();
    config.general.language = lang;
    // QN_THEME=light|dark, QN_SIZE=WxH (default 1500x920), QN_SOURCE=<source key>.
    if std::env::var("QN_THEME").is_ok_and(|t| t == "light") {
        config.appearance.theme = quakeneko::config::ThemeMode::Light;
    }
    // QN_DRAWER=sources|catalog|log opens a drawer. `event` has no drawer: Analyze is
    // requested instead (applied once the app exists).
    let analyze = std::env::var("QN_MODE").is_ok_and(|m| m.eq_ignore_ascii_case("analyze"))
        || std::env::var("QN_DRAWER").is_ok_and(|d| d == "event");
    config.layout.drawer = match std::env::var("QN_DRAWER").as_deref() {
        Ok("sources") => Some(quakeneko::config::Drawer::Sources),
        Ok("catalog") => Some(quakeneko::config::Drawer::Catalog),
        Ok("log") => Some(quakeneko::config::Drawer::Log),
        _ => None,
    };
    if std::env::var("QN_CUSTOM").is_ok() {
        config.layout.mode = quakeneko::config::LayoutMode::Custom;
    }
    // QN_MAP=standard|terrain|streets sets the one base style and shows the map.
    // QN_MAP_VIEW=lat,lon,zoom sets its view.
    if let Ok(layers) = std::env::var("QN_MAP") {
        config.map.base = if layers.contains("streets") {
            qn_map::MapBase::Streets
        } else if layers.contains("terrain") {
            qn_map::MapBase::Terrain
        } else {
            qn_map::MapBase::Standard
        };
        config.layout.canvas = quakeneko::config::CanvasView::Map;
    }
    if let Ok(view) = std::env::var("QN_MAP_VIEW") {
        let v: Vec<f64> = view.split(',').filter_map(|x| x.parse().ok()).collect();
        if let [lat, lon, zoom] = v[..] {
            config.map.center = [lat, lon];
            config.map.zoom = zoom;
        }
    }
    if let Ok(src) = std::env::var("QN_SOURCE") {
        config.sources.active = src;
        config.general.auto_connect = false;
    }
    let size = std::env::var("QN_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some(egui::vec2(w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or(egui::vec2(1500.0, 920.0));
    let mut app = app_showing_recorded_taiwan(
        config,
        AppOptions {
            system_fonts: true,
            gpu: true,
            // QN_MAP_TILES=1 lets the map download its tiles (network).
            map_tiles: std::env::var("QN_MAP_TILES").is_ok(),
            ..Default::default()
        },
    );
    mixed_view_rows(&mut app);
    spectro2_rows(&mut app);
    // The waveform widgets draw through paint callbacks: install their renderer into the
    // render state the snapshot renderer uses.
    let render_state = egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        egui_wgpu::RendererOptions::PREDICTABLE,
    );
    qn_waveview::gpu::install(&render_state, 1);
    qn_map::gpu::install(&render_state, 1);
    let mut h = Harness::builder()
        .with_size(size)
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
            render_state,
        ))
        .build_ui_state(|ui, app: &mut App| app.ui(ui), app);
    for _ in 0..8 {
        h.step();
    }
    if let Ok(pane) = std::env::var("QN_PANE") {
        for p in pane.split(',') {
            let a = match p {
                "map" => quakeneko::actions::Action::ShowMap,
                "heli" => quakeneko::actions::Action::ShowHelicorder,
                "catalog" => quakeneko::actions::Action::ShowCatalog,
                "log" => quakeneko::actions::Action::ShowLog,
                _ => quakeneko::actions::Action::ShowWaveView,
            };
            h.state_mut().core.push_action(a);
        }
        for _ in 0..5 {
            h.step();
        }
    }
    if std::env::var("QN_TOASTS").is_ok() {
        let now = qn_core::time::now();
        let n = &mut h.state_mut().core.state.notify;
        use quakeneko::backend::LogLevel;
        n.toast(LogLevel::Info, "Catalog: 42 events", now);
        n.toast(
            LogLevel::Warn,
            "Query too broad: add a network or region",
            now,
        );
        n.toast(
            LogLevel::Error,
            "EarthScope: connection refused (rtserve.earthscope.org:18000)",
            now,
        );
        n.toast(LogLevel::Info, "Located: M 4.2, depth 12 km", now);
        for _ in 0..3 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    // Let the map's tiles arrive (they stream in on worker threads).
    if std::env::var("QN_MAP_TILES").is_ok() {
        for _ in 0..100 {
            h.step();
            if !h.state_mut().core.ui.map.view.is_loading() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for _ in 0..3 {
            h.step();
        }
    }
    if analyze {
        let event = std::env::var("QN_EVENT").unwrap_or_default();
        let core = &mut h.state_mut().core;
        let now = core.now();
        if event == "located" {
            for (sta, phase, dt) in [
                ("NACB", Phase::P, -30.0),
                ("NACB", Phase::S, -22.0),
                ("YULB", Phase::P, -28.0),
                ("SSLB", Phase::P, -26.0),
            ] {
                core.state.event.upsert_pick(Pick::manual(
                    Nslc::new("TW", sta, "", "BHZ"),
                    phase,
                    now + dt,
                ));
            }
            for (sta, phase, dt) in [
                ("TWGB", Phase::P, -24.0),
                ("TATO", Phase::P, -21.0),
                ("YHNB", Phase::P, -19.0),
                ("TPUB", Phase::P, -18.0),
            ] {
                core.state.event.upsert_pick(Pick::manual(
                    Nslc::new("TW", sta, "", "BHZ"),
                    phase,
                    now + dt,
                ));
            }
            let arrival = |sta: &str, phase: Phase, residual: f64| qn_core::Arrival {
                nslc: Nslc::new("TW", sta, "", "BHZ"),
                phase: Some(phase),
                residual,
                ..Default::default()
            };
            core.state.event.origin = Some(qn_core::Origin {
                hypo: qn_core::Hypocenter {
                    time: now - 40.0,
                    lat: 23.7,
                    lon: 121.4,
                    depth_km: 12.0,
                },
                quality: 'C',
                rms: 0.42,
                erh_km: f64::NAN,
                erz_km: f64::NAN,
                gap_deg: 188.0,
                dmin_km: 16.5,
                n_p: 7,
                n_s: 1,
                n_stations: 7,
                velocity_model: "TW-PS-H14".into(),
                method: "HYPO71/Geiger".into(),
                arrivals: vec![
                    arrival("NACB", Phase::P, 105.31),
                    arrival("YULB", Phase::P, -318.78),
                    arrival("SSLB", Phase::P, 0.4),
                    arrival("TWGB", Phase::P, -1.2),
                    arrival("TATO", Phase::P, 2.0),
                    arrival("YHNB", Phase::P, f64::NAN),
                ],
                ..Default::default()
            });
        } else if event != "empty" && core.state.event.picks.is_empty() {
            core.state.event.upsert_pick(Pick::manual(
                Nslc::new("TW", "HWA", "", "HHZ"),
                Phase::P,
                now - 40.0,
            ));
        }
        quakeneko::ui::clean::set_mode(core, quakeneko::config::WorkspaceMode::Analyze, now);
        h.step();
    }
    if std::env::var("QN_SETTINGS").is_ok() {
        h.state_mut().core.ui.palette.open = false;
        h.state_mut().core.ui.settings_open = true;
        // QN_SETTINGS=map opens the map page.
        if std::env::var("QN_SETTINGS").is_ok_and(|p| p == "map") {
            h.state_mut().core.ui.settings_page = quakeneko::ui::settings::Page::Map;
        }
        for _ in 0..3 {
            h.step();
        }
    }
    // QN_PAN=hatch draws a window older than the record while its archive fetch is
    // in flight. QN_PAN=filled is the same window after the reply has landed.
    if let Ok(pan) = std::env::var("QN_PAN") {
        let core = &mut h.state_mut().core;
        let now = core.now();
        let window = quakeneko::backend::TimeWindow::new(now - 7200.0, now - 6900.0);
        if let Some(view) = core.state.workspace.views.first_mut() {
            view.channels.truncate(3);
            view.channel_views =
                vec![quakeneko::state::workspace::ChannelView::Wave; view.channels.len()];
            view.window = quakeneko::state::workspace::ViewWindow::Fixed(window);
        }
        core.state.workspace.active_view = core.state.workspace.views.first().map(|v| v.id);
        if pan == "filled" {
            let channels = core
                .state
                .workspace
                .active()
                .map(|v| v.channels.clone())
                .unwrap_or_default();
            for n in channels {
                let samples: Vec<f32> =
                    (0..6000).map(|i| (i as f32 * 0.04).sin() * 800.0).collect();
                core.state
                    .streams
                    .insert(Trace::new(n, window.start, 20.0, samples), false, now);
            }
        } else {
            core.backfill_views(now);
        }
        // render() snapshots the last frame; step once so the new window is drawn.
        h.step();
    }
    let image = h.render().expect("render");
    if let Ok(path) = std::env::var("QN_SNAPSHOT") {
        image.save(&path).expect("save png");
    }
    i18n::set_language(Lang::En);
}

/// The whole app on the default Taiwan SeedLink source, rendered off-screen through the
/// GPU widgets (network; run by hand). Streams IU.ANMO.00.BHZ and TW.KMNB..BHZ and checks
/// both channels hold data.
#[test]
#[ignore = "needs the network (rtserve.earthscope.org) and a GPU"]
fn render_live_snapshot() {
    let _g = lock();
    i18n::set_language(Lang::En);
    let mut config = Config::default();
    config.general.auto_connect = false;
    config.data.live_span_s = 180.0;
    let backend =
        quakeneko::backend::real::RealBackend::spawn(quakeneko::backend::real::RealConfig {
            settings: config.backend_settings(),
            ..Default::default()
        });
    let app = App::new(
        config,
        Box::new(backend),
        AppOptions {
            system_fonts: true,
            gpu: true,
            ..Default::default()
        },
    );
    let render_state = egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        egui_wgpu::RendererOptions::PREDICTABLE,
    );
    qn_waveview::gpu::install(&render_state, 1);
    qn_map::gpu::install(&render_state, 1);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1500.0, 920.0))
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
            render_state,
        ))
        .build_ui_state(|ui, app: &mut App| app.ui(ui), app);
    h.step();
    let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
    let kmnb = Nslc::new("TW", "KMNB", "", "BHZ");
    let now = qn_core::time::now();
    h.state_mut()
        .core
        .open_channels(vec![anmo.clone(), kmnb.clone()], now);
    let ok = step_until(&mut h, 90.0, |a| {
        let s = &a.core.state.streams;
        [&anmo, &kmnb].iter().all(|n| {
            s.live(n).is_some_and(|b| b.total_samples() > 2000)
                && s.is_live(n, qn_core::time::now())
        })
    });
    for _ in 0..10 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let s = &h.state().core.state.streams;
    for n in [&anmo, &kmnb] {
        let b = s.live(n);
        eprintln!(
            "{n}: {} samples, {:.0} s, latency {:?}",
            b.map_or(0, |b| b.total_samples()),
            b.and_then(|b| Some(b.end()? - b.start()?)).unwrap_or(0.0),
            s.latency(n, qn_core::time::now())
        );
    }
    eprintln!("link: {:?}", h.state().core.state.link_stats);
    let image = h.render().expect("render");
    if let Ok(path) = std::env::var("QN_SNAPSHOT") {
        image.save(&path).expect("save png");
    }
    assert!(ok, "both channels stream");
}
