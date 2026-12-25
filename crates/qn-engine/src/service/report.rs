//! The event report image.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crossbeam_channel::{Sender, bounded};
use qn_core::Nslc;
use qn_pipeline::realtime::{AutoEvent, ReportKind, RevisionRecord};

use super::Actor;

/// The reply to a report request.
type ReportReply = Sender<Result<Vec<u8>, String>>;

impl Actor {
    /// Answers a report request. The input is read here, on the actor, from
    /// the event, the stations and the store as they are now; loading the
    /// fonts, rasterising the PNG and the reply run on a thread of their
    /// own, so ticks, frames and SeedLink go on meanwhile.
    pub(super) fn render_report(
        &self,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
        reply: ReportReply,
    ) {
        match self.report_input(tz_offset_secs, version) {
            Ok(input) => ReportJob {
                input,
                theme,
                data_dir: self.cfg.data_dir.clone(),
                reply,
            }
            .spawn(),
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        }
    }

    /// The report's input for the current event: an error when it has no
    /// complete location.
    pub(super) fn report_input(
        &self,
        tz_offset_secs: i32,
        version: String,
    ) -> Result<qn_report::LocationReportInput, String> {
        let view = self.session.view();
        let origin = view
            .origin
            .as_ref()
            .ok_or_else(|| "目前事件尚未定位，無法產生定位報告圖片".to_string())?;

        let cur_ws = view.events.iter().find(|e| e.id == view.current_id);
        let (source_label, source_note) = classify_report_source(cur_ws, &view.picks);
        let revision_label = if origin.unreliable {
            Some("參考解".to_string())
        } else if cur_ws.is_some_and(|e| e.origin_stale) {
            Some("待更新".to_string())
        } else {
            source_note
        };

        let event = ReportEvent {
            origin,
            picks: &view.picks,
            magnitudes: &view.magnitudes,
            cmt: view.cmt.as_ref(),
            predicted: &self.session.frame_overlay().arrivals,
            place: self.reference_place(),
        };
        let badges = ReportBadges {
            source_label,
            revision_label,
            stamp: None,
        };
        self.build_report_input(&event, badges, tz_offset_secs, version)
    }

    /// The place the current event's catalogue entry names.
    pub(super) fn reference_place(&self) -> Option<String> {
        self.session
            .reference()
            .map(|r| r.place.clone())
            .filter(|s| !s.trim().is_empty())
    }

    /// The report's input for the automatic event `auto` at its issued
    /// report `report` (an index into [`AutoEvent::revisions`]): badged
    /// `自動定位` and by the report's kind (`第 N 報`, N its place among the
    /// event's reports; `最終報`; `已撤銷`, stamped). The hypocentre and the
    /// magnitudes are the report's snapshot ([`RevisionRecord`]); what it
    /// does not keep (the arrivals, picks and CMT) is the event's. Reads
    /// the stations and the store, never the desk's session.
    pub(super) fn auto_report_input(
        &self,
        auto: &AutoEvent,
        report: usize,
        tz_offset_secs: i32,
        version: String,
    ) -> Result<qn_report::LocationReportInput, String> {
        let record = auto.revisions.get(report).ok_or_else(|| {
            format!(
                "自動事件 {} 沒有第 {} 筆報告（共 {} 筆）",
                auto.id,
                report + 1,
                auto.revisions.len()
            )
        })?;
        let event = event_at_report(&auto.event, record);
        let view = crate::event::detached_view(&event);
        let origin = view
            .origin
            .as_ref()
            .ok_or_else(|| format!("自動事件 {} 尚未定位，無法產生定位報告圖片", auto.id))?;
        let report_event = ReportEvent {
            origin,
            picks: &view.picks,
            magnitudes: &view.magnitudes,
            cmt: view.cmt.as_ref(),
            predicted: &[],
            place: None,
        };
        let badges = auto_report_badges(record.kind, report + 1);
        self.build_report_input(&report_event, badges, tz_offset_secs, version)
    }

    /// The report's input for `event`, badged `badges`: an error when its
    /// location is incomplete. The stations are the engine's, the strips
    /// from the store round the origin.
    fn build_report_input(
        &self,
        event: &ReportEvent<'_>,
        badges: ReportBadges,
        tz_offset_secs: i32,
        version: String,
    ) -> Result<qn_report::LocationReportInput, String> {
        let origin = event.origin;
        let (Some(origin_t), Some(lat), Some(lon), Some(depth_km)) =
            (origin.time, origin.lat, origin.lon, origin.depth_km)
        else {
            return Err("定位參數不完整，無法產生報告圖片".into());
        };

        let finite_mags: Vec<_> = event
            .magnitudes
            .iter()
            .filter(|m| m.value.is_some_and(f64::is_finite))
            .collect();
        let preferred_idx = preferred_magnitude(&finite_mags);
        let pref = preferred_idx.map(|i| finite_mags[i]);

        let magnitudes: Vec<qn_report::MagnitudeInput> =
            chip_magnitudes(finite_mags.len(), preferred_idx)
                .into_iter()
                .map(|idx| magnitude_input(finite_mags[idx], preferred_idx == Some(idx)))
                .collect();

        let cmt = event.cmt.and_then(|c| {
            let mw = c.mw?;
            Some(qn_report::CmtInput {
                mw,
                variance_reduction: c.vr.unwrap_or(0.0) * 100.0,
                double_couple: c.dc * 100.0,
                depth_km: c.depth_km,
                stations: c.n_sta,
                moment_tensor: c.mt,
                np1: qn_report::FocalPlaneInput {
                    strike_deg: c.plane1.strike,
                    dip_deg: c.plane1.dip,
                    rake_deg: c.plane1.rake,
                },
                np2: qn_report::FocalPlaneInput {
                    strike_deg: c.plane2.strike,
                    dip_deg: c.plane2.dip,
                    rake_deg: c.plane2.rake,
                },
            })
        });

        // Station code -> its used residual of largest magnitude (signed),
        // and whether any of its arrivals was used.
        let mut sta_res: HashMap<&str, Option<f64>> = HashMap::new();
        for arr in &origin.arrivals {
            if !arr.used {
                continue;
            }
            let entry = sta_res.entry(station_code(&arr.nslc)).or_insert(None);
            if let Some(r) = arr.residual.filter(|v| v.is_finite())
                && entry.is_none_or(|worst| r.abs() > worst.abs())
            {
                *entry = Some(r);
            }
        }

        let mut seen_sta: HashSet<&str> = HashSet::new();
        let mut stations: Vec<qn_report::StationPinInput> = Vec::new();
        for st in &self.stations {
            if !(st.lat.is_finite() && st.lon.is_finite() && seen_sta.insert(&st.id.sta)) {
                continue;
            }
            let (used, residual_s) = match sta_res.get(&*st.id.sta) {
                Some(&worst) => (true, worst),
                None => (false, None),
            };
            stations.push(qn_report::StationPinInput {
                code: st.id.sta.clone(),
                lat: st.lat,
                lon: st.lon,
                used,
                residual_s,
            });
        }

        // The arrivals table, used and rejected, by epicentral distance.
        let picks = event.picks;
        let mut arrivals: Vec<qn_report::ArrivalRowInput> = origin
            .arrivals
            .iter()
            .map(|a| {
                let sta_code = station_code(&a.nslc);
                let phase = a.phase.clone().unwrap_or_else(|| "P".into());
                let pick_time = picks
                    .iter()
                    .find(|p| p.nslc == a.nslc && p.phase == phase)
                    .or_else(|| {
                        picks
                            .iter()
                            .find(|p| station_code(&p.nslc) == sta_code && p.phase == phase)
                    })
                    .map(|p| p.time);
                let time_str = pick_time
                    .map(|t| format_hms_tz(t, tz_offset_secs))
                    .unwrap_or_else(|| "—".into());
                qn_report::ArrivalRowInput {
                    station: sta_code.to_string(),
                    phase,
                    time_str,
                    distance_km: a.distance_km.unwrap_or(0.0),
                    azimuth_deg: a.azimuth.unwrap_or(0.0),
                    residual_s: a.residual.filter(|v| v.is_finite()),
                    weight: a.weight.unwrap_or(0.0),
                    used: a.used,
                }
            })
            .collect();
        arrivals.sort_by(|a, b| {
            a.distance_km
                .total_cmp(&b.distance_km)
                .then_with(|| a.phase.cmp(&b.phase))
        });

        let waveforms = self.build_report_waveforms(origin_t, &arrivals, picks, event.predicted);
        let model_scope = qn_velocity::Catalog::bundled()
            .find(&origin.velocity_model)
            .map(|m| m.scope.to_string())
            .unwrap_or_default();

        let input = qn_report::LocationReportInput {
            source_label: badges.source_label,
            revision_label: badges.revision_label,
            stamp: badges.stamp,
            place_override: event.place.clone(),
            origin_time_str: format_epoch_tz(origin_t, tz_offset_secs),
            lat,
            lon,
            depth_km,
            depth_fixed: origin.depth_fixed,
            depth_source: origin.depth_source,
            rms_s: origin.rms.unwrap_or(0.0),
            erh_km: origin.erh_km.filter(|v| v.is_finite()),
            // A held depth has no error (the locator reports 0).
            erz_km: origin
                .erz_km
                .filter(|v| v.is_finite() && !origin.depth_fixed),
            gap_deg: origin.gap_deg.unwrap_or(0.0),
            dmin_km: origin.dmin_km.unwrap_or(0.0),
            p_phases: origin.n_p,
            s_phases: origin.n_s,
            used_stations: origin.n_stations,
            quality: origin.quality.clone(),
            quality_fit: origin.quality_fit.clone(),
            quality_geometry: origin.quality_geometry.clone(),
            model_name: origin.velocity_model.clone(),
            model_scope,
            preferred_mag_label: pref.map(|m| m.mag_type.clone()),
            preferred_mag_value: pref.and_then(|m| m.value),
            preferred_mag_err: pref.and_then(|m| m.uncertainty.filter(|v| v.is_finite())),
            preferred_mag_stations: pref.map(|m| m.n_used),
            preferred_mag_lower_bound: pref.is_some_and(|m| m.lower_bound),
            preferred_mag_inaccurate: pref.is_some_and(|m| !m.warnings.is_empty()),
            magnitudes,
            cmt,
            stations,
            arrivals,
            waveforms,
            app_version: version,
        };
        Ok(input)
    }

    /// Vertical strips of the nearest stations with a used arrival (up to
    /// four), on one window from 6 s before the origin: band-passed, each
    /// normalised by its peak (sent with its unit), with the picked and the
    /// theoretical (`predicted`, keyed `NET.STA`) P and S.
    fn build_report_waveforms(
        &self,
        origin_t: f64,
        arrivals: &[qn_report::ArrivalRowInput],
        picks: &[crate::PickItem],
        predicted: &[(String, crate::frame::ArrivalMark)],
    ) -> Vec<qn_report::WaveformStripInput> {
        let mut chosen_stations: Vec<(String, f64)> = Vec::new();
        for a in arrivals.iter().filter(|a| a.used) {
            if chosen_stations.iter().any(|(s, _)| s == &a.station) {
                continue;
            }
            chosen_stations.push((a.station.clone(), a.distance_km));
            if chosen_stations.len() >= 4 {
                break;
            }
        }
        if chosen_stations.is_empty() {
            return Vec::new();
        }

        // Determine shared relative time window covering P & S picks of the selected stations.
        let mut latest_rel = 22.0_f64;
        for (sta, _) in &chosen_stations {
            for p in picks {
                if station_code(&p.nslc) == sta {
                    let rel = p.time - origin_t;
                    if rel.is_finite() && (0.0..=180.0).contains(&rel) {
                        latest_rel = latest_rel.max(rel + 18.0);
                    }
                }
            }
        }
        let start_rel_s = -6.0_f64;
        let duration_s = (latest_rel - start_rel_s).clamp(36.0, 96.0);
        let t0 = origin_t + start_rel_s;
        let t1 = origin_t + start_rel_s + duration_s;

        // Candidate vertical NSLCs present in store.
        let mut out = Vec::new();
        for (sta, dist_km) in chosen_stations {
            let mut candidates: Vec<Nslc> = self
                .subscribed
                .iter()
                .filter(|n| n.sta == sta)
                .cloned()
                .collect();
            for p in picks {
                if let Some(nslc) = Nslc::parse(&p.nslc)
                    && nslc.sta == sta
                    && !candidates.contains(&nslc)
                {
                    candidates.push(nslc);
                }
            }
            // Prefer vertical components (BHZ > HHZ > HLZ > EHZ > any *Z > any).
            candidates.sort_by_key(|n| match n.cha.as_str() {
                "BHZ" => 0u8,
                "HHZ" => 1,
                "HLZ" => 2,
                "EHZ" => 3,
                "SHZ" => 4,
                c if c.ends_with('Z') => 5,
                _ => 6,
            });

            let Some((nslc, strip)) = candidates.into_iter().find_map(|n| {
                let buf = self.store.buffer(&n)?;
                let traces = buf.extract(t0, t1);
                let s = rasterize_report_trace(&traces, origin_t + start_rel_s, duration_s, 720)?;
                Some((n, s))
            }) else {
                continue;
            };

            let picked_rel = |phase: &str| {
                picks
                    .iter()
                    .find(|p| station_code(&p.nslc) == sta && p.phase == phase)
                    .map(|p| p.time - origin_t)
            };
            let (p_rel_s, s_rel_s) = (picked_rel("P"), picked_rel("S"));
            let station_id = format!("{}.{}", nslc.net, nslc.sta);
            let predicted_rel = |phase: &str| {
                predicted
                    .iter()
                    .find(|(id, m)| *id == station_id && m.phase == phase)
                    .map(|(_, m)| m.time - origin_t)
                    .filter(|t| t.is_finite())
            };

            out.push(qn_report::WaveformStripInput {
                station: sta,
                channel: nslc.cha,
                distance_km: dist_km,
                start_rel_s,
                duration_s,
                samples: strip.samples,
                p_rel_s,
                s_rel_s,
                p_pred_rel_s: predicted_rel("P"),
                s_pred_rel_s: predicted_rel("S"),
                peak_amplitude: Some(strip.peak).filter(|p| *p > 0.0),
                amplitude_unit: "counts".into(),
                bandpass_hz: strip.bandpass_hz,
            });
        }
        out
    }
}

/// The station code of a `NET.STA.LOC.CHA` text.
fn station_code(nslc: &str) -> &str {
    nslc.split('.').nth(1).unwrap_or(nslc)
}

/// A finite magnitude as a report image draws it.
pub(super) fn magnitude_input(
    m: &crate::event::MagnitudeView,
    preferred: bool,
) -> qn_report::MagnitudeInput {
    qn_report::MagnitudeInput {
        label: m.mag_type.clone(),
        value: m.value.unwrap_or(0.0),
        uncertainty: m.uncertainty.filter(|v| v.is_finite()),
        stations: (m.n_used > 0).then_some(m.n_used),
        preferred,
        lower_bound: m.lower_bound,
        inaccurate: !m.warnings.is_empty(),
    }
}

/// The event a report draws, in the desk view's terms: the desk's current
/// event, or an automatic event at one of its reports.
struct ReportEvent<'a> {
    origin: &'a crate::event::OriginView,
    picks: &'a [crate::PickItem],
    magnitudes: &'a [crate::event::MagnitudeView],
    cmt: Option<&'a crate::event::CmtView>,
    /// Theoretical arrivals of the location, keyed `NET.STA`.
    predicted: &'a [(String, crate::frame::ArrivalMark)],
    /// The place to print when the basemap names none.
    place: Option<String>,
}

/// What the report's badges say, and its state.
struct ReportBadges {
    source_label: String,
    revision_label: Option<String>,
    stamp: Option<qn_report::ReportStamp>,
}

/// The badges of an automatic event's issued report of `kind`, the
/// `ordinal`-th (from 1) of its reports: `第 1 報` for the first,
/// `第 N 報` for an update, `最終報` (stamped final) and `已撤銷` (stamped
/// withdrawn).
fn auto_report_badges(kind: ReportKind, ordinal: usize) -> ReportBadges {
    let (revision_label, stamp) = match kind {
        ReportKind::Initial => ("第 1 報".to_string(), None),
        ReportKind::Update => (format!("第 {ordinal} 報"), None),
        ReportKind::Final => ("最終報".to_string(), Some(qn_report::ReportStamp::Final)),
        ReportKind::Withdrawn => (
            "已撤銷".to_string(),
            Some(qn_report::ReportStamp::Withdrawn),
        ),
    };
    ReportBadges {
        source_label: "自動定位".into(),
        revision_label: Some(revision_label),
        stamp,
    }
}

/// `event` as its report `record` issued it: the snapshot's origin (with
/// the event's arrivals, which the snapshot drops) and magnitudes; the
/// event's own origin when the snapshot has none.
fn event_at_report(event: &qn_core::Event, record: &RevisionRecord) -> qn_core::Event {
    let mut at = event.clone();
    if let Some(snapshot) = &record.origin {
        let mut origin = snapshot.clone();
        if origin.arrivals.is_empty()
            && let Some(current) = &event.origin
        {
            origin.arrivals = current.arrivals.clone();
        }
        at.origin = Some(origin);
    }
    at.magnitudes = record.magnitudes.clone();
    at
}

/// A report input waiting to be rasterised and sent.
struct ReportJob {
    input: qn_report::LocationReportInput,
    theme: qn_report::Theme,
    data_dir: Option<PathBuf>,
    reply: ReportReply,
}

impl ReportJob {
    /// Runs on a new thread. Should no thread start, it runs here as before.
    fn spawn(self) {
        run_off_engine("qn-report", move || self.run());
    }

    fn run(self) {
        let png = render_report_png(&self.input, self.theme, self.data_dir.as_deref());
        let _ = self.reply.send(png);
    }
}

/// Runs `job` on a new thread named `name`, handed over once the thread
/// runs, so it is never lost: should no thread start, it runs here.
pub(super) fn run_off_engine<J: FnOnce() + Send + 'static>(name: &str, job: J) {
    let (tx, rx) = bounded::<J>(1);
    let started = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            if let Ok(job) = rx.recv() {
                job();
            }
        });
    let job = match started {
        Ok(_) => match tx.send(job) {
            Ok(()) => return,
            Err(err) => err.into_inner(),
        },
        Err(err) => {
            log::warn!("{name}: no thread for the image ({err}); rendering on the engine");
            job
        }
    };
    job();
}

/// The PNG of `input`, with the report fonts found from `data_dir`.
/// Rasterising takes a while: callers run it on a thread of their own
/// ([`ReportJob`]), never on the engine's.
pub(super) fn render_report_png(
    input: &qn_report::LocationReportInput,
    theme: qn_report::Theme,
    data_dir: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let fonts = crate::assets::load_report_fonts(data_dir)?;
    qn_report::render_location_report(input, theme, &fonts)
}

fn classify_report_source(
    cur_ws: Option<&crate::WorkspaceEvent>,
    picks: &[crate::PickItem],
) -> (String, Option<String>) {
    let has_auto = picks.iter().any(|p| p.source == "Automatic");
    let has_manual = picks.iter().any(|p| p.source == "Manual");
    let is_auto_event = cur_ws.is_some_and(|e| e.auto_id.is_some());
    // Note: `EventSession::add_auto` sets `edited = true` so auto-pick won't
    // overwrite an opened automatic event, while `dirty` stays `false` until
    // the user actually edits it.
    let modified = cur_ws.is_some_and(|e| e.dirty);

    // 1. 自動定位：全自動（背景即時監測自動偵測與定位，未經手動修改）
    if is_auto_event && !modified && !has_manual {
        return ("自動定位".into(), None);
    }
    // 2. 自動撿拾：手動選取時段 + 自動挑選器撿拾（不標註模型名稱）
    if has_auto && !has_manual {
        return ("自動撿拾".into(), None);
    }
    // 3. 手動撿拾：手動選取時段 + 手動撿拾（若由自動結果再微調則標註人工修正）
    let extra = if is_auto_event || has_auto {
        Some("人工修正".to_string())
    } else {
        None
    };
    ("手動撿拾".into(), extra)
}

pub(super) fn format_tz_label(tz_offset_secs: i32) -> String {
    if tz_offset_secs == 0 {
        return "UTC".into();
    }
    let sign = if tz_offset_secs >= 0 { '+' } else { '-' };
    let abs = tz_offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    if mins == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{mins:02}")
    }
}

fn epoch_to_offset_dt_cs(
    epoch_s: f64,
    tz_offset_secs: i32,
) -> Option<(chrono::DateTime<chrono::FixedOffset>, u32)> {
    if !epoch_s.is_finite() {
        return None;
    }
    let total_cs = (epoch_s * 100.0).round() as i64;
    let whole = total_cs.div_euclid(100);
    let cs = total_cs.rem_euclid(100) as u32;
    let utc = chrono::DateTime::from_timestamp(whole, cs * 10_000_000)?;
    let offset = chrono::FixedOffset::east_opt(tz_offset_secs)
        .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
    Some((utc.with_timezone(&offset), cs))
}

pub(super) fn format_epoch_tz(epoch_s: f64, tz_offset_secs: i32) -> String {
    use chrono::{Datelike, Timelike};
    match epoch_to_offset_dt_cs(epoch_s, tz_offset_secs) {
        Some((dt, cs)) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:02} ({})",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second(),
            cs,
            format_tz_label(tz_offset_secs)
        ),
        None => "—".into(),
    }
}

fn format_hms_tz(epoch_s: f64, tz_offset_secs: i32) -> String {
    use chrono::Timelike;
    match epoch_to_offset_dt_cs(epoch_s, tz_offset_secs) {
        Some((dt, cs)) => format!(
            "{:02}:{:02}:{:02}.{:02}",
            dt.hour(),
            dt.minute(),
            dt.second(),
            cs
        ),
        None => "—".into(),
    }
}

/// A strip's trace as the report draws it.
#[derive(Debug, PartialEq)]
struct RasterStrip {
    /// Per-bin extremes normalised by `peak`, in `[-1, 1]`.
    samples: Vec<f32>,
    /// The filtered trace's peak |value| (counts): what `±1` stands for.
    peak: f64,
    /// The band-pass applied, `[low, high]` Hz (`None`: demeaned only).
    bandpass_hz: Option<[f64; 2]>,
}

/// `traces` demeaned, band-passed 1–10 Hz (below 82 % of Nyquist) and
/// reduced to the signed extreme of each of `bins` bins over
/// `t0..t0 + duration_s`, normalised by the peak.
fn rasterize_report_trace(
    traces: &[qn_core::Trace],
    t0: f64,
    duration_s: f64,
    bins: usize,
) -> Option<RasterStrip> {
    if traces.is_empty() || !duration_s.is_finite() || duration_s <= 0.0 || bins < 4 {
        return None;
    }
    let mut best_mag = vec![0.0_f64; bins];
    let mut best_val = vec![0.0_f64; bins];
    let mut any_sample = false;
    let mut bandpass_hz = None;

    for tr in traces {
        if tr.data.is_empty() || !tr.rate.is_finite() || tr.rate <= 0.0 {
            continue;
        }
        let mut vals: Vec<f64> = tr.data.iter().map(|&v| f64::from(v)).collect();
        qn_dsp::demean(&mut vals);
        let nyq = tr.rate * 0.5;
        let band = (1.0, (10.0_f64).min(nyq * 0.82));
        if vals.len() >= 32
            && nyq > 4.0
            && let Ok(sos) = qn_dsp::butter(2, qn_dsp::Band::Bandpass(band.0, band.1), tr.rate)
            && qn_dsp::sosfiltfilt(&sos, &mut vals).is_ok()
        {
            bandpass_hz.get_or_insert([band.0, (band.1 * 10.0).round() / 10.0]);
        }
        let dt = 1.0 / tr.rate;
        let start = tr.start;
        for (i, &v) in vals.iter().enumerate() {
            if !v.is_finite() {
                continue;
            }
            let frac = ((start + i as f64 * dt) - t0) / duration_s;
            if !(0.0..=1.0).contains(&frac) {
                continue;
            }
            let idx = ((frac * (bins - 1) as f64).round() as usize).min(bins - 1);
            let mag = v.abs();
            if mag >= best_mag[idx] {
                best_mag[idx] = mag;
                best_val[idx] = v;
                any_sample = true;
            }
        }
    }

    if !any_sample {
        return None;
    }
    let peak = best_mag.iter().copied().fold(0.0_f64, f64::max);
    if !peak.is_finite() || peak <= 0.0 {
        return Some(RasterStrip {
            samples: vec![0.0_f32; bins],
            peak: 0.0,
            bandpass_hz,
        });
    }
    Some(RasterStrip {
        samples: best_val
            .into_iter()
            .map(|v| (v / peak).clamp(-1.0, 1.0) as f32)
            .collect(),
        peak,
        bandpass_hz,
    })
}

/// How many magnitude chips the report image draws (`qn_report`'s layout).
const REPORT_MAGNITUDE_CHIPS: usize = 6;

/// Which of `n` magnitudes get a chip, in order: the first
/// [`REPORT_MAGNITUDE_CHIPS`], the last others dropped so that `preferred`
/// is among them (eleven scales can be measured).
fn chip_magnitudes(n: usize, preferred: Option<usize>) -> Vec<usize> {
    let mut shown: Vec<usize> = (0..n).collect();
    while shown.len() > REPORT_MAGNITUDE_CHIPS {
        match shown.iter().rposition(|&i| Some(i) != preferred) {
            Some(at) => {
                shown.remove(at);
            }
            None => break,
        }
    }
    shown
}

/// Which of the finite magnitudes `mags` the report headlines: the row the
/// event view marks as its headline ([`crate::event::MagnitudeView::preferred`],
/// the one rule of `qn_pipeline::magnitude::headline_magnitude`).
fn preferred_magnitude(mags: &[&crate::event::MagnitudeView]) -> Option<usize> {
    mags.iter().position(|m| m.preferred)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    use crossbeam_channel::{bounded, unbounded};
    use qn_core::{Arrival, Epoch, MagType, Magnitude, Origin, Phase, Pick, Station, Trace};
    use qn_pipeline::realtime::EventStatus;
    use qn_report::ReportStamp;

    use crate::event::Reference;
    use crate::frame::ArrivalMark;
    use crate::service::{EngineConfig, ManualClock, Msg};

    /// 2026-12-13 09:39:06.87 UTC.
    fn origin_time() -> Epoch {
        qn_core::time::from_ymdhms(2026, 12, 13, 9, 39, 6.87)
    }

    /// An actor with no worker threads or sources, an hour after the event.
    fn actor() -> Actor {
        let (events, _) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(origin_time() + 3_600.0)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        )
    }

    /// The reply to one [`Msg::RenderReport`] (UTC+8, a fixed version).
    fn render(actor: &mut Actor, theme: qn_report::Theme) -> Result<Vec<u8>, String> {
        let (reply, rx) = bounded(1);
        actor.on_msg(Msg::RenderReport {
            theme,
            tz_offset_secs: 8 * 3600,
            version: "26w51a".into(),
            reply,
        });
        rx.recv_timeout(Duration::from_secs(120))
            .expect("the report is answered")
    }

    fn arrival(
        nslc: &Nslc,
        phase: Phase,
        distance_km: f64,
        azimuth: f64,
        residual: f64,
    ) -> Arrival {
        Arrival {
            nslc: nslc.clone(),
            phase: Some(phase),
            distance_km,
            azimuth,
            residual,
            weight: 0.9,
            used: true,
            ..Arrival::default()
        }
    }

    fn origin() -> Origin {
        let t = origin_time();
        let mut origin = Origin {
            rms: 0.21,
            erh_km: 0.8,
            erz_km: 1.4,
            gap_deg: 121.0,
            dmin_km: 35.1,
            quality: 'B',
            quality_fit: 'A',
            quality_geometry: 'B',
            n_stations: 3,
            n_p: 3,
            n_s: 1,
            velocity_model: "Taiwan H14 1-D".into(),
            ..Origin::default()
        };
        origin.hypo.time = t;
        origin.hypo.lat = 23.95;
        origin.hypo.lon = 121.62;
        origin.hypo.depth_km = 12.3;
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let yulb = Nslc::new("TW", "YULB", "", "BHZ");
        let sslb = Nslc::new("TW", "SSLB", "", "HHZ");
        origin.arrivals = vec![
            arrival(&nacb, Phase::P, 35.1, 4.0, -0.12),
            arrival(&nacb, Phase::S, 35.1, 4.0, -0.14),
            arrival(&yulb, Phase::P, 58.3, 208.0, -0.18),
            arrival(&sslb, Phase::P, 63.1, 263.0, 0.32),
            Arrival {
                used: false,
                ..arrival(&sslb, Phase::S, 63.1, 263.0, 2.5)
            },
        ];
        origin
    }

    /// A located catalogue event with picks, a magnitude, stations and
    /// waveforms in the store: every part of the report has something.
    fn located_actor() -> Actor {
        let mut actor = actor();
        let t = origin_time();
        let now = t + 3_600.0;
        actor.session.add_reference(Reference {
            catalog_id: "cwa2026121309".into(),
            time: t,
            lat: 23.9,
            lon: 121.6,
            depth_km: Some(10.0),
            magnitude: Some(4.3),
            mag_type: Some("ML".into()),
            place: "花蓮縣近海".into(),
        });
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let yulb = Nslc::new("TW", "YULB", "", "BHZ");
        let sslb = Nslc::new("TW", "SSLB", "", "HHZ");
        for (nslc, phase, dt) in [
            (&nacb, Phase::P, 6.3),
            (&nacb, Phase::S, 11.1),
            (&yulb, Phase::P, 9.5),
            (&sslb, Phase::P, 10.4),
        ] {
            actor.session.place(nslc.clone(), phase, t + dt);
        }
        let marks = vec![(
            "TW.NACB".to_string(),
            ArrivalMark {
                phase: "P".into(),
                time: t + 6.2,
            },
        )];
        actor.session.set_origin(origin(), marks, false);
        actor.session.set_magnitudes(vec![Magnitude {
            mag_type: MagType::ML,
            value: 4.2,
            uncertainty: 0.1,
            station_magnitudes: Vec::new(),
        }]);
        actor.stations = vec![
            Station::new("TW", "NACB", 24.17, 121.59, 100.0),
            Station::new("TW", "YULB", 23.39, 121.30, 250.0),
            Station::new("TW", "SSLB", 23.79, 120.95, 1_800.0),
            Station::new("TW", "NACB", 24.0, 121.0, 0.0),
            Station::new("TW", "TATO", f64::NAN, 121.0, 0.0),
        ];
        for (k, (nslc, rate)) in [(&nacb, 20.0), (&yulb, 20.0), (&sslb, 100.0)]
            .into_iter()
            .enumerate()
        {
            let t0 = t - 30.0;
            let n = (150.0 * rate) as usize;
            let data: Vec<f32> = (0..n)
                .map(|i| {
                    let x = i as f64 / rate;
                    let burst = if x > 36.0 + k as f64 { 40.0 } else { 1.0 };
                    (burst * (x * 7.3).sin() + 0.3 * (x * 1.9 + k as f64).cos()) as f32
                })
                .collect();
            actor
                .store
                .insert_live(Trace::new(nslc.clone(), t0, rate, data), now);
            actor.subscribed.push(nslc.clone());
        }
        actor
    }

    /// FNV-1a, 64 bits: a stable hash of the PNG bytes.
    fn fnv1a(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| {
            (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// The report headlines the row the view marks, whatever its type.
    #[test]
    fn the_report_headline_is_the_view_s() {
        use crate::event::MagnitudeView;
        let row = |t: &str, preferred: bool| MagnitudeView {
            mag_type: t.into(),
            value: Some(7.0),
            uncertainty: None,
            n_used: 3,
            stations: Vec::new(),
            lower_bound: false,
            out_of_region: false,
            deep_source: false,
            bound_reason: None,
            warnings: Vec::new(),
            preferred,
        };
        let pick = |rows: &[MagnitudeView]| {
            let refs: Vec<&MagnitudeView> = rows.iter().collect();
            preferred_magnitude(&refs).map(|i| rows[i].mag_type.clone())
        };
        assert_eq!(pick(&[]), None);
        assert_eq!(
            pick(&[row("ML", false), row("Mwp", true), row("Mj", false)]).as_deref(),
            Some("Mwp")
        );
        assert_eq!(pick(&[row("ML", false)]), None);
    }

    /// The headline of a rendered report is the event's (the view's
    /// preferred row): the Mwp of a large distant event without a local Mw,
    /// its Mww once there is one.
    #[test]
    fn the_report_takes_the_event_s_headline() {
        let mut actor = actor();
        actor.session.set_origin(origin(), Vec::new(), false);
        let counted = |mag_type: MagType, value: f64, n: usize| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: (0..n)
                .map(|i| qn_core::StationMagnitude {
                    station: qn_core::StationId::new("IU", &format!("S{i}")),
                    channel: "BHZ".into(),
                    mag_type,
                    value,
                    amplitude: f64::NAN,
                    period: None,
                    distance_km: 5_000.0,
                    used: true,
                })
                .collect(),
        };
        actor.session.set_magnitudes(vec![
            counted(MagType::Mj, 7.51, 20),
            counted(MagType::Mwp, 7.15, 30),
        ]);
        let view = actor.session.view();
        let finite: Vec<_> = view.magnitudes.iter().collect();
        let i = preferred_magnitude(&finite).expect("a headline");
        assert_eq!(finite[i].mag_type, "Mwp");
        // With Mww the report lists it, and headlines it.
        actor.session.set_magnitudes(vec![
            counted(MagType::Mj, 7.51, 20),
            counted(MagType::Mwp, 7.15, 30),
            counted(MagType::Mww, 7.32, 25),
        ]);
        let input = actor
            .report_input(8 * 3600, "26w51a".into())
            .expect("the input");
        let chips: Vec<(&str, bool, Option<usize>)> = input
            .magnitudes
            .iter()
            .map(|m| (m.label.as_str(), m.preferred, m.stations))
            .collect();
        assert_eq!(
            chips,
            [
                ("Mj", false, Some(20)),
                ("Mwp", false, Some(30)),
                ("Mww", true, Some(25))
            ]
        );
    }

    #[test]
    fn the_preferred_magnitude_always_gets_a_chip() {
        assert_eq!(chip_magnitudes(0, None), Vec::<usize>::new());
        assert_eq!(chip_magnitudes(3, Some(2)), vec![0, 1, 2]);
        assert_eq!(chip_magnitudes(8, None), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(chip_magnitudes(8, Some(1)), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(chip_magnitudes(9, Some(8)), vec![0, 1, 2, 3, 4, 8]);
        assert_eq!(chip_magnitudes(11, Some(6)), vec![0, 1, 2, 3, 4, 6]);
    }

    #[test]
    fn a_report_needs_a_complete_origin() {
        let mut actor = actor();
        assert_eq!(
            render(&mut actor, qn_report::Theme::Dark),
            Err("目前事件尚未定位，無法產生定位報告圖片".to_string())
        );
        let mut origin = origin();
        origin.hypo.depth_km = f64::NAN;
        actor.session.set_origin(origin, Vec::new(), false);
        assert_eq!(
            render(&mut actor, qn_report::Theme::Light),
            Err("定位參數不完整，無法產生報告圖片".to_string())
        );
    }

    /// The PNG of a fixed event: 1920×1080, and (on the platform it was
    /// recorded on) the exact bytes.
    #[test]
    fn the_report_png_of_a_fixed_event_is_pinned() {
        let mut actor = located_actor();
        for (theme, pinned) in [
            (qn_report::Theme::Dark, (434_745, 0xde05_c428_143f_e7f6)),
            (qn_report::Theme::Light, (330_575, 0xc528_4c2b_c0ef_3def)),
        ] {
            let png = render(&mut actor, theme).expect("a PNG");
            assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            let w = u32::from_be_bytes(png[16..20].try_into().expect("width"));
            let h = u32::from_be_bytes(png[20..24].try_into().expect("height"));
            assert_eq!((w, h), (1920, 1080));
            if theme == qn_report::Theme::Dark {
                // On any target: the thread's reply is the input's PNG.
                let input = actor
                    .report_input(8 * 3600, "26w51a".into())
                    .expect("the input");
                let inline = render_report_png(&input, theme, None).expect("an inline PNG");
                assert!(inline == png, "the reply is the input's PNG");
            }
            if let Ok(dir) = std::env::var("QN_REPORT_DUMP_DIR") {
                let path = std::path::Path::new(&dir).join(format!("engine_{theme:?}.png"));
                std::fs::write(path, &png).expect("dump the PNG");
            }
            // Rasterising and font hinting may round differently on other
            // targets, so the bytes are pinned where they were recorded.
            if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                assert_eq!((png.len(), fnv1a(&png)), pinned, "{theme:?}");
            }
        }
    }

    /// The input carries what the image draws: rejected arrivals marked,
    /// each station's worst residual, the grade's parts, the model's scope,
    /// and strips with their peak, unit, band and theoretical phases.
    #[test]
    fn the_report_input_carries_what_the_image_needs() {
        let actor = located_actor();
        let input = actor
            .report_input(8 * 3600, "26w51a".into())
            .expect("the input");

        let rejected: Vec<_> = input.arrivals.iter().filter(|a| !a.used).collect();
        assert_eq!(rejected.len(), 1);
        assert_eq!(
            (
                rejected[0].station.as_str(),
                rejected[0].phase.as_str(),
                rejected[0].residual_s
            ),
            ("SSLB", "S", Some(2.5))
        );
        assert_eq!(input.arrivals.len(), 5);

        let station = |code: &str| {
            input
                .stations
                .iter()
                .find(|s| s.code == code)
                .unwrap_or_else(|| panic!("{code}"))
        };
        assert_eq!(station("NACB").residual_s, Some(-0.14), "P −0.12, S −0.14");
        assert_eq!(
            station("SSLB").residual_s,
            Some(0.32),
            "the rejected S is left out"
        );
        assert!(station("YULB").used);

        assert_eq!(input.quality, "B");
        assert_eq!(
            (input.quality_fit.as_str(), input.quality_geometry.as_str()),
            ("A", "B")
        );
        assert_eq!(input.model_name, "Taiwan H14 1-D");
        assert_eq!(input.model_scope, "regional");

        let strip = |code: &str| {
            input
                .waveforms
                .iter()
                .find(|w| w.station == code)
                .unwrap_or_else(|| panic!("{code}"))
        };
        let nacb = strip("NACB");
        assert_eq!(nacb.amplitude_unit, "counts");
        assert!(nacb.peak_amplitude.is_some_and(|p| p > 1.0));
        assert_eq!(
            nacb.bandpass_hz,
            Some([1.0, 8.2]),
            "20 Hz: below 82 % of Nyquist"
        );
        assert_eq!(strip("SSLB").bandpass_hz, Some([1.0, 10.0]), "100 Hz");
        let p_pred = nacb.p_pred_rel_s.expect("the location's P at NACB");
        assert!((p_pred - 6.2).abs() < 1e-6, "{p_pred}");
        assert_eq!(nacb.s_pred_rel_s, None);
        assert!((nacb.p_rel_s.expect("picked P") - 6.3).abs() < 1e-6);
        assert!(nacb.samples.iter().all(|v| (-1.0..=1.0).contains(v)));
        assert!(
            nacb.samples.iter().any(|v| v.abs() == 1.0),
            "normalised by the peak"
        );
    }

    /// ML `value`, measured at no station.
    fn ml(value: f64) -> Magnitude {
        Magnitude {
            mag_type: MagType::ML,
            value,
            uncertainty: 0.1,
            station_magnitudes: Vec::new(),
        }
    }

    /// An automatic event at [`origin`] (12.3 km, ML 4.2) with the picks of
    /// [`located_actor`], whose issued reports are `kinds`: the `k`-th
    /// snapshot at `10 + 0.5 k` km with ML `4.0 + 0.1 k`, its arrivals
    /// dropped as the monitor drops them.
    fn auto_event(id: &str, kinds: &[ReportKind]) -> AutoEvent {
        let t = origin_time();
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let yulb = Nslc::new("TW", "YULB", "", "BHZ");
        let sslb = Nslc::new("TW", "SSLB", "", "HHZ");
        let event = qn_core::Event {
            id: id.into(),
            picks: vec![
                Pick::manual(nacb.clone(), Phase::P, t + 6.3),
                Pick::manual(nacb, Phase::S, t + 11.1),
                Pick::manual(yulb, Phase::P, t + 9.5),
                Pick::manual(sslb, Phase::P, t + 10.4),
            ],
            origin: Some(origin()),
            magnitudes: vec![ml(4.2)],
            ..qn_core::Event::default()
        };
        let status = |kind: ReportKind| match kind {
            ReportKind::Final => EventStatus::Final,
            ReportKind::Withdrawn => EventStatus::Withdrawn,
            ReportKind::Initial | ReportKind::Update => EventStatus::Open,
        };
        let revisions: Vec<RevisionRecord> = kinds
            .iter()
            .enumerate()
            .map(|(k, &kind)| {
                let mut snapshot = origin();
                snapshot.arrivals.clear();
                snapshot.hypo.depth_km = 10.0 + 0.5 * k as f64;
                RevisionRecord {
                    revision: k as u32 + 1,
                    status: status(kind),
                    kind,
                    reported_at: t + 30.0 * (k + 1) as f64,
                    origin: Some(snapshot),
                    magnitudes: vec![ml(4.0 + 0.1 * k as f64)],
                    n_picks: 4,
                }
            })
            .collect();
        AutoEvent {
            id: id.into(),
            status: kinds.last().map_or(EventStatus::Open, |&k| status(k)),
            revision: kinds.len() as u32,
            created_at: t + 30.0,
            updated_at: t + 30.0 * kinds.len() as f64,
            event,
            revisions,
        }
    }

    /// Each issued report of an automatic event is badged by its kind and
    /// place (第 1 報, 第 2 報, 最終報, 已撤銷) with its stamp, draws its
    /// snapshot's hypocentre and magnitudes with the event's arrivals and
    /// the store's strips, renders, and leaves the desk alone.
    #[test]
    fn an_automatic_event_s_reports_are_badged_by_kind() {
        let actor = located_actor();
        let desk = actor.session.view();
        let finalised = auto_event(
            "20261213093906",
            &[ReportKind::Initial, ReportKind::Update, ReportKind::Final],
        );
        let withdrawn = auto_event(
            "20261213093906-2",
            &[ReportKind::Initial, ReportKind::Withdrawn],
        );
        let input = |auto: &AutoEvent, report: usize| {
            actor
                .auto_report_input(auto, report, 8 * 3600, "26w51a".into())
                .expect("the input")
        };
        let badges = |auto: &AutoEvent| -> Vec<(String, Option<String>, Option<ReportStamp>)> {
            (0..auto.revisions.len())
                .map(|k| input(auto, k))
                .map(|i| (i.source_label, i.revision_label, i.stamp))
                .collect()
        };
        let badge = |label: &str, stamp| ("自動定位".to_string(), Some(label.to_string()), stamp);
        assert_eq!(
            badges(&finalised),
            [
                badge("第 1 報", None),
                badge("第 2 報", None),
                badge("最終報", Some(ReportStamp::Final)),
            ]
        );
        assert_eq!(
            badges(&withdrawn),
            [
                badge("第 1 報", None),
                badge("已撤銷", Some(ReportStamp::Withdrawn)),
            ]
        );

        // The snapshot's hypocentre and magnitudes; the event's arrivals,
        // and the strips round the origin from the store.
        let second = input(&finalised, 1);
        assert_eq!(second.depth_km, 10.5);
        assert_eq!(
            (
                second.preferred_mag_label.as_deref(),
                second.preferred_mag_value
            ),
            (Some("ML"), Some(4.1))
        );
        assert_eq!(second.arrivals.len(), 5);
        assert!(second.stations.iter().any(|s| s.code == "NACB" && s.used));
        assert!(second.waveforms.iter().any(|w| w.station == "NACB"));
        assert_eq!(second.place_override, None);
        // A snapshot without an origin falls back on the event's.
        let mut bare = finalised.clone();
        bare.revisions[1].origin = None;
        let fallback = input(&bare, 1);
        assert_eq!(fallback.depth_km, 12.3);
        assert_eq!(fallback.preferred_mag_value, Some(4.1));

        // No such report, or no location: an error.
        assert!(
            actor
                .auto_report_input(&withdrawn, 2, 0, String::new())
                .is_err()
        );
        let mut unlocated = withdrawn.clone();
        unlocated.event.origin = None;
        unlocated.revisions[0].origin = None;
        assert!(
            actor
                .auto_report_input(&unlocated, 0, 0, String::new())
                .is_err()
        );

        // Every report renders, at the desk report's size.
        let dump = std::env::var_os("QN_REPORT_DUMP_DIR").map(std::path::PathBuf::from);
        for (auto, report, theme, name) in [
            (&finalised, 0, qn_report::Theme::Dark, "engine_auto_1_dark"),
            (&finalised, 1, qn_report::Theme::Dark, "engine_auto_2_dark"),
            (
                &finalised,
                2,
                qn_report::Theme::Dark,
                "engine_auto_final_dark",
            ),
            (
                &withdrawn,
                1,
                qn_report::Theme::Dark,
                "engine_auto_withdrawn_dark",
            ),
            (
                &withdrawn,
                1,
                qn_report::Theme::Light,
                "engine_auto_withdrawn_light",
            ),
        ] {
            let png = render_report_png(&input(auto, report), theme, None).expect("a PNG");
            assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            let w = u32::from_be_bytes(png[16..20].try_into().expect("width"));
            let h = u32::from_be_bytes(png[20..24].try_into().expect("height"));
            assert_eq!((w, h), (qn_report::WIDTH, qn_report::HEIGHT), "{name}");
            if let Some(dir) = &dump {
                std::fs::write(dir.join(format!("{name}.png")), &png).expect("dump the PNG");
            }
        }
        assert_eq!(actor.session.view(), desk, "the desk is untouched");
    }

    #[test]
    fn report_time_formatters_never_panic_and_round_centiseconds() {
        let t = qn_core::time::from_ymdhms(2026, 12, 13, 9, 39, 6.867);
        assert_eq!(
            format_epoch_tz(t, 8 * 3600),
            "2026-12-13 17:39:06.87 (UTC+8)"
        );
        assert_eq!(format_hms_tz(t, 8 * 3600), "17:39:06.87");
        assert_eq!(format_epoch_tz(t, 0), "2026-12-13 09:39:06.87 (UTC)");
        // Rollover at .996 -> next whole second .00
        let rollover = qn_core::time::from_ymdhms(2026, 12, 13, 9, 39, 59.996);
        assert_eq!(format_hms_tz(rollover, 0), "09:40:00.00");
        assert_eq!(format_epoch_tz(f64::NAN, 0), "—");
    }

    #[test]
    fn report_source_distinguishes_auto_locate_auto_pick_and_manual_pick() {
        let pick = |source: &str, method: &str| crate::PickItem {
            id: "p1".into(),
            event_id: Some("e1".into()),
            nslc: "TW.NACB..BHZ".into(),
            phase: "P".into(),
            time: 0.0,
            uncertainty: None,
            weight: 0,
            polarity: "unknown".into(),
            source: source.into(),
            method: method.into(),
            probability: None,
        };
        let ws = |auto_id: Option<&str>, edited: bool| crate::WorkspaceEvent {
            id: "e1".into(),
            number: 1,
            time: Some(0.0),
            lat: Some(24.0),
            lon: Some(121.5),
            depth_km: Some(10.0),
            depth_fixed: false,
            depth_source: qn_core::DepthSource::Free,
            magnitude: None,
            quality: Some("A".into()),
            n_picks: 4,
            n_stations: 4,
            located: true,
            unreliable: false,
            origin_stale: false,
            dirty: false,
            edited,
            reference: None,
            auto_id: auto_id.map(str::to_string),
            path: None,
        };

        // 1. Opened automatic monitor event (add_auto sets edited=true, dirty=false) -> 自動定位
        let mut auto_ev = ws(Some("auto-1"), true);
        auto_ev.dirty = false;
        assert_eq!(
            classify_report_source(Some(&auto_ev), &[pick("Automatic", "auto")]),
            ("自動定位".into(), None)
        );

        // 2. Manual time window + automatic picks -> 自動撿拾, no model label
        let manual_ev = ws(None, false);
        assert_eq!(
            classify_report_source(
                Some(&manual_ev),
                &[pick("Automatic", "auto"), pick("Automatic", "auto")]
            ),
            ("自動撿拾".into(), None)
        );

        // 3. Manual time window + manual picks -> 手動撿拾
        assert_eq!(
            classify_report_source(Some(&manual_ev), &[pick("Manual", "manual")]),
            ("手動撿拾".into(), None)
        );

        // 4. Auto event with manual pick edits -> 手動撿拾 (人工修正)
        let mut edited_auto = ws(Some("auto-1"), true);
        edited_auto.dirty = true;
        assert_eq!(
            classify_report_source(
                Some(&edited_auto),
                &[pick("Automatic", "auto"), pick("Manual", "manual")]
            ),
            ("手動撿拾".into(), Some("人工修正".into()))
        );
    }
}
