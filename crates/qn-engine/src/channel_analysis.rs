//! Comprehensive single-channel / three-component ground-motion and
//! multi-country seismic intensity analysis backed by the response epochs in
//! the settings store (`response_epochs` in `quakeneko.db`).

use std::borrow::Cow;

use qn_core::{Epoch, Nslc, Paz, ResponseUnits, Station, StationId, Trace};
use qn_dsp::{
    DEFAULT_PRE_FILT, DEFAULT_WATER_LEVEL_DB, GroundMotion, GroundMotionAnalysis,
    MIN_DECONV_DURATION_S, RespEpoch, analyze_ground_motion, clamp_pre_filt, remove_response_epoch,
};
use serde::{Deserialize, Serialize};

use crate::responses::{ResponseEpochSpan, ResponseLookup, lookup_response_hit};
use crate::stations::{METADATA_SOURCE, add_metadata_spans};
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

/// The axes in slot order ([`axis_slot`]).
const AXES: [&str; 3] = ["NS", "EW", "UD"];

/// The axis slot of a component code: `N`/`1` → NS, `E`/`2` → EW, `Z` → UD.
pub(crate) fn axis_slot(cha: &str) -> Option<usize> {
    match cha.chars().last()?.to_ascii_uppercase() {
        'N' | '1' => Some(0),
        'E' | '2' => Some(1),
        'Z' => Some(2),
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

/// One channel's window cut from the store: its traces, which share the
/// store's samples, and the part of them [`ContinuousCut::samples`] makes
/// into one series. The series takes four times the bytes of its traces, so
/// it is made only where it is read.
pub(crate) struct ContinuousCut {
    traces: Vec<Trace>,
    /// The sample rate most of the samples have.
    fs: f64,
    /// Start of the first trace, where sample 0 is.
    start: Epoch,
    /// The first and the last finite sample.
    first: usize,
    last: usize,
}

impl ContinuousCut {
    /// Cuts `[t0, t1]` of `nslc` from `store`; without a window, the newest
    /// 600 s. `None` when the first and the last finite sample are fewer than
    /// 8 samples apart.
    pub fn new(
        store: &ChannelStore,
        nslc: &Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
    ) -> Option<Self> {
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
        Self::of(store.extract(nslc, win_t0, win_t1))
    }

    /// The cut of `traces`, in time order.
    pub fn of(traces: Vec<Trace>) -> Option<Self> {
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
        let mut cut = Self {
            traces,
            fs,
            start,
            first: usize::MAX,
            last: 0,
        };
        let (mut first, mut last) = (usize::MAX, 0);
        for (offset, data) in cut.pieces() {
            let place = |i: usize| usize::try_from(offset + i as isize).ok();
            let inside = |i: &usize| data[*i].is_finite() && place(*i).is_some_and(|at| at < n);
            if let Some(at) = (0..data.len()).find(inside).and_then(place) {
                first = first.min(at);
            }
            if let Some(at) = (0..data.len()).rfind(inside).and_then(place) {
                last = last.max(at);
            }
        }
        (cut.first, cut.last) = (first, last);
        (first < last && last - first > 7).then_some(cut)
    }

    /// The traces at the cut's rate, each with the place of its first sample.
    fn pieces(&self) -> impl Iterator<Item = (isize, Cow<'_, [f32]>)> {
        self.traces
            .iter()
            .filter(|tr| (tr.rate - self.fs).abs() <= 0.05 * self.fs)
            .map(|tr| {
                let offset = ((tr.start - self.start) * self.fs).round() as isize;
                (offset, tr.data.read(0..tr.len()))
            })
    }

    /// The time from the first finite sample to the end of the last one.
    pub fn span(&self) -> (Epoch, Epoch) {
        let start = self.start + self.first as f64 / self.fs;
        (start, start + (self.last - self.first + 1) as f64 / self.fs)
    }

    /// The samples from the first to the last finite one as `(start, fs,
    /// samples)`, with the gaps between them filled by linear interpolation.
    pub fn samples(&self) -> (Epoch, f64, Vec<f64>) {
        let mut out = vec![f64::NAN; self.last - self.first + 1];
        for (offset, data) in self.pieces() {
            for (i, &s) in data.iter().enumerate() {
                let at = usize::try_from(offset + i as isize - self.first as isize);
                if s.is_finite()
                    && let Some(slot) = at.ok().and_then(|at| out.get_mut(at))
                {
                    *slot = s as f64;
                }
            }
        }
        // Linearly interpolate internal gaps (NaN runs).
        let mut i = 0;
        while i < out.len() {
            if out[i].is_finite() {
                i += 1;
                continue;
            }
            let g0 = i;
            while i < out.len() && !out[i].is_finite() {
                i += 1;
            }
            let left = out[g0 - 1];
            let right = out[i];
            let span = (i - g0 + 1) as f64;
            for (offset, slot) in out[g0..i].iter_mut().enumerate() {
                let frac = (offset + 1) as f64 / span;
                *slot = left * (1.0 - frac) + right * frac;
            }
        }
        (self.span().0, self.fs, out)
    }
}

/// The poles and zeros the station metadata gives `nslc` at `t`.
fn paz_of<'a>(stations: &'a [Station], nslc: &Nslc, t: Epoch) -> Option<&'a Paz> {
    let st = stations.iter().find(|s| nslc.is_station(&s.id))?;
    st.channel(nslc, Some(t))?.paz.as_ref()
}

/// The sensitivity (counts per m/s²) of a channel whose samples are
/// acceleration already: no poles or zeros to remove.
fn precalibrated_acc_sensitivity(paz: &Paz) -> Option<f64> {
    (paz.zeros.is_empty()
        && paz.poles.is_empty()
        && paz.input_units == ResponseUnits::Acceleration
        && paz.sensitivity.is_finite()
        && paz.sensitivity > 0.0)
        .then_some(paz.sensitivity)
}

/// What a component says before any calibration is found.
fn uncalibrated(axis: &str, nslc: String, fs: f64) -> ComponentCalibrationInfo {
    ComponentCalibrationInfo {
        axis: axis.into(),
        nslc,
        status: String::new(),
        calibrated: false,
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
    }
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
    let blank = uncalibrated(axis, nslc.to_string(), fs);
    if mode == CalibrationMode::Gdms {
        let info = ComponentCalibrationInfo {
            status: "gdms".into(),
            calibrated: true,
            source_file: "GDMS Pre-calibrated".into(),
            format: "GDMS 1e4 counts/gal".into(),
            input_units: "CM/S**2".into(),
            sensitivity: Some(GDMS_COUNTS_PER_GAL),
            stage_count: 1,
            note: "Pre-calibrated GDMS counts (÷ 10,000 -> gal)".into(),
            ..blank
        };
        return (raw.iter().map(|&v| v / GDMS_COUNTS_PER_GAL).collect(), info);
    }
    let paz = paz_of(stations, nslc, t_mid);
    if let Some(sens_mps2) = paz.and_then(precalibrated_acc_sensitivity) {
        let scale = 100.0 / sens_mps2;
        let info = ComponentCalibrationInfo {
            status: "matched".into(),
            calibrated: true,
            source_file: "Waveform File Header".into(),
            format: "Pre-calibrated (gal)".into(),
            input_units: "CM/S**2".into(),
            sensitivity: Some(sens_mps2 / 100.0),
            stage_count: 1,
            note: "Pre-calibrated acceleration in gal (no deconvolution needed)".into(),
            ..blank
        };
        return (raw.iter().map(|&v| v * scale).collect(), info);
    }
    let hit = lookup_response_hit(nslc, t_mid);
    let fdsn = || paz.map(|paz| RespEpoch::from_paz(nslc, paz, METADATA_SOURCE));
    let (epoch, status, mut other_epochs) = match hit.lookup {
        ResponseLookup::Matched(epoch) => (Some(epoch), "matched", Vec::new()),
        ResponseLookup::OutOfRange(spans) => (fdsn(), "fdsn_paz", spans),
        ResponseLookup::NotFound => (fdsn(), "fdsn_paz", Vec::new()),
    };
    if epoch.is_none() {
        // A gain alone calibrates nothing, so its epoch is not one to name.
        add_metadata_spans(&mut other_epochs, stations, nslc, |c| c.paz.is_some());
    }
    let Some(epoch) = epoch else {
        let info = match other_epochs.first() {
            Some(span) => ComponentCalibrationInfo {
                status: "out_of_range".into(),
                source_file: span.source_file.clone(),
                format: span.format.clone(),
                note: "Response found, but none covers this waveform timestamp".into(),
                available_epochs: other_epochs,
                ..blank
            },
            None => ComponentCalibrationInfo {
                status: "missing".into(),
                note: "No matching response found in SQLite store or FDSN".into(),
                ..blank
            },
        };
        return (raw.to_vec(), info);
    };
    let info = ComponentCalibrationInfo {
        source_file: epoch.source_file.clone(),
        format: epoch.format.clone(),
        input_units: epoch.input_units().to_string(),
        sensitivity: Some(epoch.overall_sensitivity()),
        stage_count: epoch.stages.len(),
        epoch_start: epoch.start.is_finite().then_some(epoch.start),
        epoch_end: epoch.end,
        available_epochs: other_epochs,
        temporary_response: hit.temporary,
        ..blank
    };
    let dur = raw.len() as f64 / fs;
    let acc_mps2 = if dur < MIN_DECONV_DURATION_S {
        Err(format!(
            "Trace shorter than {MIN_DECONV_DURATION_S:.0} s ({dur:.1} s)"
        ))
    } else {
        remove_response_epoch(
            raw,
            fs,
            &epoch,
            GroundMotion::Acceleration,
            info.pre_filt,
            DEFAULT_WATER_LEVEL_DB,
        )
        .map_err(|err| err.to_string())
    };
    match acc_mps2 {
        Ok(acc) => (
            acc.into_iter().map(|v| v * 100.0).collect(),
            ComponentCalibrationInfo {
                status: status.into(),
                calibrated: true,
                ..info
            },
        ),
        Err(note) => (
            raw.to_vec(),
            ComponentCalibrationInfo {
                status: "error".into(),
                note,
                ..info
            },
        ),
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
        // Counted at the component's own rate: over a long record even a
        // slightly different one puts `common_start` at another sample.
        let off = ((common_start - s) * r).round().max(0.0) as usize;
        let mut buf: Vec<f64> = v.iter().skip(off).take(common_n).copied().collect();
        buf.resize(common_n, 0.0);
        Some((ch.clone(), buf))
    };
    let aligned = raws.map(slice_aligned);
    let triaxial = aligned.iter().all(Option::is_some);
    let t_mid = 0.5 * (common_start + common_end);

    let mut gal: [Vec<f64>; 3] = Default::default();
    let mut components = Vec::with_capacity(AXES.len());
    for ((axis, slot), gal) in AXES.into_iter().zip(aligned).zip(&mut gal) {
        let info;
        (*gal, info) = match slot {
            Some((ch, v)) => calibrate_component(axis, &ch, &v, fs, t_mid, mode, stations),
            None => (
                vec![0.0; common_n],
                ComponentCalibrationInfo {
                    status: "absent".into(),
                    calibrated: true,
                    ..uncalibrated(axis, String::new(), fs)
                },
            ),
        };
        components.push(info);
    }
    let calibrated =
        components.iter().any(|c| c.status != "absent") && components.iter().all(|c| c.calibrated);
    Ok(CalibratedMotion {
        fs,
        start: common_start,
        samples: common_n,
        triaxial,
        gal,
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

pub(crate) fn station_place(meta: Option<&Station>, sid: &StationId) -> StationPlace {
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
/// sources [`calibrate_component`] tries in [`CalibrationMode::Auto`]: FDSN
/// poles and zeros in force (a pre-calibrated acceleration header among
/// them) or a response epoch in force.
pub(crate) fn has_calibration(stations: &[Station], nslc: &Nslc, t_mid: Epoch) -> bool {
    paz_of(stations, nslc, t_mid).is_some()
        || matches!(
            lookup_response_hit(nslc, t_mid).lookup,
            ResponseLookup::Matched(_)
        )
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
    let mut slots: [Option<Nslc>; 3] = [None, None, None];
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
        if let Some(slot) = axis_slot(&c.cha) {
            slots[slot].get_or_insert(c);
        }
    }
    if slots.iter().all(Option::is_none) {
        slots[2] = Some(nslc.clone());
    }
    let raws = slots.map(|slot| {
        let channel = slot?;
        let data = ContinuousCut::new(store, &channel, t0, t1)?.samples();
        Some((channel, data))
    });
    if raws.iter().all(Option::is_none) {
        return Err(format!("No buffered waveform data for {nslc}"));
    }
    let label = format!("{}.{}.{}.{}", nslc.net, nslc.sta, nslc.loc, band);
    let motion = calibrate_motion(raws.each_ref().map(Option::as_ref), stations, mode, &label)?;
    let (fs, common_start, common_n) = (motion.fs, motion.start, motion.samples);

    let mut warnings = Vec::new();
    if !motion.triaxial {
        warnings.push(
            "Single-component or partial-component analysis (3-component vector requires N/E/Z)"
                .into(),
        );
    }
    let calibrated = motion.calibrated;
    if !calibrated && mode == CalibrationMode::Auto {
        let out_of_range = motion.components.iter().any(|c| c.status == "out_of_range");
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

    let sid = nslc.station_id();
    let place = station_place(stations.iter().find(|s| s.id == sid), &sid);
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

    use num_complex::Complex64;
    use qn_core::ChannelInfo;

    use super::*;
    use crate::responses::{
        INSTALL_TEST_LOCK, ResponseOrigin, ResponseStore, install_responses,
        install_temporary_responses, parse_stationxml_responses,
    };

    /// Traces with a gap, a stray rate and values that are no numbers become
    /// one series from the first finite sample to the last, the gap filled
    /// along a line.
    #[test]
    fn a_cut_makes_one_series_of_its_traces() {
        let nslc = Nslc::new("XX", "CUT", "", "HNZ");
        let trace =
            |start: f64, rate: f64, data: Vec<f32>| Trace::new(nslc.clone(), start, rate, data);
        let ramp = |from: usize, to: usize| (from..to).map(|i| i as f32).collect::<Vec<_>>();
        let mut head = ramp(0, 10);
        head[0] = f32::NAN;
        head[4] = f32::NAN;
        let mut tail = ramp(15, 25);
        tail[9] = f32::INFINITY;
        let traces = vec![
            trace(100.0, 10.0, head),
            trace(101.1, 20.0, vec![1e9; 4]),
            trace(101.5, 10.0, tail),
        ];
        let cut = ContinuousCut::of(traces).unwrap();
        let (start, fs, samples) = cut.samples();
        assert_eq!((start, fs), (100.1, 10.0));
        let ramp: Vec<f64> = (1..24).map(f64::from).collect();
        assert_eq!(samples.len(), ramp.len());
        for (got, want) in samples.iter().zip(&ramp) {
            assert!((got - want).abs() < 1e-12, "{got} for {want}");
        }
        let span = cut.span();
        assert!(span.0 == start && (span.1 - 102.4).abs() < 1e-9);

        // Eight samples are too few, nine are enough.
        let of = |n: usize| ContinuousCut::of(vec![trace(0.0, 10.0, vec![1.0; n])]);
        assert!(of(8).is_none() && of(9).is_some());
        assert!(ContinuousCut::of(Vec::new()).is_none());
        assert!(ContinuousCut::of(vec![trace(0.0, 10.0, vec![f32::NAN; 50])]).is_none());
    }

    /// The components of one instrument may state slightly different rates.
    /// Each is cut at the common start by its own, so the last second of a
    /// long record is found where it is, and is not past its end.
    #[test]
    fn components_of_nearly_equal_rates_are_cut_by_their_own() {
        let component = |cha: &str, start: f64, rate: f64, n: usize| -> ExtractedComponent {
            // Each sample holds its own time.
            let time = |i| start + i as f64 / rate;
            let values = (0..n).map(|i| time(i) * GDMS_COUNTS_PER_GAL).collect();
            (Nslc::new("XX", "RATE", "", cha), (start, rate, values))
        };
        for (rate, seconds, late) in [(96.0, 100.0, 99.0), (99.99, 600.0, 599.9)] {
            let north = component("HNN", 0.0, 100.0, 10);
            let east = component("HNE", 0.0, rate, (rate * seconds) as usize);
            let up = component("HNZ", late, 100.0, 200);
            let raws = [None, Some(&east), Some(&up)];
            let motion = calibrate_motion(raws, &[], CalibrationMode::Gdms, "XX.RATE").unwrap();
            assert_eq!(motion.start, late);
            assert!(motion.gal[0].iter().all(|v| *v == 0.0));
            for axis in [1, 2] {
                let first = motion.gal[axis][0];
                assert!((first - late).abs() < 0.6 / rate, "{rate} Hz: {first}");
            }
            // The other way round: the late one gives the rate.
            let raws = [Some(&up), Some(&east), None];
            let motion = calibrate_motion(raws, &[], CalibrationMode::Gdms, "XX.RATE").unwrap();
            assert!((motion.gal[1][0] - late).abs() < 0.6 / rate);
            assert!(
                calibrate_motion(
                    [Some(&north), None, Some(&up)],
                    &[],
                    CalibrationMode::Gdms,
                    "x"
                )
                .is_err()
            );
        }
    }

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

    /// Every source a component can be calibrated by, what each says of
    /// itself, and the samples left as counts when there is none.
    #[test]
    fn each_calibration_source_reports_itself() {
        use CalibrationMode::{Auto, Gdms};

        let _guard = INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let saved = ResponseStore::open_in_memory().unwrap();
        install_responses(saved.clone());
        install_temporary_responses(ResponseStore::open_temporary().unwrap());
        let epochs = parse_stationxml_responses(&epoch_xml(1000.0), "saved.xml").unwrap();
        saved.insert_epochs(epochs, ResponseOrigin::User).unwrap();

        let known = Nslc::new("QZ", "TEMP", "", "HHZ");
        let other = Nslc::new("QZ", "OTHER", "", "HHZ");
        let listed = |nslc: &Nslc, poles: Vec<Complex64>| {
            let mut station = Station::new(&nslc.net, &nslc.sta, 23.0, 121.0, 0.0);
            station.channels.push(ChannelInfo {
                cha: nslc.cha.clone(),
                paz: Some(Paz {
                    zeros: Vec::new(),
                    poles,
                    normalization: 1.0,
                    normalization_freq: 1.0,
                    sensitivity: 500.0,
                    sensitivity_freq: 1.0,
                    input_units: ResponseUnits::Acceleration,
                    hertz: false,
                }),
                ..ChannelInfo::default()
            });
            vec![station]
        };
        let header = listed(&known, Vec::new());
        let fdsn = listed(&known, vec![Complex64::new(-300.0, 0.0)]);
        // Metadata from 2020 on.
        let mut later = listed(&other, vec![Complex64::new(-300.0, 0.0)]);
        later[0].channels[0].start = Some(1_577_836_800.0);
        // A gain, as a channel-level listing gives it: no poles and zeros.
        let mut gain_only = later.clone();
        let ch = &mut gain_only[0].channels[0];
        ch.sensitivity = Some(1e9);
        ch.paz = None;
        let raw: Vec<f64> = (0..6000).map(|i| (f64::from(i) * 0.05).sin()).collect();
        let (in_2023, in_2017) = (1_700_000_000.0, 1_500_000_000.0);
        let short = format!("Trace shorter than {MIN_DECONV_DURATION_S:.0} s (1.0 s)");

        // (channel, samples, time, mode, stations) → (status, source, other
        // epochs, note)
        let cases: [(_, _, _, _, &[Station], _); 11] = [
            (
                &other,
                6000,
                in_2023,
                Auto,
                &gain_only,
                (
                    "missing",
                    "",
                    0,
                    "No matching response found in SQLite store or FDSN",
                ),
            ),
            (
                &other,
                6000,
                in_2023,
                Auto,
                &later,
                ("fdsn_paz", "FDSN StationXML", 0, ""),
            ),
            (
                &other,
                6000,
                in_2017,
                Auto,
                &later,
                (
                    "out_of_range",
                    "FDSN StationXML",
                    1,
                    "Response found, but none covers this waveform timestamp",
                ),
            ),
            (
                &known,
                6000,
                in_2023,
                Gdms,
                &header,
                (
                    "gdms",
                    "GDMS Pre-calibrated",
                    0,
                    "Pre-calibrated GDMS counts (÷ 10,000 -> gal)",
                ),
            ),
            (
                &known,
                6000,
                in_2023,
                Auto,
                &header,
                (
                    "matched",
                    "Waveform File Header",
                    0,
                    "Pre-calibrated acceleration in gal (no deconvolution needed)",
                ),
            ),
            (
                &known,
                6000,
                in_2023,
                Auto,
                &fdsn,
                ("matched", "saved.xml", 0, ""),
            ),
            (
                &known,
                100,
                in_2023,
                Auto,
                &[],
                ("error", "saved.xml", 0, short.as_str()),
            ),
            (
                &known,
                6000,
                in_2017,
                Auto,
                &fdsn,
                ("fdsn_paz", "FDSN StationXML", 1, ""),
            ),
            (
                &known,
                100,
                in_2017,
                Auto,
                &fdsn,
                ("error", "FDSN StationXML", 1, short.as_str()),
            ),
            (
                &known,
                6000,
                in_2017,
                Auto,
                &[],
                (
                    "out_of_range",
                    "saved.xml",
                    1,
                    "Response found, but none covers this waveform timestamp",
                ),
            ),
            (
                &other,
                6000,
                in_2023,
                Auto,
                &fdsn,
                (
                    "missing",
                    "",
                    0,
                    "No matching response found in SQLite store or FDSN",
                ),
            ),
        ];
        for (nslc, samples, t_mid, mode, stations, expected) in cases {
            let raw = &raw[..samples];
            let (gal, info) = calibrate_component("UD", nslc, raw, 100.0, t_mid, mode, stations);
            let said = (
                info.status.as_str(),
                info.source_file.as_str(),
                info.available_epochs.len(),
                info.note.as_str(),
            );
            assert_eq!(said, expected);
            assert_eq!((info.axis.as_str(), info.nslc), ("UD", nslc.to_string()));
            assert_eq!(info.calibrated, gal != raw, "{expected:?}");
            assert_eq!(info.sensitivity.is_some(), info.stage_count > 0);
            if mode == Auto {
                let source = has_calibration(stations, nslc, t_mid);
                assert_eq!(source, info.calibrated || info.status == "error");
            }
        }
        let scaled =
            |mode| calibrate_component("UD", &known, &[500.0], 100.0, in_2023, mode, &header).0;
        assert_eq!(scaled(Gdms), [0.05]);
        assert_eq!(scaled(Auto), [100.0]);
    }
}
