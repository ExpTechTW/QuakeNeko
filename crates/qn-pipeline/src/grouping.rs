//! Three-component grouping: turn a heap of channels into one
//! [`ThreeComponent`] per instrument (station + location + band), cut to a
//! time window, and choose each station's instrument to pick on.
//!
//! - Channels are grouped by station, location and band + instrument code
//!   (`HH`, `BH`, `EH`, `HN`, `HL`…); only the codes in
//!   [`GroupConfig::bands`] are used, and that order is the preference.
//! - Components: `Z` is the vertical; `N`/`E` are preferred, `1`/`2` stand in
//!   for them when absent. An instrument without a vertical is skipped; one
//!   with only a vertical is kept when [`GroupConfig::vertical_only`] is set
//!   (PhaseNet then sees Z on all three channels and gives no S).
//! - Several segments of one channel are merged; gaps (and the parts of the
//!   window without data) become `NaN`, which the pickers split at.
//! - A horizontal sampled at another rate than the vertical is dropped.
//! - Each station's instrument is the first by band preference, then by
//!   horizontals (both, one, none), location preference, coverage, location
//!   code.

use std::collections::{BTreeMap, HashMap};

use qn_core::{Epoch, Nslc, StationId, Trace, TraceBuffer};
use qn_picker::ThreeComponent;
use serde::{Deserialize, Serialize};

use crate::error::{PipelineError, Result};

/// The default band + instrument preference: broadband and short-period
/// seismometers, then accelerometers (gdms-eq's archive bands plus `EN`/`BN`),
/// then the remaining codes the station queries can return — `SL`, `SN` (the
/// ES-Net series publishes `SN`), `BL` and `EL` — last, because they are the
/// weakest instruments. Every code the station queries ask for must be here:
/// a station discovered under a code grouping drops is picked on by nothing.
pub const DEFAULT_BANDS: [&str; 13] = [
    "HH", "BH", "EH", "SH", "HN", "HL", "HG", "EN", "BN", "SL", "SN", "BL", "EL",
];

/// The most samples one component may be cut to (≈ 5.8 days at 100 Hz).
pub const MAX_SAMPLES: usize = 50_000_000;

/// How channels are grouped and chosen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupConfig {
    /// Band + instrument codes to use, most preferred first. Default
    /// [`DEFAULT_BANDS`].
    pub bands: Vec<String>,
    /// Location codes to prefer, most preferred first (others rank after
    /// them). Default empty: no preference.
    pub locations: Vec<String>,
    /// Keep instruments with a vertical but no horizontal. Default true.
    pub vertical_only: bool,
    /// The least fraction of the window the vertical must have data for.
    /// Default 0.5.
    pub min_coverage: f64,
}

impl Default for GroupConfig {
    fn default() -> Self {
        Self {
            bands: DEFAULT_BANDS.iter().map(|s| s.to_string()).collect(),
            locations: Vec::new(),
            vertical_only: true,
            min_coverage: 0.5,
        }
    }
}

/// One instrument's three (or fewer) components, cut to the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Instrument {
    /// The station.
    pub station: StationId,
    /// Location code (`""` for none).
    pub location: String,
    /// Band + instrument code, e.g. `HH`.
    pub band: String,
    /// The components, raw counts, `NaN` in gaps.
    pub components: ThreeComponent,
    /// Fraction of the window the vertical has finite samples for (0–1).
    pub coverage: f64,
}

impl Instrument {
    /// gdms-eq's instrument id, `STA.LOC.BAND` (e.g. `HWA.00.HH`).
    pub fn id(&self) -> String {
        format!("{}.{}.{}", self.station.sta, self.location, self.band)
    }

    /// The vertical channel.
    pub fn vertical(&self) -> &Nslc {
        &self.components.z.nslc
    }

    /// How many horizontals it has (0–2).
    pub fn horizontals(&self) -> usize {
        usize::from(self.components.n.is_some()) + usize::from(self.components.e.is_some())
    }

    /// Every trace (Z, then N, then E when present).
    pub fn traces(&self) -> Vec<&Trace> {
        let c = &self.components;
        std::iter::once(&c.z)
            .chain(c.n.as_ref())
            .chain(c.e.as_ref())
            .collect()
    }
}

fn check_window(window: Option<(Epoch, Epoch)>) -> Result<()> {
    if let Some((t0, t1)) = window
        && !(t0.is_finite() && t1.is_finite() && t1 > t0)
    {
        return Err(PipelineError::InvalidInput(format!(
            "time window [{t0}, {t1}] is empty or not finite"
        )));
    }
    Ok(())
}

/// Cuts a buffer to `[t0, t1]` on its own sample grid (`NaN` where there is
/// no data); `None` when nothing falls inside or the cut would be too long.
fn cut(buf: &TraceBuffer, window: Option<(Epoch, Epoch)>) -> Option<Trace> {
    let rate = buf.rate()?;
    let (b0, b1) = (buf.start()?, buf.end()? - 1.0 / rate);
    let (t0, t1) = match window {
        Some((t0, t1)) => (t0.max(b0), t1.min(b1)),
        None => (b0, b1),
    };
    if t1.partial_cmp(&t0).is_none_or(|o| o.is_lt()) || (t1 - t0) * rate > MAX_SAMPLES as f64 {
        return None;
    }
    buf.contiguous(t0, t1)
}

fn finite_count(t: &Trace) -> usize {
    t.data.iter().filter(|v| v.is_finite()).count()
}

fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs())
}

/// Every instrument in `buffers` (keyed by channel), cut to `window`
/// (`None`: each channel's whole extent), ordered by station and then by
/// preference (see the module docs). Instruments below
/// [`GroupConfig::min_coverage`] are left out. Errors only on an empty or
/// non-finite window.
pub fn instruments_from_buffers<'a>(
    buffers: impl IntoIterator<Item = (&'a Nslc, &'a TraceBuffer)>,
    window: Option<(Epoch, Epoch)>,
    cfg: &GroupConfig,
) -> Result<Vec<Instrument>> {
    check_window(window)?;
    // (station, loc, band) → component letter → buffer
    type Key = (StationId, String, String);
    let mut groups: BTreeMap<Key, BTreeMap<char, &TraceBuffer>> = BTreeMap::new();
    for (nslc, buf) in buffers {
        if nslc.cha.chars().count() != 3 || buf.is_empty() {
            continue;
        }
        let band = nslc.band_instrument().to_ascii_uppercase();
        if !cfg.bands.iter().any(|b| b.eq_ignore_ascii_case(&band)) {
            continue;
        }
        let comp = nslc.component().to_ascii_uppercase();
        if !matches!(comp, 'Z' | 'N' | 'E' | '1' | '2') {
            continue;
        }
        groups
            .entry((nslc.station_id(), nslc.loc.clone(), band))
            .or_default()
            .insert(comp, buf);
    }
    let mut out = Vec::new();
    for ((station, location, band), comps) in groups {
        let Some(z) = comps.get(&'Z').and_then(|b| cut(b, window)) else {
            continue;
        };
        let expected = match window {
            Some((t0, t1)) => ((t1 - t0) * z.rate).floor() + 1.0,
            None => z.len() as f64,
        };
        let coverage = if expected > 0.0 {
            (finite_count(&z) as f64 / expected).min(1.0)
        } else {
            0.0
        };
        if coverage < cfg.min_coverage || coverage == 0.0 {
            continue;
        }
        let pick_h = |a: char, b: char| -> Option<Trace> {
            [a, b]
                .iter()
                .filter_map(|c| comps.get(c).and_then(|buf| cut(buf, window)))
                .find(|t| same_rate(t.rate, z.rate) && finite_count(t) > 0)
        };
        let n = pick_h('N', '1');
        let e = pick_h('E', '2');
        if n.is_none() && e.is_none() && !cfg.vertical_only {
            continue;
        }
        out.push(Instrument {
            station,
            location,
            band,
            components: ThreeComponent::new(z, n, e),
            coverage,
        });
    }
    sort_by_preference(&mut out, cfg);
    Ok(out)
}

/// [`instruments_from_buffers`] for loose traces (several segments of one
/// channel are merged first).
pub fn instruments_from_traces(
    traces: &[Trace],
    window: Option<(Epoch, Epoch)>,
    cfg: &GroupConfig,
) -> Result<Vec<Instrument>> {
    let mut buffers: HashMap<Nslc, TraceBuffer> = HashMap::new();
    for t in traces {
        buffers
            .entry(t.nslc.clone())
            .or_insert_with(|| TraceBuffer::new(None))
            .insert(t.clone());
    }
    instruments_from_buffers(&buffers, window, cfg)
}

fn band_rank(cfg: &GroupConfig, band: &str) -> usize {
    cfg.bands
        .iter()
        .position(|b| b.eq_ignore_ascii_case(band))
        .unwrap_or(usize::MAX)
}

fn loc_rank(cfg: &GroupConfig, loc: &str) -> usize {
    cfg.locations
        .iter()
        .position(|l| l == loc)
        .unwrap_or(cfg.locations.len())
}

fn sort_by_preference(v: &mut [Instrument], cfg: &GroupConfig) {
    v.sort_by(|a, b| {
        a.station
            .cmp(&b.station)
            .then(band_rank(cfg, &a.band).cmp(&band_rank(cfg, &b.band)))
            .then(b.horizontals().cmp(&a.horizontals()))
            .then(loc_rank(cfg, &a.location).cmp(&loc_rank(cfg, &b.location)))
            .then(b.coverage.total_cmp(&a.coverage))
            .then(a.location.cmp(&b.location))
    });
}

/// The preferred instrument of each station (input in any order), by station.
pub fn best_per_station(mut instruments: Vec<Instrument>, cfg: &GroupConfig) -> Vec<Instrument> {
    sort_by_preference(&mut instruments, cfg);
    instruments.dedup_by(|b, a| a.station == b.station);
    instruments
}

/// One instrument per station from loose traces, cut to `window`: what the
/// auto-picker runs on.
pub fn group_traces(
    traces: &[Trace],
    window: Option<(Epoch, Epoch)>,
    cfg: &GroupConfig,
) -> Result<Vec<Instrument>> {
    Ok(best_per_station(
        instruments_from_traces(traces, window, cfg)?,
        cfg,
    ))
}

/// One instrument per station from the application's live buffers, cut to
/// `window`.
pub fn group_buffers(
    buffers: &HashMap<Nslc, TraceBuffer>,
    window: (Epoch, Epoch),
    cfg: &GroupConfig,
) -> Result<Vec<Instrument>> {
    Ok(best_per_station(
        instruments_from_buffers(buffers, Some(window), cfg)?,
        cfg,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(sta: &str, loc: &str, cha: &str, start: f64, rate: f64, n: usize) -> Trace {
        Trace::new(
            Nslc::new("TW", sta, loc, cha),
            start,
            rate,
            (0..n).map(|i| i as f32).collect(),
        )
    }

    fn three(sta: &str, loc: &str, band: &str, h: [char; 2], n: usize) -> Vec<Trace> {
        vec![
            tr(sta, loc, &format!("{band}Z"), 0.0, 100.0, n),
            tr(sta, loc, &format!("{band}{}", h[0]), 0.0, 100.0, n),
            tr(sta, loc, &format!("{band}{}", h[1]), 0.0, 100.0, n),
        ]
    }

    #[test]
    fn prefers_band_then_horizontals_then_location() {
        let mut t = three("AAA", "10", "HL", ['N', 'E'], 1000);
        t.extend(three("AAA", "00", "HH", ['1', '2'], 1000));
        t.push(tr("AAA", "20", "HHZ", 0.0, 100.0, 1000)); // HH Z-only
        t.extend(three("BBB", "", "EH", ['N', 'E'], 1000));
        t.push(tr("CCC", "", "HHZ", 0.0, 100.0, 1000));
        t.push(tr("DDD", "", "HHN", 0.0, 100.0, 1000)); // no vertical
        t.push(tr("EEE", "", "LHZ", 0.0, 1.0, 1000)); // band not used
        let cfg = GroupConfig::default();
        let all = instruments_from_traces(&t, None, &cfg).unwrap();
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].id(), "AAA.00.HH");
        assert_eq!(all[1].id(), "AAA.20.HH");
        assert_eq!(all[2].id(), "AAA.10.HL");
        let g = group_traces(&t, None, &cfg).unwrap();
        let ids: Vec<String> = g.iter().map(Instrument::id).collect();
        assert_eq!(ids, ["AAA.00.HH", "BBB..EH", "CCC..HH"]);
        assert_eq!(g[0].components.n.as_ref().unwrap().nslc.cha, "HH1");
        assert_eq!(g[0].horizontals(), 2);
        assert_eq!(g[2].horizontals(), 0);
        assert_eq!(g[2].traces().len(), 1);
        assert_eq!(g[0].vertical().cha, "HHZ");
        // vertical-only off
        let strict = GroupConfig {
            vertical_only: false,
            ..GroupConfig::default()
        };
        let g = group_traces(&t, None, &strict).unwrap();
        assert_eq!(g.len(), 2);
        // location preference outranks the Z-only/three-component tie only within a band
        let pref = GroupConfig {
            locations: vec!["20".into()],
            ..GroupConfig::default()
        };
        let all = instruments_from_traces(&t, None, &pref).unwrap();
        assert_eq!(all[0].id(), "AAA.00.HH", "horizontals rank before location");
    }

    #[test]
    fn n_e_preferred_over_1_2_and_rate_mismatch_dropped() {
        let mut t = three("AAA", "", "HH", ['1', '2'], 500);
        t.push(tr("AAA", "", "HHN", 0.0, 100.0, 500));
        t.push(tr("AAA", "", "HHE", 0.0, 50.0, 250)); // wrong rate: falls back to HH2
        let g = group_traces(&t, None, &GroupConfig::default()).unwrap();
        assert_eq!(g.len(), 1);
        let c = &g[0].components;
        assert_eq!(c.n.as_ref().unwrap().nslc.cha, "HHN");
        assert_eq!(c.e.as_ref().unwrap().nslc.cha, "HH2");
    }

    #[test]
    fn window_cut_gaps_and_coverage() {
        // Z: 0–10 s and 15–20 s at 100 Hz; N/E whole.
        let mut t = vec![
            tr("AAA", "", "HHZ", 0.0, 100.0, 1000),
            tr("AAA", "", "HHZ", 15.0, 100.0, 500),
            tr("AAA", "", "HHN", 0.0, 100.0, 2000),
            tr("AAA", "", "HHE", 0.0, 100.0, 2000),
        ];
        let cfg = GroupConfig::default();
        let g = group_traces(&t, Some((5.0, 18.0)), &cfg).unwrap();
        assert_eq!(g.len(), 1);
        let z = &g[0].components.z;
        assert!((z.start - 5.0).abs() < 1e-9);
        assert_eq!(z.len(), 1301);
        assert!(z.data[600].is_nan()); // 11 s: in the gap
        assert_eq!(z.data[0], 500.0);
        let cov = g[0].coverage;
        assert!((cov - 801.0 / 1301.0).abs() < 1e-9, "{cov}");
        // coverage threshold
        let strict = GroupConfig {
            min_coverage: 0.9,
            ..cfg.clone()
        };
        assert!(
            group_traces(&t, Some((5.0, 18.0)), &strict)
                .unwrap()
                .is_empty()
        );
        // window outside the data, bad window
        assert!(
            group_traces(&t, Some((100.0, 200.0)), &cfg)
                .unwrap()
                .is_empty()
        );
        assert!(group_traces(&t, Some((5.0, 5.0)), &cfg).is_err());
        assert!(group_traces(&t, Some((f64::NAN, 5.0)), &cfg).is_err());
        // an absurd window is clipped to the data (and covers little of it)
        let any = GroupConfig {
            min_coverage: 0.0,
            ..cfg.clone()
        };
        let g = group_traces(&t, Some((-1e12, 1e12)), &any).unwrap();
        assert_eq!(g[0].components.z.len(), 2000);
        // buffers API
        t.truncate(1);
        let mut m = HashMap::new();
        let mut b = TraceBuffer::new(None);
        b.insert(t[0].clone());
        m.insert(t[0].nslc.clone(), b);
        let g = group_buffers(&m, (0.0, 9.99), &cfg).unwrap();
        assert_eq!(g.len(), 1);
        assert!((g[0].coverage - 1.0).abs() < 1e-12);
    }

    #[test]
    fn best_per_station_any_order() {
        let mut t = three("BBB", "", "HN", ['N', 'E'], 300);
        t.extend(three("BBB", "", "HH", ['N', 'E'], 300));
        t.extend(three("AAA", "", "EH", ['N', 'E'], 300));
        let mut all = instruments_from_traces(&t, None, &GroupConfig::default()).unwrap();
        all.reverse();
        let best = best_per_station(all, &GroupConfig::default());
        let ids: Vec<String> = best.iter().map(Instrument::id).collect();
        assert_eq!(ids, ["AAA..EH", "BBB..HH"]);
    }

    #[test]
    fn es_net_and_low_gain_bands_group() {
        // The station queries ask for every `B|H|E|S` × `H|L|N` code. A
        // station published only under one of the rarely used ones (an
        // ES-Net device is `SN`) must still become an instrument, or it is
        // subscribed and then silently dropped by grouping.
        for band in ["SL", "SN", "BL", "EL"] {
            let t = three("AAA", "", band, ['N', 'E'], 500);
            let g = group_traces(&t, None, &GroupConfig::default()).unwrap();
            assert_eq!(g.len(), 1, "{band} dropped");
            assert_eq!(g[0].band, band);
            assert_eq!(g[0].horizontals(), 2);
        }
        // A preferred band still wins over the newly accepted ones.
        let mut t = three("AAA", "", "SN", ['N', 'E'], 500);
        t.extend(three("AAA", "", "BH", ['N', 'E'], 500));
        let g = group_traces(&t, None, &GroupConfig::default()).unwrap();
        let ids: Vec<String> = g.iter().map(Instrument::id).collect();
        assert_eq!(ids, ["AAA..BH"]);
    }
}
