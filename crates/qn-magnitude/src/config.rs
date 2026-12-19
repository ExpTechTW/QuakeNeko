//! Measurement settings, with gdms-eq's defaults. Every struct deserialises
//! from a partial document (missing fields take the defaults), and
//! `with_defaults()` applies gdms-eq's `withDefaults` rule that a zero (or
//! negative) numeric setting means "the default".

use crate::md::MdCoefficients;
use crate::network::Combine;
use crate::scale::MlScale;
use crate::teleseismic::TeleScale;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How a station's two horizontal Wood-Anderson amplitudes become its ML.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HorizontalCombination {
    /// gdms-eq / CWA: `A = √(A_N² + A_E²)`.
    #[default]
    VectorSum,
    /// The mean of the two components' MLs (the IASPEI practice).
    Mean,
    /// The larger amplitude.
    Larger,
}

fn or_default(v: &mut f64, def: f64) {
    if v.is_nan() || *v <= 0.0 {
        *v = def;
    }
}

/// Local magnitude (gdms-eq `magnitude.Config` and its measurement constants).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MlConfig {
    /// Largest epicentral distance measured, km (300).
    pub max_dist_km: f64,
    /// Wood-Anderson peak over pre-P noise peak needed (3).
    pub min_snr: f64,
    /// A raw sample this large marks the record clipped (8.0e6 counts).
    pub clip_counts: f64,
    /// Added to a borehole instrument's ML (0).
    pub borehole_corr: f64,
    /// Ignore borehole instruments altogether.
    pub surface_only: bool,
    /// Fewer stations give no ML (2).
    pub min_stations: usize,
    /// The ML scale (Shin 1993).
    pub scale: MlScale,
    /// A second scale reported alongside (gdms-eq's ML*, e.g. Guan 2020); none by default.
    pub star_scale: Option<MlScale>,
    /// Cosine bands `[f1, f2, f3, f4]` Hz the Wood-Anderson peak is measured
    /// in, tried in order until one gives `min_snr` (gdms-eq `preFilts`).
    pub pre_filts: Vec<[f64; 4]>,
    /// Hann taper at each end of the record before simulation, s (5).
    pub taper_s: f64,
    /// Wood-Anderson static magnification (2800, as gdms-eq).
    pub wa_gain: f64,
    /// Station MLs further than this from the median are not used (0.5).
    pub outlier_tolerance: f64,
    /// How the horizontals combine (vector sum, as gdms-eq).
    pub horizontal: HorizontalCombination,
    /// Per-station corrections added to the station ML, keyed `NET.STA`.
    pub station_corrections: BTreeMap<String, f64>,
}

impl Default for MlConfig {
    fn default() -> Self {
        Self {
            max_dist_km: 300.0,
            min_snr: 3.0,
            clip_counts: 8.0e6,
            borehole_corr: 0.0,
            surface_only: false,
            min_stations: 2,
            scale: MlScale::Shin1993,
            star_scale: Some(MlScale::Guan2020),
            pre_filts: vec![
                [0.5, 1.0, 30.0, 40.0],
                [1.0, 2.0, 30.0, 40.0],
                [2.0, 3.0, 30.0, 40.0],
            ],
            taper_s: 5.0,
            wa_gain: qn_dsp::WA_GAIN,
            outlier_tolerance: 0.5,
            horizontal: HorizontalCombination::VectorSum,
            station_corrections: BTreeMap::new(),
        }
    }
}

impl MlConfig {
    /// gdms-eq `withDefaults`: non-positive distance, SNR, clip level,
    /// station count, taper, gain or tolerance take the defaults, as does an
    /// empty band list.
    pub fn with_defaults(&self) -> Self {
        let d = Self::default();
        let mut c = self.clone();
        or_default(&mut c.max_dist_km, d.max_dist_km);
        or_default(&mut c.min_snr, d.min_snr);
        or_default(&mut c.clip_counts, d.clip_counts);
        or_default(&mut c.taper_s, d.taper_s);
        or_default(&mut c.wa_gain, d.wa_gain);
        or_default(&mut c.outlier_tolerance, d.outlier_tolerance);
        if c.min_stations == 0 {
            c.min_stations = d.min_stations;
        }
        if c.pre_filts.is_empty() {
            c.pre_filts = d.pre_filts;
        }
        c
    }
}

/// Peak-displacement magnitude (gdms-eq `magnitude.PdConfig`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PdConfig {
    /// P window measured, s (3).
    pub window: f64,
    /// Record before P used for the mean and the noise, s (4).
    pub pre: f64,
    /// Causal 2-pole Butterworth high-pass after each integration, Hz (0.5).
    pub high_pass: f64,
    /// Shortest P window measured, s (1).
    pub min_win: f64,
    /// P velocity peak over pre-P peak needed (2).
    pub min_snr: f64,
    /// Largest hypocentral distance measured, km (150).
    pub max_r: f64,
    /// Clip level, counts (8.0e6).
    pub clip_counts: f64,
    /// Fewer used stations give no Mpd (1).
    pub min_stations: usize,
    /// Added to a borehole instrument's Mpd (0).
    pub borehole_corr: f64,
    /// Stations further than this from the median are not used (0.5).
    pub outlier_tolerance: f64,
}

impl Default for PdConfig {
    fn default() -> Self {
        Self {
            window: 3.0,
            pre: 4.0,
            high_pass: 0.5,
            min_win: 1.0,
            min_snr: 2.0,
            max_r: 150.0,
            clip_counts: 8.0e6,
            min_stations: 1,
            borehole_corr: 0.0,
            outlier_tolerance: 0.5,
        }
    }
}

impl PdConfig {
    /// gdms-eq `withDefaults` (non-positive values take the defaults).
    pub fn with_defaults(&self) -> Self {
        let d = Self::default();
        let mut c = self.clone();
        or_default(&mut c.window, d.window);
        or_default(&mut c.pre, d.pre);
        or_default(&mut c.high_pass, d.high_pass);
        or_default(&mut c.min_win, d.min_win);
        or_default(&mut c.min_snr, d.min_snr);
        or_default(&mut c.max_r, d.max_r);
        or_default(&mut c.clip_counts, d.clip_counts);
        or_default(&mut c.outlier_tolerance, d.outlier_tolerance);
        if c.min_stations == 0 {
            c.min_stations = d.min_stations;
        }
        c
    }
}

/// Moment magnitude from S displacement spectra (gdms-eq `moment.Config`
/// and its constants).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MwConfig {
    /// Largest hypocentral distance measured, km (150).
    pub max_r: f64,
    /// Spectral SNR a frequency needs to be fitted (3).
    pub min_snr: f64,
    /// The fitted band must span this factor in frequency (4).
    pub min_band: f64,
    /// Fewer fitted stations give no Mw (2).
    pub min_stations: usize,
    /// Density at the source, kg/m³ (2700).
    pub rho: f64,
    /// S velocity at the source, km/s; `None`: from the velocity model when
    /// [`crate::compute_report`] has one, else 3.5.
    pub beta: Option<f64>,
    /// Clip level, counts (8.0e6).
    pub clip_counts: f64,
    /// Lowest frequency fitted, Hz (0.2).
    pub f_min: f64,
    /// Above this spectral Mw the result is raised (4.9) ...
    pub large_knee: f64,
    /// ... by this much per unit (0.278).
    pub large_slope: f64,
    /// S radiation-pattern average on the horizontal vector sum (0.55).
    pub radiation: f64,
    /// Free-surface factor (2).
    pub free_surface: f64,
}

impl Default for MwConfig {
    fn default() -> Self {
        Self {
            max_r: 150.0,
            min_snr: 3.0,
            min_band: 4.0,
            min_stations: 2,
            rho: 2700.0,
            beta: None,
            clip_counts: 8.0e6,
            f_min: 0.2,
            large_knee: 4.9,
            large_slope: 0.278,
            radiation: 0.55,
            free_surface: 2.0,
        }
    }
}

impl MwConfig {
    /// The S velocity used when none is configured or derived, km/s.
    pub const DEFAULT_BETA: f64 = 3.5;

    /// gdms-eq `withDefaults` (non-positive values take the defaults; a
    /// non-positive `beta` becomes `None`).
    pub fn with_defaults(&self) -> Self {
        let d = Self::default();
        let mut c = self.clone();
        or_default(&mut c.max_r, d.max_r);
        or_default(&mut c.min_snr, d.min_snr);
        or_default(&mut c.min_band, d.min_band);
        or_default(&mut c.rho, d.rho);
        or_default(&mut c.clip_counts, d.clip_counts);
        or_default(&mut c.f_min, d.f_min);
        or_default(&mut c.radiation, d.radiation);
        or_default(&mut c.free_surface, d.free_surface);
        if c.min_stations == 0 {
            c.min_stations = d.min_stations;
        }
        c.beta = c.beta.filter(|b| *b > 0.0 && b.is_finite());
        c
    }

    /// The S velocity to use: `beta`, else [`Self::DEFAULT_BETA`].
    pub fn beta_km_s(&self) -> f64 {
        self.beta
            .filter(|b| *b > 0.0 && b.is_finite())
            .unwrap_or(Self::DEFAULT_BETA)
    }
}

/// Duration (coda) magnitude.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MdConfig {
    /// `Md = a + b·log10 τ + c·Δ + d·z` (Swarm's default 1.86 log τ − 0.85).
    pub coefficients: MdCoefficients,
    /// Pre-P noise window, s (10), ending 1 s before P.
    pub noise_window_s: f64,
    /// Length of the windows the envelope (mean |x|) is measured in, s (2).
    pub smoothing_s: f64,
    /// The coda ends when the envelope falls below this × the noise level (2).
    pub stop_ratio: f64,
    /// Longest duration measured, s (600).
    pub max_duration_s: f64,
    /// Largest epicentral distance measured, km (300).
    pub max_dist_km: f64,
    /// Combination of the station Mds (mean, as HYPO71 averages FMAG).
    pub combine: Combine,
    /// Fewer stations give no Md (1).
    pub min_stations: usize,
    /// Per-station corrections (HYPO71/Swarm "FMAG correction"), keyed `NET.STA`.
    pub station_corrections: BTreeMap<String, f64>,
}

impl Default for MdConfig {
    fn default() -> Self {
        Self {
            coefficients: MdCoefficients::SWARM,
            noise_window_s: 10.0,
            smoothing_s: 2.0,
            stop_ratio: 2.0,
            max_duration_s: 600.0,
            max_dist_km: 300.0,
            combine: Combine::Mean,
            min_stations: 1,
            station_corrections: BTreeMap::new(),
        }
    }
}

/// JMA displacement magnitude Mj ([`crate::mj`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MjConfig {
    /// Largest epicentral distance measured, km (2000).
    pub max_dist_km: f64,
    /// The displacement seismograph's natural period, s (5, JMA).
    pub period: f64,
    /// Its fraction of critical damping (0.55, JMA).
    pub damping: f64,
    /// The record is read from this long before P, s (30): the lead-in the
    /// mean and the taper use. A record may start later (triggered).
    pub pre_s: f64,
    /// The window ends this long after S at the latest, or `3·(S − P)`
    /// when that is longer, s (120): long enough for the surface waves.
    pub post_s: f64,
    /// Hann taper at each end of the record read, s (2).
    pub taper_s: f64,
    /// A component's peak this close to an end of the record means the
    /// record may have missed the true peak: the station is record-limited
    /// and left out, s (5). The record must also reach S by this much.
    pub edge_s: f64,
    /// A raw sample this large marks the record clipped (8.0e6 counts).
    pub clip_counts: f64,
    /// Fewer stations give no Mj (1).
    pub min_stations: usize,
}

impl Default for MjConfig {
    fn default() -> Self {
        Self {
            max_dist_km: 2000.0,
            period: qn_dsp::Seismograph::JMA_DISPLACEMENT.period,
            damping: qn_dsp::Seismograph::JMA_DISPLACEMENT.damping,
            pre_s: 30.0,
            post_s: 120.0,
            taper_s: 2.0,
            edge_s: 5.0,
            clip_counts: 8.0e6,
            min_stations: 1,
        }
    }
}

impl MjConfig {
    /// Non-positive (or `NaN`) values take the defaults, as the other
    /// magnitudes' `with_defaults`; a station count of 0 too.
    pub fn with_defaults(&self) -> Self {
        let d = Self::default();
        let mut c = self.clone();
        or_default(&mut c.max_dist_km, d.max_dist_km);
        or_default(&mut c.period, d.period);
        or_default(&mut c.damping, d.damping);
        or_default(&mut c.pre_s, d.pre_s);
        or_default(&mut c.post_s, d.post_s);
        or_default(&mut c.taper_s, d.taper_s);
        or_default(&mut c.edge_s, d.edge_s);
        or_default(&mut c.clip_counts, d.clip_counts);
        if c.min_stations == 0 {
            c.min_stations = d.min_stations;
        }
        c
    }
}

/// One IASPEI (2013) teleseismic magnitude ([`crate::teleseismic`]): mb,
/// mB_BB, Ms_20 or Ms_BB. The same settings serve every scale; a zero (or
/// negative, or `NaN`) value means the scale's standard
/// ([`TeleConfig::standard`]), applied by [`TeleConfig::with_defaults`], so
/// a partial document (`{"min_snr": 3}`) keeps the scale's own distance and
/// depth limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeleConfig {
    /// Nearest epicentral distance measured, degrees (mb, mB_BB, Ms_20: 20;
    /// Ms_BB: 2).
    pub min_dist_deg: f64,
    /// Farthest, degrees (mb, mB_BB: 100; Ms_20, Ms_BB: 160).
    pub max_dist_deg: f64,
    /// Deepest focus measured, km (body waves: 700, the Q table's end;
    /// surface waves: [`qn_core::SURFACE_WAVE_MAX_DEPTH_KM`], 60).
    pub max_depth_km: f64,
    /// Signal over pre-P noise amplitude needed, same processing (2).
    pub min_snr: f64,
    /// Hann taper at each end of the record processed, s (body waves 10,
    /// surface waves 60). The record must reach this far beyond the noise
    /// and signal windows.
    pub taper_s: f64,
    /// A raw sample this large marks the record clipped (8.0e6 counts).
    pub clip_counts: f64,
    /// Fewer stations give no network magnitude (1).
    pub min_stations: usize,
    /// How station magnitudes combine (median).
    pub combine: Combine,
}

impl Default for TeleConfig {
    /// Every numeric setting at "the scale's standard" (0); the median.
    fn default() -> Self {
        Self {
            min_dist_deg: 0.0,
            max_dist_deg: 0.0,
            max_depth_km: 0.0,
            min_snr: 0.0,
            taper_s: 0.0,
            clip_counts: 0.0,
            min_stations: 0,
            combine: Combine::Median,
        }
    }
}

impl TeleConfig {
    /// The IASPEI (2013) standard of `scale`: its distance range and depth
    /// limit, SNR 2, the taper, 8·10⁶ counts, one station, the median. Mwp
    /// ([`crate::mwp`]) and Mwpd ([`crate::mwpd`]): 5°–105° (Mwpd 5°–90°),
    /// every depth, SNR 3, a 20 s taper, four stations (Early-est), the
    /// median.
    pub fn standard(scale: TeleScale) -> Self {
        let (min_dist_deg, max_dist_deg) = scale.standard_distance_deg();
        if scale.is_moment() {
            return Self {
                min_dist_deg,
                max_dist_deg,
                max_depth_km: 700.0,
                min_snr: 3.0,
                taper_s: 20.0,
                clip_counts: 8.0e6,
                min_stations: 4,
                combine: Combine::Median,
            };
        }
        let surface = scale.is_surface_wave();
        Self {
            min_dist_deg,
            max_dist_deg,
            max_depth_km: if surface {
                qn_core::SURFACE_WAVE_MAX_DEPTH_KM
            } else {
                700.0
            },
            min_snr: 2.0,
            taper_s: if surface { 60.0 } else { 10.0 },
            clip_counts: 8.0e6,
            min_stations: 1,
            combine: Combine::Median,
        }
    }

    /// Non-positive (or `NaN`) values take `scale`'s standard, as the other
    /// magnitudes' `with_defaults`; a station count of 0 too. A minimum
    /// distance of exactly 0 is the standard's, not "from the epicentre".
    pub fn with_defaults(&self, scale: TeleScale) -> Self {
        let d = Self::standard(scale);
        let mut c = self.clone();
        or_default(&mut c.min_dist_deg, d.min_dist_deg);
        or_default(&mut c.max_dist_deg, d.max_dist_deg);
        or_default(&mut c.max_depth_km, d.max_depth_km);
        or_default(&mut c.min_snr, d.min_snr);
        or_default(&mut c.taper_s, d.taper_s);
        or_default(&mut c.clip_counts, d.clip_counts);
        if c.min_stations == 0 {
            c.min_stations = d.min_stations;
        }
        c
    }
}

/// Which magnitudes [`crate::compute_report`] computes, and how.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MagnitudeConfig {
    /// ML (on by default).
    pub ml: Option<MlConfig>,
    /// Mpd (on by default).
    pub mpd: Option<PdConfig>,
    /// Mw (on by default).
    pub mw: Option<MwConfig>,
    /// Md (on by default).
    pub md: Option<MdConfig>,
    /// Mj (on by default).
    pub mj: Option<MjConfig>,
    /// mb, the IASPEI short-period body-wave magnitude (on by default).
    pub mb: Option<TeleConfig>,
    /// mB_BB, the IASPEI broadband body-wave magnitude (on by default).
    pub mb_bb: Option<TeleConfig>,
    /// Ms_20, the IASPEI 20 s surface-wave magnitude (on by default).
    pub ms_20: Option<TeleConfig>,
    /// Ms_BB, the IASPEI broadband surface-wave magnitude (on by default).
    pub ms_bb: Option<TeleConfig>,
    /// Mwp, the P-wave moment magnitude (on by default).
    pub mwp: Option<TeleConfig>,
    /// Mwpd, the duration–amplitude moment magnitude (on by default).
    pub mwpd: Option<TeleConfig>,
    /// Location codes treated as borehole sensors (gdms-eq / CWA: `"00"`).
    /// Empty for networks without that convention.
    pub borehole_locations: Vec<String>,
    /// Vp/Vs used to predict S from P when there is no velocity model (√3).
    pub vp_vs: f64,
}

impl MagnitudeConfig {
    /// The settings of teleseismic `scale`, when it is on.
    pub fn tele(&self, scale: TeleScale) -> Option<&TeleConfig> {
        match scale {
            TeleScale::Mb => self.mb.as_ref(),
            TeleScale::MbBb => self.mb_bb.as_ref(),
            TeleScale::Ms20 => self.ms_20.as_ref(),
            TeleScale::MsBb => self.ms_bb.as_ref(),
            TeleScale::Mwp => self.mwp.as_ref(),
            TeleScale::Mwpd => self.mwpd.as_ref(),
        }
    }
}

impl Default for MagnitudeConfig {
    fn default() -> Self {
        Self {
            ml: Some(MlConfig::default()),
            mpd: Some(PdConfig::default()),
            mw: Some(MwConfig::default()),
            md: Some(MdConfig::default()),
            mj: Some(MjConfig::default()),
            mb: Some(TeleConfig::standard(TeleScale::Mb)),
            mb_bb: Some(TeleConfig::standard(TeleScale::MbBb)),
            ms_20: Some(TeleConfig::standard(TeleScale::Ms20)),
            ms_bb: Some(TeleConfig::standard(TeleScale::MsBb)),
            mwp: Some(TeleConfig::standard(TeleScale::Mwp)),
            mwpd: Some(TeleConfig::standard(TeleScale::Mwpd)),
            borehole_locations: vec!["00".to_string()],
            vp_vs: 3f64.sqrt(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_document_is_the_defaults() {
        let c: MagnitudeConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(c, MagnitudeConfig::default());
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<MagnitudeConfig>(&s).unwrap(), c);
        let ml: MlConfig = serde_json::from_str(r#"{"scale":"guan2020","min_snr":4}"#).unwrap();
        assert_eq!(ml.scale, MlScale::Guan2020);
        assert_eq!(ml.min_snr, 4.0);
        assert_eq!(ml.max_dist_km, 300.0);
        let off: MagnitudeConfig = serde_json::from_str(r#"{"mw":null,"md":{}}"#).unwrap();
        assert!(off.mw.is_none());
        assert_eq!(off.md, Some(MdConfig::default()));
    }

    /// The IASPEI ranges: mb and mB_BB 20°–100° to 700 km, Ms_20 20°–160°,
    /// Ms_BB 2°–160°, both Ms to 60 km; a partial document keeps them.
    #[test]
    fn teleseismic_standards() {
        let c = MagnitudeConfig::default();
        let range = |s: TeleScale| {
            let t = c.tele(s).unwrap().with_defaults(s);
            (t.min_dist_deg, t.max_dist_deg, t.max_depth_km)
        };
        assert_eq!(range(TeleScale::Mb), (20.0, 100.0, 700.0));
        assert_eq!(range(TeleScale::MbBb), (20.0, 100.0, 700.0));
        assert_eq!(range(TeleScale::Ms20), (20.0, 160.0, 60.0));
        assert_eq!(range(TeleScale::MsBb), (2.0, 160.0, 60.0));
        assert_eq!(range(TeleScale::Mwp), (5.0, 105.0, 700.0));
        assert_eq!(range(TeleScale::Mwpd), (5.0, 90.0, 700.0));
        for s in [TeleScale::Mwp, TeleScale::Mwpd] {
            let m = c.tele(s).unwrap();
            assert_eq!((m.min_snr, m.taper_s, m.min_stations), (3.0, 20.0, 4));
        }
        let t = c.tele(TeleScale::Mb).unwrap();
        assert_eq!((t.min_snr, t.taper_s, t.min_stations), (2.0, 10.0, 1));
        assert_eq!(c.tele(TeleScale::MsBb).unwrap().taper_s, 60.0);
        assert_eq!(t.combine, Combine::Median);
        let part: MagnitudeConfig =
            serde_json::from_str(r#"{"ms_bb":{"min_snr":3},"mb":null}"#).unwrap();
        assert!(part.mb.is_none() && part.tele(TeleScale::Mb).is_none());
        let ms = part.ms_bb.unwrap().with_defaults(TeleScale::MsBb);
        assert_eq!(
            (ms.min_snr, ms.min_dist_deg, ms.max_dist_deg),
            (3.0, 2.0, 160.0)
        );
        assert_eq!(part.mb_bb, c.mb_bb);
    }

    #[test]
    fn zeros_mean_defaults_like_gdms() {
        let z = MlConfig {
            max_dist_km: 0.0,
            min_snr: -1.0,
            clip_counts: 0.0,
            min_stations: 0,
            pre_filts: vec![],
            taper_s: 0.0,
            wa_gain: 0.0,
            outlier_tolerance: f64::NAN,
            ..Default::default()
        };
        assert_eq!(z.with_defaults(), MlConfig::default());
        let p = PdConfig {
            window: 0.0,
            pre: 0.0,
            high_pass: 0.0,
            min_win: 0.0,
            min_snr: 0.0,
            max_r: 0.0,
            clip_counts: 0.0,
            min_stations: 0,
            outlier_tolerance: 0.0,
            ..Default::default()
        };
        assert_eq!(p.with_defaults(), PdConfig::default());
        let m = MwConfig {
            max_r: 0.0,
            min_snr: 0.0,
            min_band: 0.0,
            min_stations: 0,
            rho: 0.0,
            beta: Some(-1.0),
            clip_counts: 0.0,
            f_min: 0.0,
            radiation: 0.0,
            free_surface: 0.0,
            ..Default::default()
        };
        assert_eq!(m.with_defaults(), MwConfig::default());
        let j = MjConfig {
            max_dist_km: 0.0,
            period: -5.0,
            damping: 0.0,
            pre_s: 0.0,
            post_s: 0.0,
            taper_s: f64::NAN,
            edge_s: 0.0,
            clip_counts: 0.0,
            min_stations: 0,
        };
        assert_eq!(j.with_defaults(), MjConfig::default());
        let mj: MjConfig = serde_json::from_str(r#"{"max_dist_km":1500}"#).unwrap();
        assert_eq!(mj.max_dist_km, 1500.0);
        assert_eq!(mj.period, 5.0);
        assert_eq!(mj.damping, 0.55);
        for scale in TeleScale::ALL {
            assert_eq!(
                TeleConfig::default().with_defaults(scale),
                TeleConfig::standard(scale)
            );
            let odd = TeleConfig {
                min_dist_deg: -1.0,
                max_dist_deg: f64::NAN,
                taper_s: 0.0,
                ..TeleConfig::standard(scale)
            };
            assert_eq!(odd.with_defaults(scale), TeleConfig::standard(scale));
        }
        assert_eq!(MwConfig::default().beta_km_s(), 3.5);
        assert_eq!(
            MwConfig {
                beta: Some(3.2),
                ..Default::default()
            }
            .beta_km_s(),
            3.2
        );
    }
}
