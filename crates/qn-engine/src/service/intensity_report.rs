//! The intensity map's share image (`qn_report::render_intensity_report`):
//! the 震度 mode's view of a window on one scale, with the current event.

use std::path::{Path, PathBuf};

use crossbeam_channel::Sender;
use qn_core::{Epoch, Station};
use qn_report::{
    IntensityEventInput, IntensityReportInput, IntensityScale, IntensityStationInput,
    MagnitudeInput, ScaleReadingInput,
};

use super::Actor;
use super::report::{format_epoch_tz, format_tz_label, run_off_engine};
use crate::intensity_map::{
    DetachedRead, IntensityKey, IntensityMapView, IntensityStatus, ScaleReading, StationInput,
    StationScales, plan_intensity,
};

/// The answer when no station of the window was read.
pub const NOTHING_MEASURED: &str = "這個時間窗內沒有測站測得震度，無法產生震度分布圖";

/// The reply to an intensity image request.
type ImageReply = Sender<Result<Vec<u8>, String>>;

impl Actor {
    /// Answers an intensity image request for `[t0, t1]` on `scale` (a
    /// frontend `IntensityScaleId`). The view is the one the 震度 mode
    /// showed of that window (the cache), else read as a map request reads
    /// it, but on the image's own thread and superseding no map request.
    /// The input is built here when the view is cached, else on that thread
    /// once it is read; rasterising runs there too ([`run_off_engine`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_intensity_report(
        &mut self,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
        scale: String,
        t0: Epoch,
        t1: Epoch,
        reply: ImageReply,
    ) {
        let Some(scale) = IntensityScale::from_id(&scale) else {
            let _ = reply.send(Err(format!("未知的震度分級：{scale}")));
            return;
        };
        let plan = match plan_intensity(
            &self.store,
            &self.stations,
            t0,
            t1,
            self.intensity.responses_revision(),
        ) {
            Ok(plan) => plan,
            Err(err) => {
                let _ = reply.send(Err(err));
                return;
            }
        };
        let context = IntensityContext {
            scale,
            tz_offset_secs,
            version,
            event: self.intensity_event(tz_offset_secs, t0, t1),
        };
        let source = match self.intensity.cached(plan.key) {
            Some(view) => match intensity_input(&view, &context) {
                Ok(input) => ViewSource::Ready(Box::new(input)),
                Err(err) => {
                    let _ = reply.send(Err(err));
                    return;
                }
            },
            None => ViewSource::Read {
                reader: self.intensity.detached(),
                key: plan.key,
                window: (plan.t0, plan.t1),
                inputs: plan.inputs(&self.store, &self.stations),
                stations: plan.stations_of(&self.stations),
                context: Box::new(context),
            },
        };
        let job = IntensityImageJob {
            source,
            theme,
            data_dir: self.cfg.data_dir.clone(),
            reply,
        };
        run_off_engine("qn-intensity-report", move || job.run());
    }

    /// The current event for the image, when it is located and its origin
    /// time falls in `[t0 - EVENT_LEAD_S, t1]`, so another quake's origin is
    /// never printed over this window's shaking: its origin, place and
    /// headline magnitude.
    fn intensity_event(
        &self,
        tz_offset_secs: i32,
        t0: Epoch,
        t1: Epoch,
    ) -> Option<IntensityEventInput> {
        let view = self.session.view();
        let origin = view.origin.as_ref()?;
        let (Some(time), Some(lat), Some(lon), Some(depth_km)) =
            (origin.time, origin.lat, origin.lon, origin.depth_km)
        else {
            return None;
        };
        if ![time, lat, lon, depth_km].iter().all(|v| v.is_finite()) {
            return None;
        }
        if !(t0 - EVENT_LEAD_S..=t1).contains(&time) {
            return None;
        }
        let magnitude = view
            .magnitudes
            .iter()
            .find(|m| m.preferred && m.value.is_some_and(f64::is_finite))
            .map(|m| MagnitudeInput {
                label: m.mag_type.clone(),
                value: m.value.unwrap_or(f64::NAN),
                uncertainty: m.uncertainty.filter(|v| v.is_finite()),
                stations: (m.n_used > 0).then_some(m.n_used),
                preferred: true,
                lower_bound: m.lower_bound,
                inaccurate: !m.warnings.is_empty(),
            });
        Some(IntensityEventInput {
            origin_time_str: format_epoch_tz(time, tz_offset_secs),
            lat,
            lon,
            depth_km,
            depth_fixed: origin.depth_fixed,
            depth_source: origin.depth_source,
            place_override: self
                .session
                .reference()
                .map(|r| r.place.clone())
                .filter(|s| !s.trim().is_empty()),
            magnitude,
        })
    }
}

/// How long before the window an event's origin may be and still be the
/// window's event: the window may open on the S waves or later.
const EVENT_LEAD_S: f64 = 600.0;

/// What the image's input takes beside the view.
struct IntensityContext {
    scale: IntensityScale,
    tz_offset_secs: i32,
    version: String,
    event: Option<IntensityEventInput>,
}

/// The reading of `scale` in `scales`, when the station has one.
fn reading_on(scales: &StationScales, scale: IntensityScale) -> Option<ScaleReadingInput> {
    let reading: &ScaleReading = match scale {
        IntensityScale::Cwa => &scales.cwa,
        IntensityScale::CwaOld => &scales.cwa_old,
        IntensityScale::Jma => &scales.jma,
        IntensityScale::Lpgm => &scales.lpgm,
        IntensityScale::Mmi => &scales.mmi,
        IntensityScale::Csis => scales.csis.as_ref()?,
    };
    Some(ScaleReadingInput {
        value: reading.value,
        class: reading.class.clone(),
        level: reading.level,
    })
}

/// The image's input from `view`: every station read on the context's
/// scale with a place. An error when no station was read
/// ([`NOTHING_MEASURED`]), or none has a reading on that scale.
fn intensity_input(
    view: &IntensityMapView,
    context: &IntensityContext,
) -> Result<IntensityReportInput, String> {
    if view.measured == 0 {
        return Err(NOTHING_MEASURED.into());
    }
    let stations: Vec<IntensityStationInput> = view
        .stations
        .iter()
        .filter(|s| s.status == IntensityStatus::Ok && s.lat.is_finite() && s.lon.is_finite())
        .filter_map(|s| {
            let scales = s.scales.as_ref()?;
            Some(IntensityStationInput {
                code: s.station.clone(),
                name: s.name.clone(),
                lat: s.lat,
                lon: s.lon,
                reading: reading_on(scales, context.scale)?,
                pga_gal: match context.scale {
                    IntensityScale::CwaOld => scales.pga_axis_gal,
                    _ => scales.pga_gal,
                },
                pgv_cm_s: scales.pgv_cm_s,
            })
        })
        .collect();
    if stations.is_empty() {
        return Err(format!(
            "這個時間窗內沒有測站有{}的讀數，無法產生震度分布圖",
            context.scale.name()
        ));
    }
    Ok(IntensityReportInput {
        scale: context.scale,
        window_str: format_window_tz(view.t0, view.t1, context.tz_offset_secs),
        stations,
        measured: view.measured,
        total: view.total,
        event: context.event.clone(),
        app_version: context.version.clone(),
    })
}

/// `2026-12-13 17:38:50 – 17:41:50 (UTC+8)` in whole seconds, as the 震度
/// mode's caption prints the window; the end's date too when it differs.
fn format_window_tz(t0: Epoch, t1: Epoch, tz_offset_secs: i32) -> String {
    let at = |t: Epoch| {
        if !t.is_finite() {
            return None;
        }
        let offset = chrono::FixedOffset::east_opt(tz_offset_secs)?;
        chrono::DateTime::from_timestamp(t.floor() as i64, 0).map(|d| d.with_timezone(&offset))
    };
    match (at(t0), at(t1)) {
        (Some(a), Some(b)) => {
            let end = if a.date_naive() == b.date_naive() {
                b.format("%H:%M:%S").to_string()
            } else {
                b.format("%Y-%m-%d %H:%M:%S").to_string()
            };
            format!(
                "{} – {end} ({})",
                a.format("%Y-%m-%d %H:%M:%S"),
                format_tz_label(tz_offset_secs)
            )
        }
        _ => "—".into(),
    }
}

/// Where the image's view comes from.
enum ViewSource {
    /// The cached view, its input built on the actor.
    Ready(Box<IntensityReportInput>),
    /// Read on the image's thread first.
    Read {
        reader: DetachedRead,
        key: IntensityKey,
        window: (Epoch, Epoch),
        inputs: Vec<StationInput>,
        stations: Vec<Station>,
        context: Box<IntensityContext>,
    },
}

/// An intensity image waiting to be read, rasterised and sent.
struct IntensityImageJob {
    source: ViewSource,
    theme: qn_report::Theme,
    data_dir: Option<PathBuf>,
    reply: ImageReply,
}

impl IntensityImageJob {
    fn run(self) {
        let input = match self.source {
            ViewSource::Ready(input) => Ok(*input),
            ViewSource::Read {
                reader,
                key,
                window,
                inputs,
                stations,
                context,
            } => {
                let view = reader.run(key, window, &inputs, &stations);
                intensity_input(&view, &context)
            }
        };
        let png = input
            .and_then(|input| render_intensity_png(&input, self.theme, self.data_dir.as_deref()));
        let _ = self.reply.send(png);
    }
}

/// The PNG of `input`, with the report fonts found from `data_dir`. Slow:
/// callers run it off the engine thread.
fn render_intensity_png(
    input: &IntensityReportInput,
    theme: qn_report::Theme,
    data_dir: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let fonts = crate::assets::load_report_fonts(data_dir)?;
    qn_report::render_intensity_report(input, theme, &fonts)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use crossbeam_channel::{Receiver, bounded, unbounded};
    use qn_core::{MagType, Magnitude, Nslc, Origin};

    use super::*;
    use crate::intensity_map::{
        INVALID_WINDOW, IntensityRunner, ReadStation, StationIntensity, read_station,
    };
    use crate::service::{EngineConfig, EngineEvent, ManualClock, Msg};

    const NOW: Epoch = 1_800_000_000.0;
    const WAIT: Duration = Duration::from_secs(120);

    fn actor() -> (Actor, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _jobs_rx) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let mut actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(NOW)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        // The response stores the process installs are shared with the
        // tests running beside this one, which write them: a revision
        // that never moves keeps the readings' cache keys this test's own.
        actor.intensity = IntensityRunner::default().with_revision(|| 0);
        (actor, rx)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("qn-intensity-report-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// A JMA strong-motion CSV (pre-calibrated gal) of `site`: 60 s at
    /// 100 Hz from 2026-12-18 12:00:00 JST, a 1 Hz sine of `amp` gal on NS.
    fn write_jma(dir: &Path, site: &str, lat: f64, lon: f64, amp: f64) {
        let mut doc = format!(
            "SITE CODE= {site}\n LAT.=   {lat:.4}\n LON.=  {lon:.4}\n \
             SAMPLING RATE= 100Hz\n UNIT  = gal(cm/s/s)\nINITIAL TIME = 2026 12 18 12 00 00\nNS,EW,UD\n"
        );
        for i in 0..6000 {
            let ns = amp * (2.0 * PI * f64::from(i) / 100.0).sin();
            doc.push_str(&format!("{ns:.5},0.0,0.0\n"));
        }
        std::fs::write(dir.join(format!("{site}.csv")), doc).expect("write csv");
    }

    /// Three records in Taiwan: 120 gal (CWA 5弱 on its PGV), 40 gal (4)
    /// and 3 gal (2), loaded into the store; their window.
    fn loaded(actor: &mut Actor, name: &str) -> (PathBuf, Epoch, Epoch) {
        let dir = temp_dir(name);
        write_jma(&dir, "HUAL", 23.98, 121.60, 120.0);
        write_jma(&dir, "NANT", 23.90, 120.95, 40.0);
        write_jma(&dir, "TAIP", 25.04, 121.51, 3.0);
        actor.load_mseed(vec![dir.clone()], false);
        let (t0, t1) = actor
            .store
            .buffer_span(&Nslc::new("JP", "HUAL", "", "HNZ"))
            .expect("HUAL is held");
        (dir, t0, t1)
    }

    /// A reader that counts its calls and reads as the app does.
    fn counting(calls: Arc<AtomicUsize>) -> ReadStation {
        Arc::new(move |input: &StationInput, stations: &[Station]| {
            calls.fetch_add(1, Ordering::SeqCst);
            read_station(input, stations)
        })
    }

    fn render(
        actor: &mut Actor,
        theme: qn_report::Theme,
        scale: &str,
        (t0, t1): (Epoch, Epoch),
    ) -> Result<Vec<u8>, String> {
        let (reply, rx) = bounded(1);
        actor.on_msg(Msg::RenderIntensityReport {
            theme,
            tz_offset_secs: 8 * 3600,
            version: "26w51a".into(),
            scale: scale.into(),
            t0,
            t1,
            reply,
        });
        rx.recv_timeout(WAIT).expect("the image is answered")
    }

    fn map(actor: &mut Actor, t0: Epoch, t1: Epoch) -> IntensityMapView {
        let (reply, answer) = bounded(1);
        actor.intensity_map(t0, t1, reply);
        answer
            .recv_timeout(WAIT)
            .expect("an answer")
            .expect("a map")
    }

    fn is_png_1920x1080(png: &[u8]) -> bool {
        png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
            && u32::from_be_bytes([png[16], png[17], png[18], png[19]]) == qn_report::WIDTH
            && u32::from_be_bytes([png[20], png[21], png[22], png[23]]) == qn_report::HEIGHT
    }

    /// Before the 震度 mode reads a window the image reads it itself, and
    /// caches it: the map then answers from the cache. A window the mode
    /// has read is drawn from its view, reading nothing again; both give
    /// the same image.
    #[test]
    fn the_image_draws_the_mode_s_view_or_reads_it_once() {
        let (mut actor, _events) = actor();
        let calls = Arc::new(AtomicUsize::new(0));
        actor.intensity =
            IntensityRunner::with_reader(counting(Arc::clone(&calls))).with_revision(|| 0);
        let (dir, t0, t1) = loaded(&mut actor, "cache");

        let read = render(&mut actor, qn_report::Theme::Dark, "cwa", (t0, t1)).expect("a PNG");
        assert!(is_png_1920x1080(&read));
        assert_eq!(calls.load(Ordering::SeqCst), 3, "the image read the window");
        let view = map(&mut actor, t0, t1);
        assert!(view.cached, "the map answers from the image's reading");
        assert_eq!((view.measured, view.total), (3, 3));
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        let again = render(&mut actor, qn_report::Theme::Dark, "cwa", (t0, t1)).expect("a PNG");
        assert_eq!(calls.load(Ordering::SeqCst), 3, "nothing read again");
        assert!(again == read, "the cached view draws the same image");

        if let Some(dir) = std::env::var_os("QN_REPORT_DUMP_DIR").map(PathBuf::from) {
            std::fs::write(dir.join("engine_intensity_cwa_dark.png"), &read).expect("dump");
        }
        actor.intensity.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every scale renders; the current event, when located, is drawn with
    /// its headline magnitude.
    #[test]
    fn every_scale_renders_with_the_current_event() {
        let (mut actor, _events) = actor();
        let (dir, t0, t1) = loaded(&mut actor, "scales");
        let mut origin = Origin {
            velocity_model: "Taiwan H14 1-D".into(),
            ..Origin::default()
        };
        origin.hypo.time = t0 + 2.0;
        origin.hypo.lat = 23.95;
        origin.hypo.lon = 121.62;
        origin.hypo.depth_km = 12.3;
        actor.session.set_origin(origin, Vec::new(), false);
        actor.session.set_magnitudes(vec![Magnitude {
            mag_type: MagType::ML,
            value: 5.4,
            uncertainty: 0.1,
            station_magnitudes: Vec::new(),
        }]);
        let event = actor
            .intensity_event(8 * 3600, t0, t1)
            .expect("the event is located");
        // An origin after the window, or long before it, is not this
        // window's event.
        assert!(
            actor
                .intensity_event(8 * 3600, t0 - 60.0, t0 + 1.0)
                .is_none()
        );
        assert!(
            actor
                .intensity_event(8 * 3600, t0 + 2.0 + EVENT_LEAD_S + 1.0, t1 + 3600.0)
                .is_none()
        );
        assert_eq!(
            (event.lat, event.lon, event.depth_km),
            (23.95, 121.62, 12.3)
        );
        let magnitude = event.magnitude.as_ref().expect("the headline");
        assert_eq!((magnitude.label.as_str(), magnitude.value), ("ML", 5.4));

        let view = map(&mut actor, t0, t1);
        for scale in IntensityScale::ALL {
            let context = IntensityContext {
                scale,
                tz_offset_secs: 8 * 3600,
                version: "26w51a".into(),
                event: Some(event.clone()),
            };
            let input = intensity_input(&view, &context).expect("an input");
            assert_eq!(input.stations.len(), 3, "{scale:?}");
            for theme in [qn_report::Theme::Dark, qn_report::Theme::Light] {
                let png = render(&mut actor, theme, scale.id(), (t0, t1))
                    .unwrap_or_else(|e| panic!("{scale:?}: {e}"));
                assert!(is_png_1920x1080(&png));
                if let Some(dir) = std::env::var_os("QN_REPORT_DUMP_DIR").map(PathBuf::from) {
                    let shade = match theme {
                        qn_report::Theme::Dark => "dark",
                        qn_report::Theme::Light => "light",
                    };
                    let name = format!("engine_intensity_{}_event_{shade}.png", scale.id());
                    std::fs::write(dir.join(name), &png).expect("dump");
                }
            }
        }
        actor.intensity.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An unknown scale, a refused window, nothing in the store, or nothing
    /// read: errors, no image.
    #[test]
    fn the_image_needs_a_known_scale_and_a_measured_station() {
        let (mut actor, _events) = actor();
        let window = (NOW - 60.0, NOW);
        assert_eq!(
            render(&mut actor, qn_report::Theme::Dark, "shindo", window),
            Err("未知的震度分級：shindo".to_string())
        );
        assert_eq!(
            render(&mut actor, qn_report::Theme::Dark, "cwa", (NOW, NOW - 1.0)),
            Err(INVALID_WINDOW.to_string())
        );
        assert_eq!(
            render(&mut actor, qn_report::Theme::Dark, "cwa", window),
            Err(NOTHING_MEASURED.to_string()),
            "an empty store"
        );

        // Data, but no station read (no response anywhere).
        let unread: ReadStation =
            Arc::new(
                |input: &StationInput, stations: &[Station]| StationIntensity {
                    status: IntensityStatus::NoResponse,
                    scales: None,
                    ..read_station(input, stations)
                },
            );
        actor.intensity = IntensityRunner::with_reader(unread);
        let (dir, t0, t1) = loaded(&mut actor, "unread");
        assert_eq!(
            render(&mut actor, qn_report::Theme::Light, "jma", (t0, t1)),
            Err(NOTHING_MEASURED.to_string())
        );
        actor.intensity.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The input takes the chosen scale's reading of the stations read, and
    /// errors when none has one (CSIS needs a fast enough rate).
    #[test]
    fn the_input_takes_the_scale_s_reading() {
        let reading = |value: f64, class: &str, level: u8| ScaleReading {
            value,
            class: class.into(),
            level,
        };
        let scales = StationScales {
            cwa: reading(4.7, "5-", 5),
            cwa_old: reading(4.7, "5", 5),
            jma: reading(4.6, "5-", 5),
            lpgm: reading(12.0, "1", 1),
            mmi: reading(6.8, "VII", 7),
            csis: None,
            pga_gal: 120.0,
            pga_axis_gal: 96.0,
            pgv_cm_s: 19.1,
        };
        let station = |code: &str, status, scales: Option<StationScales>| StationIntensity {
            station: code.into(),
            name: format!("{code} site"),
            lat: 23.98,
            lon: 121.6,
            instrument: format!("{code}..HN"),
            status,
            start: 0.0,
            end: 60.0,
            triaxial: true,
            scales,
        };
        let view = IntensityMapView {
            id: 7,
            t0: NOW,
            t1: NOW + 180.0,
            total: 2,
            measured: 1,
            cached: false,
            stations: vec![
                station("TW.HUAL", IntensityStatus::Ok, Some(scales)),
                station("TW.NONE", IntensityStatus::NoResponse, None),
            ],
        };
        let context = |scale| IntensityContext {
            scale,
            tz_offset_secs: 8 * 3600,
            version: "26w51a".into(),
            event: None,
        };
        let input = intensity_input(&view, &context(IntensityScale::Mmi)).expect("an input");
        assert_eq!(input.stations.len(), 1);
        let s = &input.stations[0];
        assert_eq!(
            (s.code.as_str(), s.name.as_str()),
            ("TW.HUAL", "TW.HUAL site")
        );
        assert_eq!((s.reading.class.as_str(), s.reading.level), ("VII", 7));
        assert_eq!((s.pga_gal, s.pgv_cm_s), (120.0, 19.1));
        // The old scale's image prints the single-axis PGA it was read from.
        let old = intensity_input(&view, &context(IntensityScale::CwaOld)).expect("an input");
        let s = &old.stations[0];
        assert_eq!((s.reading.class.as_str(), s.pga_gal), ("5", 96.0));
        assert_eq!((input.measured, input.total), (1, 2));
        assert_eq!(input.window_str, "2027-01-15 16:00:00 – 16:03:00 (UTC+8)");
        assert_eq!(
            intensity_input(&view, &context(IntensityScale::Cwa))
                .expect("an input")
                .stations[0]
                .reading
                .class,
            "5-"
        );
        assert_eq!(
            intensity_input(&view, &context(IntensityScale::Csis)).map(|_| ()),
            Err("這個時間窗內沒有測站有中國 CSIS 烈度的讀數，無法產生震度分布圖".to_string())
        );
    }

    #[test]
    fn windows_read_like_the_caption() {
        assert_eq!(
            format_window_tz(NOW + 0.9, NOW + 120.2, 0),
            "2027-01-15 08:00:00 – 08:02:00 (UTC)"
        );
        // Across midnight the end keeps its date.
        let late = NOW + 16.0 * 3600.0 - 30.0;
        assert_eq!(
            format_window_tz(late, late + 60.0, 0),
            "2027-01-15 23:59:30 – 2027-01-16 00:00:30 (UTC)"
        );
        assert_eq!(format_window_tz(f64::NAN, NOW, 0), "—");
    }
}
