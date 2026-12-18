//! Comprehensive single-channel / three-component ground-motion and
//! multi-country seismic intensity analysis backed by the response epochs in
//! the settings store (`response_epochs` in `quakeneko.db`).

use qn_core::{Epoch, Nslc, ResponseUnits, Station, StationId};
use qn_dsp::{
    DEFAULT_PRE_FILT, DEFAULT_WATER_LEVEL_DB, GroundMotion, GroundMotionAnalysis,
    MIN_DECONV_DURATION_S, RespEpoch, analyze_ground_motion, clamp_pre_filt, remove_response_epoch,
};
use serde::{Deserialize, Serialize};

use crate::responses::{ResponseEpochSpan, ResponseLookup, lookup_response_hit};
use crate::store::ChannelStore;

/// GDMS `calibrate.py` pre-calibrated MiniSEED scale (`10,000 counts = 1 gal`).
pub const GDMS_COUNTS_PER_GAL: f64 = 10_000.0;

/// Calibration mode selected in the Channel Analysis window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationMode {
    /// Use the local response epochs (the settings store) matching the waveform timestamp,
    /// falling back to FDSN-fetched PAZ metadata if available.
    #[default]
    Auto,
    /// Pre-calibrated GDMS MiniSEED (`counts / 10000 = gal`).
    Gdms,
}

/// Calibration / response metadata reported per component (`NS`, `EW`, `UD`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ComponentCalibrationInfo {
    /// Axis slot (`"NS"`, `"EW"`, `"UD"`).
    pub axis: String,
    /// Full SEED channel (`"NET.STA.LOC.CHA"`), or empty if axis not present.
    pub nslc: String,
    /// `"matched"` | `"fdsn_paz"` | `"gdms"` | `"out_of_range"` | `"missing"` | `"error"` | `"absent"`.
    pub status: String,
    pub calibrated: bool,
    pub source_file: String,
    pub format: String,
    pub input_units: String,
    pub sensitivity: Option<f64>,
    pub stage_count: usize,
    pub epoch_start: Option<f64>,
    pub epoch_end: Option<f64>,
    pub pre_filt: [f64; 4],
    pub water_level_db: f64,
    pub available_epochs: Vec<ResponseEpochSpan>,
    pub note: String,
    /// The epoch applied is a temporary one: kept until QuakeNeko quits,
    /// never written to the response library.
    pub temporary_response: bool,
}

/// Full report returned to the Analysis window.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChannelAnalysisReport {
    pub requested_nslc: String,
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub band: String,
    pub station_name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub start_epoch: f64,
    pub end_epoch: f64,
    pub calibration_mode: CalibrationMode,
    /// True only if every present component was properly deconvolved or GDMS-calibrated.
    pub calibrated: bool,
    pub warnings: Vec<String>,
    pub components: Vec<ComponentCalibrationInfo>,
    /// Present only when `calibrated == true`; omitted when responses are missing
    /// or out of range so uncalibrated counts are never force-computed as intensities.
    pub analysis: Option<GroundMotionAnalysis>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Ns,
    Ew,
    Ud,
}

fn axis_of_channel(cha: &str) -> Option<Axis> {
    match cha.chars().last()?.to_ascii_uppercase() {
        'N' | '1' => Some(Axis::Ns),
        'E' | '2' => Some(Axis::Ew),
        'Z' => Some(Axis::Ud),
        _ => None,
    }
}

fn band_of(cha: &str) -> &str {
    if cha.len() >= 2 {
        &cha[..cha.len() - 1]
    } else {
        cha
    }
}

/// Extracts a continuous waveform vector over `[t0, t1]` from `store` for `nslc`,
/// filling small internal gaps via linear interpolation and returning `(start, fs, samples)`.
pub(crate) fn extract_continuous(
    store: &ChannelStore,
    nslc: &Nslc,
    t0: Option<Epoch>,
    t1: Option<Epoch>,
) -> Option<(Epoch, f64, Vec<f64>)> {
    let (buf_t0, buf_t1) = store.buffer_span(nslc)?;
    let (win_t0, win_t1) = match (t0, t1) {
        (Some(a), Some(b)) if b > a => (a.max(buf_t0), b.min(buf_t1)),
        _ => {
            // Default to latest 600 s so huge live buffers stay crisp.
            let max_span = 600.0;
            let a = if buf_t1 - buf_t0 > max_span {
                buf_t1 - max_span
            } else {
                buf_t0
            };
            (a, buf_t1)
        }
    };
    if win_t1 <= win_t0 {
        return None;
    }
    let traces = store.extract(nslc, win_t0, win_t1);
    if traces.is_empty() {
        return None;
    }
    // Use the dominant sample rate among extracted segments.
    let fs = traces
        .iter()
        .max_by_key(|tr| tr.data.len())
        .map(|tr| tr.rate)
        .filter(|&r| r.is_finite() && r > 0.0)?;
    let start = traces.first()?.start;
    let end = traces
        .iter()
        .map(|tr| tr.end_exclusive())
        .fold(start, f64::max);
    let n = ((end - start) * fs).round().max(0.0) as usize;
    if n < 8 {
        return None;
    }
    let mut out = vec![f64::NAN; n];
    for tr in &traces {
        if (tr.rate - fs).abs() > 0.05 * fs {
            continue;
        }
        let offset = ((tr.start - start) * fs).round() as isize;
        for (i, &s) in tr.data.iter().enumerate() {
            let idx = offset + i as isize;
            if idx >= 0 && (idx as usize) < n && s.is_finite() {
                out[idx as usize] = s as f64;
            }
        }
    }
    // Trim leading / trailing NaNs.
    let first_valid = out.iter().position(|v| v.is_finite())?;
    let last_valid = out.iter().rposition(|v| v.is_finite())?;
    if last_valid <= first_valid + 7 {
        return None;
    }
    let mut trimmed = out[first_valid..=last_valid].to_vec();
    // Linearly interpolate internal gaps (NaN runs).
    let mut i = 0;
    while i < trimmed.len() {
        if trimmed[i].is_finite() {
            i += 1;
            continue;
        }
        let g0 = i;
        while i < trimmed.len() && !trimmed[i].is_finite() {
            i += 1;
        }
        let left = trimmed[g0 - 1];
        let right = trimmed[i];
        let span = (i - g0 + 1) as f64;
        for (offset, slot) in trimmed[g0..i].iter_mut().enumerate() {
            let frac = (offset + 1) as f64 / span;
            *slot = left * (1.0 - frac) + right * frac;
        }
    }
    let adj_start = start + first_valid as f64 / fs;
    Some((adj_start, fs, trimmed))
}

fn precalibrated_acc_sensitivity(stations: &[Station], nslc: &Nslc) -> Option<f64> {
    let sid = StationId::new(&nslc.net, &nslc.sta);
    let st = stations.iter().find(|s| s.id == sid)?;
    let ch = st
        .channels
        .iter()
        .find(|c| c.loc == nslc.loc && c.cha == nslc.cha)?;
    let paz = ch.paz.as_ref()?;
    if paz.zeros.is_empty()
        && paz.poles.is_empty()
        && paz.input_units == ResponseUnits::Acceleration
        && paz.sensitivity.is_finite()
        && paz.sensitivity > 0.0
    {
        Some(paz.sensitivity)
    } else {
        None
    }
}

fn fdsn_paz_for(stations: &[Station], nslc: &Nslc) -> Option<RespEpoch> {
    let sid = StationId::new(&nslc.net, &nslc.sta);
    let st = stations.iter().find(|s| s.id == sid)?;
    let ch = st
        .channels
        .iter()
        .find(|c| c.loc == nslc.loc && c.cha == nslc.cha)?;
    let paz = ch.paz.as_ref()?;
    Some(RespEpoch::from_paz(nslc, paz, "FDSN StationXML"))
}

fn calibrate_component(
    axis: &str,
    nslc: &Nslc,
    raw: &[f64],
    fs: f64,
    t_mid: f64,
    mode: CalibrationMode,
    stations: &[Station],
) -> (Vec<f64>, ComponentCalibrationInfo) {
    let eff_pre = clamp_pre_filt(DEFAULT_PRE_FILT, fs);
    match mode {
        CalibrationMode::Gdms => (
            raw.iter().map(|&v| v / GDMS_COUNTS_PER_GAL).collect(),
            ComponentCalibrationInfo {
                axis: axis.into(),
                nslc: nslc.to_string(),
                status: "gdms".into(),
                calibrated: true,
                source_file: "GDMS Pre-calibrated".into(),
                format: "GDMS 1e4 counts/gal".into(),
                input_units: "CM/S**2".into(),
                sensitivity: Some(GDMS_COUNTS_PER_GAL),
                stage_count: 1,
                epoch_start: None,
                epoch_end: None,
                pre_filt: eff_pre,
                water_level_db: DEFAULT_WATER_LEVEL_DB,
                available_epochs: Vec::new(),
                note: "Pre-calibrated GDMS counts (÷ 10,000 -> gal)".into(),
                temporary_response: false,
            },
        ),
        CalibrationMode::Auto => {
            if let Some(sens_mps2) = precalibrated_acc_sensitivity(stations, nslc) {
                let scale = 100.0 / sens_mps2;
                return (
                    raw.iter().map(|&v| v * scale).collect(),
                    ComponentCalibrationInfo {
                        axis: axis.into(),
                        nslc: nslc.to_string(),
                        status: "matched".into(),
                        calibrated: true,
                        source_file: "Waveform File Header".into(),
                        format: "Pre-calibrated (gal)".into(),
                        input_units: "CM/S**2".into(),
                        sensitivity: Some(sens_mps2 / 100.0),
                        stage_count: 1,
                        epoch_start: None,
                        epoch_end: None,
                        pre_filt: eff_pre,
                        water_level_db: DEFAULT_WATER_LEVEL_DB,
                        available_epochs: Vec::new(),
                        note: "Pre-calibrated acceleration in gal (no deconvolution needed)".into(),
                        temporary_response: false,
                    },
                );
            }
            let dur = raw.len() as f64 / fs;
            let hit = lookup_response_hit(nslc, t_mid);
            let temporary_response = hit.temporary;
            let (epoch, is_fdsn, out_of_range_spans) = match hit.lookup {
                ResponseLookup::Matched(ep) => (Some(ep), false, Vec::new()),
                ResponseLookup::OutOfRange(spans) => {
                    if let Some(ep) = fdsn_paz_for(stations, nslc) {
                        (Some(ep), true, spans)
                    } else {
                        (None, false, spans)
                    }
                }
                ResponseLookup::NotFound => {
                    if let Some(ep) = fdsn_paz_for(stations, nslc) {
                        (Some(ep), true, Vec::new())
                    } else {
                        (None, false, Vec::new())
                    }
                }
            };

            if let Some(ep) = epoch {
                if dur < MIN_DECONV_DURATION_S {
                    return (
                        raw.to_vec(),
                        ComponentCalibrationInfo {
                            axis: axis.into(),
                            nslc: nslc.to_string(),
                            status: "error".into(),
                            calibrated: false,
                            source_file: ep.source_file.clone(),
                            format: ep.format.clone(),
                            input_units: ep.input_units().to_string(),
                            sensitivity: Some(ep.overall_sensitivity()),
                            stage_count: ep.stages.len(),
                            epoch_start: ep.start.is_finite().then_some(ep.start),
                            epoch_end: ep.end,
                            pre_filt: eff_pre,
                            water_level_db: DEFAULT_WATER_LEVEL_DB,
                            available_epochs: out_of_range_spans,
                            note: format!(
                                "Trace shorter than {MIN_DECONV_DURATION_S:.0} s ({dur:.1} s)"
                            ),
                            temporary_response,
                        },
                    );
                }
                match remove_response_epoch(
                    raw,
                    fs,
                    &ep,
                    GroundMotion::Acceleration,
                    eff_pre,
                    DEFAULT_WATER_LEVEL_DB,
                ) {
                    Ok(acc_mps2) => {
                        let acc_gal: Vec<f64> = acc_mps2.into_iter().map(|v| v * 100.0).collect();
                        (
                            acc_gal,
                            ComponentCalibrationInfo {
                                axis: axis.into(),
                                nslc: nslc.to_string(),
                                status: if is_fdsn { "fdsn_paz" } else { "matched" }.into(),
                                calibrated: true,
                                source_file: ep.source_file.clone(),
                                format: ep.format.clone(),
                                input_units: ep.input_units().to_string(),
                                sensitivity: Some(ep.overall_sensitivity()),
                                stage_count: ep.stages.len(),
                                epoch_start: ep.start.is_finite().then_some(ep.start),
                                epoch_end: ep.end,
                                pre_filt: eff_pre,
                                water_level_db: DEFAULT_WATER_LEVEL_DB,
                                available_epochs: out_of_range_spans,
                                note: String::new(),
                                temporary_response,
                            },
                        )
                    }
                    Err(err) => (
                        raw.to_vec(),
                        ComponentCalibrationInfo {
                            axis: axis.into(),
                            nslc: nslc.to_string(),
                            status: "error".into(),
                            calibrated: false,
                            source_file: ep.source_file.clone(),
                            format: ep.format.clone(),
                            input_units: ep.input_units().to_string(),
                            sensitivity: Some(ep.overall_sensitivity()),
                            stage_count: ep.stages.len(),
                            epoch_start: ep.start.is_finite().then_some(ep.start),
                            epoch_end: ep.end,
                            pre_filt: eff_pre,
                            water_level_db: DEFAULT_WATER_LEVEL_DB,
                            available_epochs: out_of_range_spans,
                            note: err.to_string(),
                            temporary_response,
                        },
                    ),
                }
            } else if !out_of_range_spans.is_empty() {
                (
                    raw.to_vec(),
                    ComponentCalibrationInfo {
                        axis: axis.into(),
                        nslc: nslc.to_string(),
                        status: "out_of_range".into(),
                        calibrated: false,
                        source_file: out_of_range_spans[0].source_file.clone(),
                        format: out_of_range_spans[0].format.clone(),
                        input_units: String::new(),
                        sensitivity: None,
                        stage_count: 0,
                        epoch_start: None,
                        epoch_end: None,
                        pre_filt: eff_pre,
                        water_level_db: DEFAULT_WATER_LEVEL_DB,
                        available_epochs: out_of_range_spans,
                        note: "Response file found, but none covers this waveform timestamp".into(),
                        temporary_response: false,
                    },
                )
            } else {
                (
                    raw.to_vec(),
                    ComponentCalibrationInfo {
                        axis: axis.into(),
                        nslc: nslc.to_string(),
                        status: "missing".into(),
                        calibrated: false,
                        source_file: String::new(),
                        format: String::new(),
                        input_units: String::new(),
                        sensitivity: None,
                        stage_count: 0,
                        epoch_start: None,
                        epoch_end: None,
                        pre_filt: eff_pre,
                        water_level_db: DEFAULT_WATER_LEVEL_DB,
                        available_epochs: Vec::new(),
                        note: "No matching response found in SQLite store or FDSN".into(),
                        temporary_response: false,
                    },
                )
            }
        }
    }
}

/// One component cut from the store: its channel, then `(start, fs, samples)`.
pub(crate) type ExtractedComponent = (Nslc, (Epoch, f64, Vec<f64>));

/// Up to three components aligned on their common overlap and calibrated to
/// gal, as both the Channel Analysis window and the intensity map read them.
pub(crate) struct CalibratedMotion {
    pub fs: f64,
    /// Start of the common overlap.
    pub start: Epoch,
    /// Samples per axis from `start`.
    pub samples: usize,
    /// N, E and Z are all present.
    pub triaxial: bool,
    /// `[NS, EW, UD]` in gal, zeros for an absent axis; counts for a
    /// component that could not be calibrated.
    pub gal: [Vec<f64>; 3],
    /// `NS`, `EW`, `UD`, in that order.
    pub components: Vec<ComponentCalibrationInfo>,
    /// Every present component was deconvolved or is pre-calibrated.
    pub calibrated: bool,
}

/// Aligns the present components of `raws` (`[NS, EW, UD]`) on their common
/// overlap at the first present component's sample rate (a component at
/// another rate is left out), then calibrates each to gal. Fails when none
/// is present or they do not overlap; `label` names the instrument then.
pub(crate) fn calibrate_motion(
    raws: [Option<&ExtractedComponent>; 3],
    stations: &[Station],
    mode: CalibrationMode,
    label: &str,
) -> Result<CalibratedMotion, String> {
    let present: Vec<&ExtractedComponent> = raws.iter().copied().flatten().collect();
    let Some(first) = present.first() else {
        return Err(format!("No buffered waveform data for {label}"));
    };
    let fs = first.1.1;
    let common_start = present
        .iter()
        .map(|(_, (s, _, _))| *s)
        .fold(f64::NEG_INFINITY, f64::max);
    let common_end = present
        .iter()
        .map(|(_, (s, r, v))| *s + v.len() as f64 / *r)
        .fold(f64::INFINITY, f64::min);
    if common_end <= common_start + 1.0 / fs {
        return Err(format!("Components of {label} do not overlap in time"));
    }
    let common_n = ((common_end - common_start) * fs).floor().max(8.0) as usize;
    let slice_aligned = |item: Option<&ExtractedComponent>| -> Option<(Nslc, Vec<f64>)> {
        let (ch, (s, r, v)) = item?;
        if (r - fs).abs() > 0.05 * fs {
            return None;
        }
        let off = ((common_start - s) * fs).round().max(0.0) as usize;
        if off + common_n > v.len() {
            let take = v.len().saturating_sub(off);
            let mut buf = vec![0.0; common_n];
            buf[..take].copy_from_slice(&v[off..off + take]);
            return Some((ch.clone(), buf));
        }
        Some((ch.clone(), v[off..off + common_n].to_vec()))
    };
    let [raw_ns, raw_ew, raw_ud] = raws;
    let aligned_ns = slice_aligned(raw_ns);
    let aligned_ew = slice_aligned(raw_ew);
    let aligned_ud = slice_aligned(raw_ud);

    let triaxial = aligned_ns.is_some() && aligned_ew.is_some() && aligned_ud.is_some();
    let t_mid = 0.5 * (common_start + common_end);

    let absent = |axis: &str| ComponentCalibrationInfo {
        axis: axis.into(),
        nslc: String::new(),
        status: "absent".into(),
        calibrated: true,
        source_file: String::new(),
        format: String::new(),
        input_units: String::new(),
        sensitivity: None,
        stage_count: 0,
        epoch_start: None,
        epoch_end: None,
        pre_filt: clamp_pre_filt(DEFAULT_PRE_FILT, fs),
        water_level_db: DEFAULT_WATER_LEVEL_DB,
        available_epochs: Vec::new(),
        note: String::new(),
        temporary_response: false,
    };

    let (ns_gal, info_ns) = match aligned_ns {
        Some((ch, v)) => calibrate_component("NS", &ch, &v, fs, t_mid, mode, stations),
        None => (vec![0.0; common_n], absent("NS")),
    };
    let (ew_gal, info_ew) = match aligned_ew {
        Some((ch, v)) => calibrate_component("EW", &ch, &v, fs, t_mid, mode, stations),
        None => (vec![0.0; common_n], absent("EW")),
    };
    let (ud_gal, info_ud) = match aligned_ud {
        Some((ch, v)) => calibrate_component("UD", &ch, &v, fs, t_mid, mode, stations),
        None => (vec![0.0; common_n], absent("UD")),
    };

    let components = vec![info_ns, info_ew, info_ud];
    let present_comps: Vec<&ComponentCalibrationInfo> =
        components.iter().filter(|c| c.status != "absent").collect();
    let calibrated = !present_comps.is_empty() && present_comps.iter().all(|c| c.calibrated);
    Ok(CalibratedMotion {
        fs,
        start: common_start,
        samples: common_n,
        triaxial,
        gal: [ns_gal, ew_gal, ud_gal],
        components,
        calibrated,
    })
}

/// A station's name and place: its metadata, else the offline global
/// catalogue. A name equal to the station code is no name.
pub(crate) struct StationPlace {
    pub name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

pub(crate) fn station_place(stations: &[Station], sid: &StationId) -> StationPlace {
    let meta = stations.iter().find(|s| &s.id == sid);
    let global = qn_net::lookup_global_station(sid);
    let name = meta
        .map(|s| s.name.clone())
        .filter(|s| !s.is_empty() && s != &sid.sta)
        .or_else(|| {
            global
                .as_ref()
                .map(|g| g.name.clone())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default();
    let (lat, lon) = match meta {
        Some(s) if s.lat.is_finite() && s.lon.is_finite() => (Some(s.lat), Some(s.lon)),
        _ => match global {
            Some(g) if g.lat.is_finite() && g.lon.is_finite() => (Some(g.lat), Some(g.lon)),
            _ => (None, None),
        },
    };
    StationPlace { name, lat, lon }
}

/// Whether `nslc` can be calibrated to acceleration at `t_mid`, by the same
/// sources [`calibrate_component`] tries in [`CalibrationMode::Auto`]: a
/// pre-calibrated acceleration header, a response epoch in force, or FDSN
/// poles and zeros.
pub(crate) fn has_calibration(stations: &[Station], nslc: &Nslc, t_mid: Epoch) -> bool {
    precalibrated_acc_sensitivity(stations, nslc).is_some()
        || matches!(
            lookup_response_hit(nslc, t_mid).lookup,
            ResponseLookup::Matched(_)
        )
        || fdsn_paz_for(stations, nslc).is_some()
}

/// Runs the full ground-motion + multi-country seismic intensity analysis on `nslc`
/// (and automatically joins its sibling N/E/Z components in `store` when present).
pub fn analyze_channel_from_store(
    store: &ChannelStore,
    stations: &[Station],
    nslc: &Nslc,
    t0: Option<Epoch>,
    t1: Option<Epoch>,
    mode: CalibrationMode,
) -> Result<ChannelAnalysisReport, String> {
    let band = band_of(&nslc.cha).to_string();

    // Find sibling channels in the same (net, sta, loc, band) currently buffered in `store`.
    let mut slot_ns = None;
    let mut slot_ew = None;
    let mut slot_ud = None;

    let mut candidates: Vec<Nslc> = store
        .buffered_channels()
        .into_iter()
        .filter(|c| {
            c.net.eq_ignore_ascii_case(&nslc.net)
                && c.sta.eq_ignore_ascii_case(&nslc.sta)
                && c.loc == nslc.loc
                && band_of(&c.cha).eq_ignore_ascii_case(&band)
        })
        .collect();
    if !candidates.contains(nslc) {
        candidates.push(nslc.clone());
    }
    for c in candidates {
        match axis_of_channel(&c.cha) {
            Some(Axis::Ns) if slot_ns.is_none() => slot_ns = Some(c),
            Some(Axis::Ew) if slot_ew.is_none() => slot_ew = Some(c),
            Some(Axis::Ud) if slot_ud.is_none() => slot_ud = Some(c),
            _ => {}
        }
    }
    if slot_ns.is_none() && slot_ew.is_none() && slot_ud.is_none() {
        slot_ud = Some(nslc.clone());
    }

    let raw_ns = slot_ns
        .as_ref()
        .and_then(|c| extract_continuous(store, c, t0, t1).map(|d| (c.clone(), d)));
    let raw_ew = slot_ew
        .as_ref()
        .and_then(|c| extract_continuous(store, c, t0, t1).map(|d| (c.clone(), d)));
    let raw_ud = slot_ud
        .as_ref()
        .and_then(|c| extract_continuous(store, c, t0, t1).map(|d| (c.clone(), d)));

    let present = [raw_ns.as_ref(), raw_ew.as_ref(), raw_ud.as_ref()];
    if present.iter().all(Option::is_none) {
        return Err(format!("No buffered waveform data for {nslc}"));
    }
    let label = format!("{}.{}.{}.{}", nslc.net, nslc.sta, nslc.loc, band);
    let motion = calibrate_motion(present, stations, mode, &label)?;
    let (fs, common_start, common_n) = (motion.fs, motion.start, motion.samples);

    let mut warnings = Vec::new();
    if !motion.triaxial {
        warnings.push(
            "Single-component or partial-component analysis (3-component vector requires N/E/Z)"
                .into(),
        );
    }
    let present_comps: Vec<&ComponentCalibrationInfo> = motion
        .components
        .iter()
        .filter(|c| c.status != "absent")
        .collect();
    let calibrated = motion.calibrated;
    if !calibrated && mode == CalibrationMode::Auto {
        let out_of_range = present_comps.iter().any(|c| c.status == "out_of_range");
        if out_of_range {
            warnings.push(
                "Response exists for this channel, but none covers the waveform timestamp".into(),
            );
        } else {
            warnings.push(
                "No instrument response matched; import response files to run analysis".into(),
            );
        }
    }

    let analysis = if calibrated {
        let [ns_gal, ew_gal, ud_gal] = &motion.gal;
        Some(analyze_ground_motion(
            ns_gal,
            ew_gal,
            ud_gal,
            fs,
            motion.triaxial,
        ))
    } else {
        None
    };
    let components = motion.components;

    let place = station_place(stations, &StationId::new(&nslc.net, &nslc.sta));
    let (station_name, lat, lon) = (place.name, place.lat, place.lon);

    Ok(ChannelAnalysisReport {
        requested_nslc: nslc.to_string(),
        net: nslc.net.clone(),
        sta: nslc.sta.clone(),
        loc: nslc.loc.clone(),
        band,
        station_name,
        lat,
        lon,
        start_epoch: common_start,
        end_epoch: common_start + common_n as f64 / fs,
        calibration_mode: mode,
        calibrated,
        warnings,
        components,
        analysis,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;

    use super::*;
    use crate::responses::{
        INSTALL_TEST_LOCK, ResponseOrigin, ResponseStore, install_responses,
        install_temporary_responses, parse_stationxml_responses,
    };

    /// One `QZ.TEMP..HHZ` epoch from 2020 on with sensitivity `value`.
    fn epoch_xml(value: f64) -> String {
        format!(
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="QZ"><Station code="TEMP">
    <Channel code="HHZ" locationCode="" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>{value}</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S**2</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
        )
    }

    /// A temporary epoch calibrates before a saved one of the same channel,
    /// and the component says it was a temporary one; without it the saved
    /// one calibrates again.
    #[test]
    fn a_temporary_response_calibrates_first_and_is_marked() {
        let _guard = INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let saved = ResponseStore::open_in_memory().unwrap();
        let temporary = ResponseStore::open_temporary().unwrap();
        install_responses(saved.clone());
        install_temporary_responses(temporary.clone());
        let parsed = |value, label| parse_stationxml_responses(&epoch_xml(value), label).unwrap();
        saved
            .insert_epochs(parsed(1000.0, "saved.xml"), ResponseOrigin::User)
            .unwrap();
        temporary
            .insert_epochs(parsed(2000.0, "temp.xml"), ResponseOrigin::User)
            .unwrap();

        let nslc = Nslc::new("QZ", "TEMP", "", "HHZ");
        let fs = 100.0;
        let raw: Vec<f64> = (0..6000).map(|i| (f64::from(i) * 0.05).sin()).collect();
        let t_mid = 1_700_000_000.0;
        let calibrate =
            || calibrate_component("UD", &nslc, &raw, fs, t_mid, CalibrationMode::Auto, &[]).1;

        let info = calibrate();
        assert!(info.temporary_response, "{info:?}");
        assert_eq!(info.source_file, "temp.xml");
        assert_eq!(info.sensitivity, Some(2000.0));

        temporary.clear().unwrap();
        let info = calibrate();
        assert!(!info.temporary_response, "{info:?}");
        assert_eq!(info.source_file, "saved.xml");
        assert_eq!(info.sensitivity, Some(1000.0));
    }
}
