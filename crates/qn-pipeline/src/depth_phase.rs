//! Teleseismic focal depth from the depth phases pP and sP, by stacking a
//! network's P-aligned characteristic functions at the delays a depth
//! predicts (Murphy & Barker 2006; Craig 2019; the ISC locator's
//! depth-phase stack, Bondár & Storchak 2011).
//!
//! A location from distant stations alone cannot resolve its depth from
//! first arrivals: a shallower focus trades against an earlier origin
//! time. pP and sP leave the source upwards, reflect (convert) at the free
//! surface above it and follow P to the station, so their delays after P
//! depend almost only on the depth (Engdahl, van der Hilst & Buland 1998).
//! [`measure_depth`] takes the vertical records of stations 25°–95° from
//! the epicentre with their observed P onsets and:
//!
//! 1. **selects** the stations at 25°–95° whose record, sampled at 10 Hz or
//!    more, covers 30 s before P to 10 s after the latest depth phase of
//!    the deepest candidate depth, gap-free;
//! 2. **filters** that window: demeaned, linearly detrended, 5 % cosine
//!    taper, zero-phase 4-pole Butterworth band-pass 0.7–3 Hz, and takes
//!    its envelope ([`qn_dsp::envelope`]);
//! 3. **gates** on P's signal-to-noise ratio: the envelope's maximum over
//!    [P − 0.5, P + 3 s] over its median over [P − 30, P − 2 s], at least 3;
//! 4. turns the envelope into a **characteristic function**: the STA/LTA of
//!    the squared envelope (STA 1 s centred on the sample, LTA the up to 8 s
//!    just before the STA window, robust and taken from P's coda only:
//!    below), `c = max(ratio − 1, 0)`, normalised by its maximum over the
//!    search window (1.5 s after P to 2 s after the station's largest
//!    predicted delay), so that every station weighs at most 1 and a new
//!    arrival stands out of the P coda however strong that coda is;
//! 5. **stacks**: at each candidate depth `h` (0–700 km every 1 km) each
//!    station scores `½·(A_pP + A_sP)`, `A` being the highest peak of `c`
//!    (below) within `max(0.4 s, 3 %)` of the phase's predicted delay after
//!    P (AK135, [`DepthPhaseTable`]; P is P's energy peak, below); a phase
//!    predicted inside the P pulse (< 1.5 s) or not at all, or a window
//!    holding no peak, scores 0. `S(h)` is the stations' mean. Weighing the
//!    two phases alike, and requiring both, is what tells true depth
//!    phases — whose delays keep their ratio sP−P / pP−P ≈ 1.3–1.4 at every
//!    distance — from source complexity, which repeats at one constant
//!    delay;
//! 6. **decides** on the stack's excess over its background, the median of
//!    `S` over the depths within `max(10 km, h/2)` (below): the depth is the
//!    centre of the excess's highest peak (below); it is resolved only with
//!    at least 15 stations, `S ≥ 0.3` there and at least 2 times the
//!    background, at least 20 % of the stations showing both phases there
//!    (`A ≥ 0.3` each), no other peak of the excess beyond
//!    `max(10 km, 20 %)` of it reaching 85 % of its height, and an
//!    uncertainty of at most 30 km. The uncertainty is the largest of 2 km,
//!    the peak's half-width at 90 % of its height, and the 16–84 %
//!    half-range of the depths of 200 bootstrap resamples of the stations
//!    (a fixed seed: the same input always gives the same answer);
//! 7. reads, for display and a later relocation, each station's **observed
//!    delays** at that depth: the time of the peak in each phase window,
//!    when it reaches 0.3.
//!
//! Six refinements of the plain recipe, each forced by a test case
//! (`tests/depth_phase.rs`, `tests/depth_phase_real.rs`):
//!
//! - **A robust LTA.** The LTA is the median of the squared envelope over
//!   its window, over ln 2 (on Gaussian noise the squared envelope is
//!   exponential, whose median is ln 2 times its mean, so the ratio still
//!   averages 1 on noise). A mean LTA holds P and pP whenever they fall in
//!   its 8 s: at 15 km, sP (6.5 s after P, 1.9 s after pP) then read a
//!   third of pP's level, and the synthetic 15 km source was lost under the
//!   noise peaks of the deep candidates. A median ignores arrivals filling
//!   less than half of the window.
//! - **P's pulse kept out.** An M 6–6.5 event's P lasts 3–5 s in the band,
//!   so a search starting 1.5 s after P begins inside P's pulse, and an LTA
//!   reaching back over the noise before P makes that pulse the largest
//!   "arrival" of the search window: on all three real test events the
//!   plain recipe found a depth of about 5 km. P's pulse is therefore taken
//!   to end at the first sample after P's energy peak whose STA falls below
//!   the mean of the 8 s before the STA window, the LTA never reaches back
//!   before that end, and the function is not defined (0) until 1 s of the
//!   coda after it is there.
//! - **Alignment on P's own peak.** An observed onset marks where P
//!   begins; the characteristic function peaks where an arrival's energy
//!   is, later by a fraction of the source duration. The delays are
//!   therefore measured from P's energy peak, the largest STA of the
//!   squared envelope within [P − 0.5, P + 1.5 s] (`p_align_s`), the P
//!   pulse measured exactly as the depth phases are, so the offset cancels.
//! - **Peaks, not flanks.** `A` is the highest *peak* of `c` in the window
//!   (the largest value over half an STA either side), not its largest
//!   sample: one arrival's `c` is about 2 s wide (the 1 s STA) while pP and
//!   sP are only 1–2 s apart at 5–12 km, so the pP window would take the
//!   rising flank of an arrival in the sP window. A subevent 3–5 s after P
//!   read as a pP–sP pair at 8–12 km; with peaks only it shows one phase.
//!   (A one-sample local maximum is not enough: the LTA moves in 0.1 s
//!   steps, which leave small dips on the flanks.)
//! - **The peak's centre.** `A` is a maximum over a window, so `S(h)` is
//!   flat-topped where every station's windows hold their phases: ±18 km
//!   at 600 km, where the window is ±4–5 s. The depth is therefore the
//!   middle of the contiguous range where the excess stays at 90 % of its
//!   maximum (interpolated at its edges), not the first maximum of that
//!   range.
//! - **A local background.** The tolerance windows widen with the delays,
//!   which grow with the depth, and the stack's level on noise grows with
//!   them (about 0.25 at 100 km, 0.5 at 600 km): against the median over
//!   all depths, a noise bump at 571 km outranked the intermediate real
//!   event's true peak at 160 km. The contrast and the search for a second
//!   peak therefore use the stack's excess over its median within
//!   `max(10 km, h/2)`.
//!
//! Five settings differ from the method's first form, set by the real
//! records of `tests/depth_phase_real.rs` and checked against synthetic
//! noise and subevents (each field says why): `min_pair_fraction` 0.4 →
//! 0.2, `min_peak` 0.35 → 0.3, `min_contrast` 1.6 → 2.0 (against the local
//! background), `min_stations` 5 → 15, and a new limit on the uncertainty,
//! `max_uncertainty_km` 30.
//!
//! **Validation on real records** (`tests/depth_phase_real.rs`: GSN
//! verticals 30°–90°, guided-AIC P picks, the default settings), fifteen
//! reviewed Mw 6.1–6.6 earthquakes, eight of them in the Taiwan region
//! (Taiwan, the Ryukyus, Japan, the Philippines):
//!
//! | catalogue depth | events | resolved | resolved depths, km (USGS / GCMT) |
//! |---|---|---|---|
//! | shallow, 15–29 km | 5 | 0 | – |
//! | intermediate, 119–256 km | 5 | 2 | Bucaramanga 160 ± 6 (155 / 156), Hindu Kush 219 ± 3 (206 / 207) |
//! | deep, 460–618 km | 5 | 2 | Vladivostok 583 ± 10 (563 / 574), Bolivia 559 ± 12 (550 / 554) |
//!
//! None resolved outside the target (within 15 km of USGS's or GCMT's
//! depth, 10 km when shallow): a wrong depth is worse than none, and the
//! gates are set for that. Every intermediate or deep source under land
//! resolved (4 of 4), none under the sea (0 of 6: NW of Okinawa, NE of
//! Taiwan, Tonga, Bonin, Moro Gulf, Fiji; NE of Taiwan, found at 272 km
//! against 256 / 265, missed the contrast by 0.02). Of 45 networks of real
//! noise (the same stations at quiet times, P placed from AK135) none
//! resolved, with the SNR gate or without it.
//!
//! Limits:
//!
//! - **Water above the source**, the main limit in the Taiwan region: pwP
//!   and the sea floor's reverberations follow pP and sP by a few seconds
//!   and outweigh them in the coda, so the depth phases fall below 0.3 of
//!   the search window's maximum and do not pair, or (at the deepest
//!   candidates, whose windows are ±4–5 s wide) pwP is taken for pP. Six
//!   of six intermediate and deep sea sources stayed unresolved; telling
//!   pwP apart needs the water depth above the source.
//! - **Structure at the bounce points**: the delays are AK135's, with its
//!   35 km crust at sea level where pP and sP reflect. On every resolved
//!   real event both phases arrive later than that at the catalogue depth
//!   (medians: pP by 1.1–2.7 s, sP by 0.9–4.1 s; most under the Hindu Kush,
//!   where the bounce points lie in mountains 3–5 km high over a crust
//!   about 60–70 km thick), and the depths come out 4–19 km deeper than
//!   the catalogues'. sP shows it as much as pP, and all four sources are
//!   under land, so neither weighing sP over pP nor leaving out pP where
//!   it bounces under water would remove it. The
//!   correction (Engdahl et al. 1998; the ISC-EHB bulletin) needs each
//!   bounce point's topography, bathymetry and crust, which QuakeNeko does
//!   not bundle.
//! - **Source duration**: a large event's rupture (tens of seconds above
//!   M 7) smears P and its depth phases into each other; the method works
//!   best for M 5–7, where the source lasts a few seconds. Because P's
//!   pulse is kept out of the search, depth phases arriving within it are
//!   lost: for an M 6.4 that hides depths to about 20–30 km, and none of
//!   the five shallow validation events (M 6.3–6.5, 15–29 km) resolved.
//! - **Very shallow foci** (< ~5 km): pP and sP arrive within the P pulse
//!   (pP − P < 1.5 s) and cannot be told from it.
//! - **Few stations**: a stack of few stations reaches a high contrast by
//!   chance; at least 15 are required.
//!
//! References: Murphy, J. R. & Barker, B. W. (2006), Improved focal-depth
//! determination through automated identification of the seismic depth
//! phases pP and sP, *BSSA* 96(4A), 1213–1229; Craig, T. J. (2019),
//! Accurate depth determination for moderate-magnitude earthquakes using
//! global teleseismic data, *JGR Solid Earth* 124, 1759–1780,
//! doi:10.1029/2018JB016902; Bondár, I. & Storchak, D. (2011), Improved
//! location procedures at the International Seismological Centre, *GJI*
//! 186, 1220–1244; Engdahl, E. R., van der Hilst, R. & Buland, R. (1998),
//! Global teleseismic earthquake relocation with improved travel times and
//! procedures for depth determination, *BSSA* 88(3), 722–743; Kennett,
//! B. L. N., Engdahl, E. R. & Buland, R. (1995), Constraints on seismic
//! velocities in the Earth from traveltimes, *GJI* 122, 108–124 (AK135).

use std::ops::Range;

use qn_core::{Epoch, Trace, geo};
use qn_dsp::{
    Band, DspError, TaperKind, butter, demean, detrend_linear, envelope, sosfiltfilt, taper,
};
use qn_velocity::{DepthPhase, DepthPhaseTable};
use serde::{Deserialize, Serialize};

/// Why a station is not used, or the configuration is not usable.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum DepthPhaseError {
    /// The station lies outside [`DepthPhaseConfig::delta_deg`].
    #[error("{delta_deg:.1}° from the epicentre, outside the distances used")]
    OutOfRange {
        /// Its distance, degrees.
        delta_deg: f64,
    },
    /// The record is sampled below [`DepthPhaseConfig::min_rate_hz`].
    #[error("sampled at {rate_hz} Hz, below the lowest rate used")]
    LowRate {
        /// Its sampling rate, Hz.
        rate_hz: f64,
    },
    /// The table predicts no depth phase at the station's distance.
    #[error("no depth phase predicted at {delta_deg:.1}°")]
    NoPrediction {
        /// Its distance, degrees.
        delta_deg: f64,
    },
    /// The record does not cover the window the measurement reads, or the
    /// P time is not finite.
    #[error("the record does not cover {from:.2}–{to:.2}")]
    NotCovered {
        /// The window's start, epoch s.
        from: Epoch,
        /// The window's end, epoch s.
        to: Epoch,
    },
    /// The window holds non-finite samples (a gap).
    #[error("the window holds a gap")]
    Gap,
    /// P's signal-to-noise ratio is below [`DepthPhaseConfig::min_snr`].
    #[error("P signal-to-noise ratio {snr:.2} below the gate")]
    LowSnr {
        /// The ratio measured (0 when the noise is nil or not finite).
        snr: f64,
    },
    /// The filter could not be designed or run on the record.
    #[error(transparent)]
    Dsp(#[from] DspError),
    /// A setting is out of its range.
    #[error("invalid setting {name}: {reason}")]
    InvalidConfig {
        /// The setting.
        name: &'static str,
        /// What is wrong with it.
        reason: String,
    },
}

/// The settings of [`measure_depth`]. Every default is a decision of the
/// method (module docs); each field says why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DepthPhaseConfig {
    /// Stations from the first to the second of these distances from the
    /// epicentre, degrees. Default 25–95°: nearer, the upper-mantle
    /// triplications put several P branches into the first seconds and pP
    /// is blank or unstable where it first appears beneath the 410 and
    /// 660 km discontinuities; farther, P diffracts along the core (Craig
    /// 2019 uses 30–90°; Engdahl et al. 1998 read depth phases from 25°).
    pub delta_deg: (f64, f64),
    /// The lowest sampling rate used, Hz. Default 10: the band reaches
    /// 3 Hz, and a 0.4 s tolerance window must hold several samples.
    pub min_rate_hz: f64,
    /// The window read starts this long before P, s. Default 30 (the
    /// noise window and the first LTA).
    pub pre_p_s: f64,
    /// … and ends this long after the station's largest predicted delay
    /// (sP − P at the deepest candidate), s. Default 10: the last STA and
    /// the taper.
    pub post_s: f64,
    /// Cosine (Hann) taper at each end, fraction of the window. Default
    /// 0.05.
    pub taper_fraction: f64,
    /// Band-pass corners, Hz. Default 0.7–3: pP − P is only 3–4 s at 10 km,
    /// so shallow foci need periods of 1 s or less to part pP from P
    /// (Craig 2019 filters at 0.7–3 Hz for the same reason); below 0.7 Hz
    /// the microseism dominates.
    pub band_hz: (f64, f64),
    /// Butterworth order, applied forwards and backwards (zero phase: an
    /// arrival's energy stays where it is). Default 4.
    pub order: usize,
    /// The noise window, from the first to the second of these before P, s.
    /// Default (30, 2): the median envelope there is the noise level.
    pub noise_s: (f64, f64),
    /// P's amplitude window, s from P (negative before). Default
    /// (−0.5, 3): the envelope's maximum there is P's amplitude.
    pub p_window_s: (f64, f64),
    /// The lowest P signal-to-noise ratio kept. Default 3: below it the P
    /// coda's depth phases, a fraction of P, are lost in the noise.
    pub min_snr: f64,
    /// STA window, s, centred on the sample. Default 1: about one period
    /// of the band's centre, the length of a depth-phase pulse of an
    /// M 5–6.5 event.
    pub sta_s: f64,
    /// LTA window, s, ending where the STA window starts and never reaching
    /// back before P's pulse ends (module docs). Default 8: long enough to
    /// average the coda, short enough to follow its decay.
    pub lta_s: f64,
    /// The LTA needs at least this many seconds of the coda after P's
    /// pulse, s. Default 1.
    pub min_lta_s: f64,
    /// P's pulse is taken to end at most this long after its energy peak,
    /// s. Default 20.
    pub max_pulse_s: f64,
    /// The delays are measured from P's energy peak, the largest STA of the
    /// squared envelope between the first and the second of these from the
    /// P onset, s. Default (−0.5, 1.5): P measured as its depth phases are
    /// (module docs); the window ends where the depth-phase search starts.
    /// Equal values measure from the onset shifted by that value (to half a
    /// sample).
    pub p_align_s: (f64, f64),
    /// The depth-phase search starts this long after P, s. Default 1.5:
    /// earlier is the P pulse itself.
    pub search_start_s: f64,
    /// … and ends this long after the station's largest predicted delay,
    /// s. Default 2.
    pub search_end_s: f64,
    /// The shallowest candidate depth, km. Default 0.
    pub min_depth_km: f64,
    /// The deepest candidate depth, km. Default 700 (the table's end and
    /// the deepest earthquakes).
    pub max_depth_km: f64,
    /// The candidate depths' spacing, km. Default 1.
    pub depth_step_km: f64,
    /// A phase window reaches at least this far either side of the
    /// predicted delay, s. Default 0.4: picking and sampling scatter.
    pub tol_min_s: f64,
    /// … and at least this fraction of the delay. Default 0.03: the
    /// model's error grows with the path in the mantle (a few per cent:
    /// Engdahl et al. 1998; Craig 2019).
    pub tol_fraction: f64,
    /// A phase predicted earlier than this after P scores nothing, s.
    /// Default 1.5: it would lie inside the P pulse.
    pub min_delay_s: f64,
    /// The fewest stations a depth is measured from. Default 15 (5 in the
    /// method's first form): a stack of few stations reaches a high
    /// contrast by chance. On real noise (`tests/depth_phase_real.rs`) the
    /// SNR gate passed 6–12 of 33–39 stations, and those stacks reached
    /// contrasts of 2.0–3.4; one, of 6 stations, resolved a depth
    /// (397 ± 193 km). With the gate off, 28–38 stations, the contrast
    /// stayed below 1.65 but once, on a stack of 0.14. The real events
    /// resolved used 24–37 stations.
    pub min_stations: usize,
    /// The peak must reach this multiple of the stack's background at its
    /// depth. Default 2.0 (1.6 in the method's first form, against the
    /// median over all depths): against the local background, 1.6 let 2 of
    /// 40 synthetic noise-only networks of 12 stations through, 2.0 none;
    /// the resolved real events reach 2.1–2.7, real noise on 15 or more
    /// stations stays below 1.65 but once, on a stack of 0.14 (refused by
    /// `min_peak`).
    pub min_contrast: f64,
    /// The background of the stack at depth `h` is its median over the
    /// depths within this many km of `h` …  Default 10.
    pub background_km: f64,
    /// … or this fraction of `h`, whichever is larger. Default 0.5: the
    /// tolerance windows widen in proportion to the delays, which grow
    /// about in proportion to the depth, and with them the stack's level
    /// on noise (from about 0.25 at 100 km to 0.5 at 600 km on the
    /// synthetic noise of `tests/depth_phase.rs`).
    pub background_fraction: f64,
    /// The peak must reach this stack value (each station contributes at
    /// most 1). Default 0.3 (0.35 in the method's first form): the
    /// intermediate real events Bucaramanga 2015 and Hindu Kush 2015 peak
    /// at 0.34 and 0.33.
    pub min_peak: f64,
    /// A phase counts as seen at a station when its `A` reaches this; also
    /// the threshold of the observed delays. Default 0.3.
    pub phase_amplitude: f64,
    /// At the peak, at least this fraction of the stations must see both
    /// pP and sP. Default 0.2 (0.4 in the method's first form): source
    /// complexity shows one phase at a time (both at no more than 8 % of
    /// the stations for subevents 3–25 s after P), but real radiation
    /// patterns put pP or sP near a node at many stations: the resolved
    /// real events show both at 21–32 % of their stations. Noise is told
    /// apart by the contrast and the station count, not by this.
    pub min_pair_fraction: f64,
    /// Another peak is looked for beyond this many km from the depth …
    /// Default 10.
    pub separation_km: f64,
    /// … or this fraction of the depth, whichever is larger. Default 0.2.
    pub separation_fraction: f64,
    /// … and makes the depth ambiguous when it reaches this fraction of the
    /// peak. Default 0.85.
    pub max_second_ratio: f64,
    /// The smallest uncertainty reported, km. Default 2: the grid and the
    /// model.
    pub min_uncertainty_km: f64,
    /// A depth more uncertain than this, km, is not resolved: the stations
    /// do not agree on it (∞: no limit). Default 30: the real events
    /// resolved had 3–12 km, the synthetic 600 km source 21 km (the plateau
    /// of the deepest windows); the noise network that resolved with 6
    /// stations, ±193 km.
    pub max_uncertainty_km: f64,
    /// The peak's extent (centre and half-width) is where the stack's
    /// excess over its background stays at this fraction of its maximum.
    /// Default 0.9.
    pub peak_level: f64,
    /// Bootstrap resamples of the stations for the uncertainty. Default
    /// 200 (0: none).
    pub bootstrap: usize,
    /// The bootstrap's seed. A fixed default: the same input always gives
    /// the same answer.
    pub seed: u64,
}

impl Default for DepthPhaseConfig {
    fn default() -> Self {
        Self {
            delta_deg: (25.0, 95.0),
            min_rate_hz: 10.0,
            pre_p_s: 30.0,
            post_s: 10.0,
            taper_fraction: 0.05,
            band_hz: (0.7, 3.0),
            order: 4,
            noise_s: (30.0, 2.0),
            p_window_s: (-0.5, 3.0),
            min_snr: 3.0,
            sta_s: 1.0,
            lta_s: 8.0,
            min_lta_s: 1.0,
            max_pulse_s: 20.0,
            p_align_s: (-0.5, 1.5),
            search_start_s: 1.5,
            search_end_s: 2.0,
            min_depth_km: 0.0,
            max_depth_km: 700.0,
            depth_step_km: 1.0,
            tol_min_s: 0.4,
            tol_fraction: 0.03,
            min_delay_s: 1.5,
            min_stations: 15,
            min_contrast: 2.0,
            background_km: 10.0,
            background_fraction: 0.5,
            min_peak: 0.3,
            phase_amplitude: 0.3,
            min_pair_fraction: 0.2,
            separation_km: 10.0,
            separation_fraction: 0.2,
            max_second_ratio: 0.85,
            min_uncertainty_km: 2.0,
            max_uncertainty_km: 30.0,
            peak_level: 0.9,
            bootstrap: 200,
            seed: 0x5EED_DE97_4F4A_5E00,
        }
    }
}

impl DepthPhaseConfig {
    /// Checks that every setting is in its range.
    pub fn validate(&self) -> Result<(), DepthPhaseError> {
        let bad = |name: &'static str, reason: &str| {
            Err(DepthPhaseError::InvalidConfig {
                name,
                reason: reason.to_string(),
            })
        };
        let finite = |v: &[f64]| v.iter().all(|x| x.is_finite());
        let (d0, d1) = self.delta_deg;
        if !(finite(&[d0, d1]) && d0 >= 0.0 && d1 > d0) {
            return bad("delta_deg", "needs 0 ≤ first < second");
        }
        if !(self.min_rate_hz.is_finite() && self.min_rate_hz > 0.0) {
            return bad("min_rate_hz", "must be finite and > 0");
        }
        let (f0, f1) = self.band_hz;
        if !(finite(&[f0, f1]) && f0 > 0.0 && f1 > f0) {
            return bad("band_hz", "needs 0 < low < high");
        }
        if self.order == 0 {
            return bad("order", "must be ≥ 1");
        }
        if !(self.taper_fraction.is_finite() && (0.0..=0.5).contains(&self.taper_fraction)) {
            return bad("taper_fraction", "must be in [0, 0.5]");
        }
        let (n0, n1) = self.noise_s;
        if !(finite(&[n0, n1, self.pre_p_s]) && n0 > n1 && n1 >= 0.0 && n0 <= self.pre_p_s) {
            return bad("noise_s", "needs pre_p_s ≥ first > second ≥ 0");
        }
        let (p0, p1) = self.p_window_s;
        if !(finite(&[p0, p1]) && p1 > p0 && -p0 <= self.pre_p_s) {
            return bad("p_window_s", "needs first < second, inside the window");
        }
        if !(self.sta_s.is_finite()
            && self.sta_s > 0.0
            && self.lta_s.is_finite()
            && self.lta_s > 0.0)
        {
            return bad("sta_s/lta_s", "must be finite and > 0");
        }
        let (a0, a1) = self.p_align_s;
        if !(finite(&[a0, a1]) && a1 >= a0 && -a0 <= self.pre_p_s) {
            return bad("p_align_s", "needs first ≤ second, inside the window");
        }
        if !(finite(&[self.search_start_s, self.search_end_s, self.post_s])
            && self.search_start_s >= 0.0
            && self.search_end_s >= 0.0
            && self.post_s >= self.search_end_s)
        {
            return bad(
                "search",
                "needs search_start_s ≥ 0 and post_s ≥ search_end_s ≥ 0",
            );
        }
        if !(finite(&[self.min_depth_km, self.max_depth_km, self.depth_step_km])
            && self.depth_step_km > 0.0
            && self.max_depth_km >= self.min_depth_km
            && (self.max_depth_km - self.min_depth_km) / self.depth_step_km < 1e6)
        {
            return bad("depths", "needs min ≤ max and a step > 0");
        }
        if !(finite(&[self.tol_min_s, self.tol_fraction])
            && self.tol_min_s > 0.0
            && self.tol_fraction >= 0.0)
        {
            return bad("tolerance", "needs tol_min_s > 0 and tol_fraction ≥ 0");
        }
        if !(self.peak_level.is_finite() && self.peak_level > 0.0 && self.peak_level <= 1.0) {
            return bad("peak_level", "must be in (0, 1]");
        }
        if self.min_stations == 0 {
            return bad("min_stations", "must be ≥ 1");
        }
        if self.max_uncertainty_km.is_nan() || self.max_uncertainty_km <= 0.0 {
            return bad("max_uncertainty_km", "must be > 0 (∞: no limit)");
        }
        let others = [
            self.min_delay_s,
            self.min_contrast,
            self.background_km,
            self.background_fraction,
            self.min_peak,
            self.phase_amplitude,
            self.min_pair_fraction,
            self.separation_km,
            self.separation_fraction,
            self.max_second_ratio,
            self.min_uncertainty_km,
            self.min_snr,
        ];
        if !others.iter().all(|v| v.is_finite() && *v >= 0.0) {
            return bad("thresholds", "must be finite and ≥ 0");
        }
        Ok(())
    }

    /// The candidate depths, km: `min_depth_km` to `max_depth_km` every
    /// `depth_step_km`.
    pub fn depths_km(&self) -> Vec<f64> {
        let n = ((self.max_depth_km - self.min_depth_km) / self.depth_step_km + 1e-9).floor();
        let n = if n.is_finite() && n >= 0.0 {
            n as usize
        } else {
            0
        };
        (0..=n)
            .map(|k| self.min_depth_km + k as f64 * self.depth_step_km)
            .collect()
    }

    /// The tolerance of a phase window round a predicted delay `d`, s.
    fn tolerance(&self, d: f64) -> f64 {
        self.tol_min_s.max(self.tol_fraction * d)
    }
}

/// The longest delay after P of a depth phase [`measure_depth`] searches
/// with the default settings, s: sP − P from a source 700 km deep at 95° in
/// the bundled AK135 table, 214.83 s, rounded up. [`max_delay_s`] computes
/// it from a table; a test pins the two together. A planner that has no
/// table at hand (a fetch planned on the engine's thread) asks for
/// [`record_span`] with it.
pub const MAX_DELAY_S: f64 = 214.9;

/// The longest delay after P of a depth phase `table` predicts over
/// `cfg`'s distances and candidate depths, s: how long after P the record
/// of the farthest station must reach for the deepest candidate. `None`
/// when the table predicts none there. The table interpolates bilinearly,
/// so its distance nodes within the range and the range's two ends cover
/// every maximum.
pub fn max_delay_s(table: &DepthPhaseTable, cfg: &DepthPhaseConfig) -> Option<f64> {
    let (d0, d1) = cfg.delta_deg;
    let mut deltas: Vec<f64> = table
        .distances_deg()
        .into_iter()
        .filter(|d| *d > d0 && *d < d1)
        .collect();
    deltas.extend([d0, d1]);
    let depths = cfg.depths_km();
    deltas
        .iter()
        .flat_map(|&delta| depths.iter().map(move |&h| (delta, h)))
        .flat_map(|(delta, h)| predicted_delays(table, delta, h))
        .flatten()
        .filter(|d| d.is_finite())
        .reduce(f64::max)
}

/// The record a station needs for [`measure_depth`] round its P at
/// `p_time` (module docs, step 1): from [`DepthPhaseConfig::pre_p_s`]
/// before P to `max_delay_s` (the longest predicted delay:
/// [`max_delay_s`], or [`MAX_DELAY_S`] with the default settings) and
/// [`DepthPhaseConfig::post_s`] after it.
pub fn record_span(p_time: Epoch, max_delay_s: f64, cfg: &DepthPhaseConfig) -> (Epoch, Epoch) {
    (p_time - cfg.pre_p_s, p_time + max_delay_s + cfg.post_s)
}

/// One station's input: its vertical record and observed P onset.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthPhaseInput {
    /// The station's code (`NET.STA`), echoed in the result.
    pub code: String,
    /// Latitude, degrees.
    pub lat: f64,
    /// Longitude, degrees.
    pub lon: f64,
    /// The vertical record (any unit; each station is normalised).
    pub trace: Trace,
    /// The observed P onset, epoch s.
    pub p_time: Epoch,
}

/// A station that passed the selection and the SNR gate
/// ([`check_station`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StationCheck {
    /// Its distance from the epicentre, degrees.
    pub delta_deg: f64,
    /// P's signal-to-noise ratio (envelope maximum over noise median).
    pub snr: f64,
}

/// A station's observed depth phases at the measured depth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StationDepthPhases {
    /// The station's code.
    pub code: String,
    /// Its distance from the epicentre, degrees.
    pub delta_deg: f64,
    /// pP − P observed, s: the peak of the characteristic function in the
    /// pP window, when it reaches [`DepthPhaseConfig::phase_amplitude`].
    pub pp_delay_obs: Option<f64>,
    /// sP − P observed, s, likewise.
    pub sp_delay_obs: Option<f64>,
}

/// A measured depth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DepthPhaseResult {
    /// The focal depth, km: the centre of the stack's peak.
    pub depth_km: f64,
    /// Its uncertainty, km (module docs, step 6).
    pub uncertainty_km: f64,
    /// The stations stacked.
    pub n_stations: usize,
    /// The stack at the depth (0–1).
    pub peak: f64,
    /// The stack at the depth over its background there (infinite when
    /// the background is 0).
    pub contrast: f64,
    /// The fraction of the stations showing both pP and sP at the depth.
    pub pair_fraction: f64,
    /// The stations stacked, with their observed delays.
    pub stations: Vec<StationDepthPhases>,
}

/// The stack's best peak and what the decision reads there (module docs,
/// step 6), resolved or not.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StackPeak {
    /// The best depth, km.
    pub depth_km: f64,
    /// The stations stacked.
    pub n_stations: usize,
    /// The stack there (0–1).
    pub peak: f64,
    /// The stack there over its background.
    pub contrast: f64,
    /// The fraction of the stations showing both pP and sP there.
    pub pair_fraction: f64,
    /// The highest other peak of the excess beyond the separation, over
    /// the best one's excess (0 when there is none).
    pub second_ratio: f64,
}

/// Why no depth was measured.
#[derive(Clone, Debug, PartialEq)]
pub enum Unresolved {
    /// The configuration is not usable.
    InvalidConfig(DepthPhaseError),
    /// Fewer than [`DepthPhaseConfig::min_stations`] stations passed the
    /// selection and the SNR gate.
    TooFewStations {
        /// The stations that did.
        n: usize,
    },
    /// The stack has no peak high enough above its background.
    NoCoherentPeak(StackPeak),
    /// Too few stations see both pP and sP at the best depth: one arrival
    /// at a constant delay (source complexity), not a depth phase pair.
    UnpairedPhases(StackPeak),
    /// Another peak, far from the best, is nearly as high.
    Ambiguous {
        /// The best peak.
        best: StackPeak,
        /// The other peak's depth, km.
        second_km: f64,
    },
    /// The depth's uncertainty exceeds
    /// [`DepthPhaseConfig::max_uncertainty_km`]: the stations do not agree.
    Unstable {
        /// The best peak.
        best: StackPeak,
        /// The uncertainty, km.
        uncertainty_km: f64,
    },
}

/// What [`measure_depth`] found.
#[derive(Clone, Debug, PartialEq)]
pub enum DepthPhaseOutcome {
    /// A depth.
    Resolved(DepthPhaseResult),
    /// No depth, and why.
    Unresolved {
        /// Why.
        reason: Unresolved,
    },
}

impl DepthPhaseOutcome {
    /// The result, when resolved.
    pub fn resolved(&self) -> Option<&DepthPhaseResult> {
        match self {
            Self::Resolved(r) => Some(r),
            Self::Unresolved { .. } => None,
        }
    }

    /// The stack's best peak, resolved or not (`None` when there was no
    /// stack: too few stations or an invalid configuration). The
    /// `second_ratio` of a resolved depth is not kept: 0.
    pub fn stack_peak(&self) -> Option<StackPeak> {
        match self {
            Self::Resolved(r) => Some(StackPeak {
                depth_km: r.depth_km,
                n_stations: r.n_stations,
                peak: r.peak,
                contrast: r.contrast,
                pair_fraction: r.pair_fraction,
                second_ratio: 0.0,
            }),
            Self::Unresolved { reason } => match reason {
                Unresolved::NoCoherentPeak(p) | Unresolved::UnpairedPhases(p) => Some(*p),
                Unresolved::Ambiguous { best, .. } | Unresolved::Unstable { best, .. } => {
                    Some(*best)
                }
                Unresolved::InvalidConfig(_) | Unresolved::TooFewStations { .. } => None,
            },
        }
    }
}

/// A station ready to stack: its characteristic function over the search
/// window and its predicted delays at each candidate depth.
struct Prepared {
    code: String,
    delta_deg: f64,
    snr: f64,
    rate: f64,
    /// Seconds after the aligned P of `cf[0]`.
    tau0: f64,
    /// The normalised characteristic function over the search window.
    cf: Vec<f64>,
    /// Whether each sample of `cf` is a peak ([`peaks`]).
    peaks: Vec<bool>,
    /// Per candidate depth, the usable (pP, sP) delays, s.
    delays: Vec<[Option<f64>; 2]>,
}

impl Prepared {
    /// The highest peak of `c` (the largest value over half an STA either
    /// side, [`peaks`]) within the tolerance of delay `d`, inside the search window, and its
    /// fractional sample index; `None` when the window holds no peak.
    ///
    /// A peak, not the window's largest sample: a single arrival's
    /// characteristic function is about 2 s wide (the 1 s STA), and at
    /// shallow depths pP and sP are only 1–2 s apart, so the largest sample
    /// of the pP window may be the rising flank of an arrival sitting in the
    /// sP window. A subevent 3–5 s after P then reads as a pP–sP pair at
    /// 8–12 km; counting peaks only, it shows one phase, as it should.
    fn window_max(&self, d: f64, cfg: &DepthPhaseConfig) -> Option<(f64, f64)> {
        let tol = cfg.tolerance(d);
        let lo = ((d - tol - self.tau0) * self.rate - 1e-9).ceil().max(0.0);
        let hi = ((d + tol - self.tau0) * self.rate + 1e-9).floor();
        let hi = hi.min(self.cf.len() as f64 - 1.0);
        if lo.is_nan() || hi.is_nan() || lo > hi {
            return None;
        }
        let c = &self.cf;
        let best = (lo as usize..=hi as usize)
            .filter(|&i| self.peaks[i])
            .max_by(|&a, &b| c[a].total_cmp(&c[b]).then(b.cmp(&a)))?;
        Some((c[best], refine_peak(c, best)))
    }

    /// `A` of both phases for delays `ds` (`None` for an unusable phase).
    fn amplitudes(&self, ds: [Option<f64>; 2], cfg: &DepthPhaseConfig) -> [Option<f64>; 2] {
        ds.map(|d| d.and_then(|d| self.window_max(d, cfg).map(|(a, _)| a)))
    }
}

/// The station score at one depth: `½·(A_pP + A_sP)`, an unusable phase 0.
fn score(a: [Option<f64>; 2]) -> f64 {
    0.5 * (a[0].unwrap_or(0.0) + a[1].unwrap_or(0.0))
}

/// The fractional index of the peak at `i` by a parabola through it and
/// its neighbours (at most half a sample either way).
fn refine_peak(y: &[f64], i: usize) -> f64 {
    if i == 0 || i + 1 >= y.len() {
        return i as f64;
    }
    let (a, b, c) = (y[i - 1], y[i], y[i + 1]);
    let den = a - 2.0 * b + c;
    if den < 0.0 {
        i as f64 + (0.5 * (a - c) / den).clamp(-0.5, 0.5)
    } else {
        i as f64
    }
}

/// The predicted (pP − P, sP − P) at `delta_deg` from a source `depth_km`
/// deep, each `None` where the table has no such phase.
fn predicted_delays(table: &DepthPhaseTable, delta_deg: f64, depth_km: f64) -> [Option<f64>; 2] {
    let Some(p) = table.time(DepthPhase::P, delta_deg, depth_km) else {
        return [None, None];
    };
    [DepthPhase::pP, DepthPhase::sP].map(|ph| table.time(ph, delta_deg, depth_km).map(|t| t - p))
}

/// The delays a stack may use: predicted and not inside the P pulse.
fn usable(ds: [Option<f64>; 2], cfg: &DepthPhaseConfig) -> [Option<f64>; 2] {
    ds.map(|d| d.filter(|&d| d.is_finite() && d >= cfg.min_delay_s))
}

fn median(v: &[f64]) -> f64 {
    let mut v: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    v.sort_by(f64::total_cmp);
    median_sorted(&v)
}

fn median_sorted(v: &[f64]) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let m = v.len() / 2;
    if v.len().is_multiple_of(2) {
        0.5 * (v[m - 1] + v[m])
    } else {
        v[m]
    }
}

/// The `p` quantile (0–1) of sorted `v`, linear between order statistics.
fn quantile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let x = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let i = x.floor() as usize;
    let j = (i + 1).min(sorted.len() - 1);
    sorted[i] + (sorted[j] - sorted[i]) * (x - i as f64)
}

/// SplitMix64 (Steele, Lea & Flood 2014): a small, fast, deterministic
/// generator for the bootstrap.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A uniform index below `n` (≥ 1).
    fn below(&mut self, n: usize) -> usize {
        // Lemire's multiply-shift: unbiased enough for a bootstrap.
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }
}

/// The peak of a stack `s` over depths `h`: the argmax and the contiguous
/// range round it where `s` stays at `level` of the maximum, its edges
/// interpolated. Returns (argmax index, centre km, half-width km).
fn peak_extent(s: &[f64], h: &[f64], level: f64) -> (usize, f64, f64) {
    let mut k = 0;
    for (i, &v) in s.iter().enumerate() {
        if v > s[k] {
            k = i;
        }
    }
    let cut = level * s[k];
    let edge = |inside: usize, outside: usize| {
        let (a, b) = (s[outside], s[inside]);
        let f = if b > a { (cut - a) / (b - a) } else { 1.0 };
        h[outside] + (h[inside] - h[outside]) * f.clamp(0.0, 1.0)
    };
    let mut l = k;
    while l > 0 && s[l - 1] >= cut {
        l -= 1;
    }
    let mut r = k;
    while r + 1 < s.len() && s[r + 1] >= cut {
        r += 1;
    }
    let left = if l > 0 { edge(l, l - 1) } else { h[0] };
    let right = if r + 1 < s.len() {
        edge(r, r + 1)
    } else {
        h[s.len() - 1]
    };
    (k, 0.5 * (left + right), 0.5 * (right - left))
}

/// The LTA's window moves in steps of this many seconds (its median is
/// computed once a step): a tenth of the STA, far below the tolerance.
const LTA_STRIDE_S: f64 = 0.1;

/// A station's characteristic function before its normalisation.
struct Characteristic {
    /// P's energy peak, fractional sample.
    i_ref: f64,
    /// The first sample where the function is defined.
    i_first: usize,
    /// `max(ratio − 1, 0)` at every sample; 0 where it is not defined.
    c: Vec<f64>,
}

/// The characteristic function of the squared envelope `e2` (module docs,
/// step 4), with an STA of `nsta` samples centred on each sample:
///
/// - P's energy peak is the STA's maximum between the samples `align`;
/// - P's pulse ends at the first sample after that peak whose STA falls
///   below the mean of the `nlta` samples before its STA window (at most
///   `max_pulse` samples after the peak);
/// - the LTA is the median of the `nlta` samples before the STA window,
///   over ln 2, but never reaching back before the pulse's end; with fewer
///   than `min_lta` samples there, the function is not defined. The
///   window's end moves on a grid of `stride` samples (never into the STA
///   window).
fn characteristic(
    e2: &[f64],
    align: (usize, usize),
    (nsta, nlta, min_lta): (usize, usize, usize),
    max_pulse: usize,
    stride: usize,
) -> Characteristic {
    let len = e2.len();
    let mut cum = Vec::with_capacity(len + 1);
    cum.push(0.0);
    for v in e2 {
        cum.push(cum[cum.len() - 1] + v);
    }
    let half = nsta / 2;
    let sta = |i: usize| -> Option<f64> {
        let s0 = i.checked_sub(half)?;
        (s0 + nsta <= len).then(|| (cum[s0 + nsta] - cum[s0]) / nsta as f64)
    };
    let (a0, a1) = (align.0.min(len - 1), align.1.min(len - 1));
    let mut k = a0;
    for i in a0..=a1 {
        if sta(i).unwrap_or(f64::NEG_INFINITY) > sta(k).unwrap_or(f64::NEG_INFINITY) {
            k = i;
        }
    }
    let i_ref = match (k.checked_sub(1).and_then(sta), sta(k), sta(k + 1)) {
        (Some(a), Some(b), Some(c)) => refine_peak(&[a, b, c], 1) - 1.0 + k as f64,
        _ => k as f64,
    };
    let limit = (k + max_pulse).min(len);
    let i_end = (k + 1..limit)
        .find(|&i| {
            let Some(v) = sta(i) else { return false };
            let s0 = i - half;
            s0 >= nlta && v < (cum[s0] - cum[s0 - nlta]) / nlta as f64
        })
        .unwrap_or(limit);
    let mut buf = Vec::with_capacity(nlta);
    let (mut block, mut lta) = (usize::MAX, 0.0);
    let mut i_first = len;
    let c = (0..len)
        .map(|i| {
            let Some(v) = sta(i) else { return 0.0 };
            let end = (i - half) / stride * stride;
            let start = end.saturating_sub(nlta).max(i_end);
            if end < start + min_lta.max(1) {
                return 0.0;
            }
            i_first = i_first.min(i);
            if end != block {
                block = end;
                buf.clear();
                buf.extend_from_slice(&e2[start..end]);
                let m = buf.len() / 2;
                buf.select_nth_unstable_by(m, f64::total_cmp);
                lta = buf[m] / std::f64::consts::LN_2;
            }
            if lta > 0.0 {
                (v / lta - 1.0).max(0.0)
            } else {
                0.0
            }
        })
        .collect();
    Characteristic { i_ref, i_first, c }
}

/// The depths each depth of `h` takes its background from: those within
/// `max(background_km, background_fraction·h)` of it, as index ranges.
fn background_ranges(h: &[f64], cfg: &DepthPhaseConfig) -> Vec<Range<usize>> {
    h.iter()
        .map(|&hk| {
            let w = cfg.background_km.max(cfg.background_fraction * hk);
            h.partition_point(|&x| x < hk - w)..h.partition_point(|&x| x <= hk + w)
        })
        .collect()
}

/// The stack `s` less its background: at each depth the median of its
/// finite values over that depth's range ([`background_ranges`]). One
/// sorted window slides over the stack, so a depth costs the values that
/// enter and leave its range, not a sort of all of it.
fn excess_over_background(s: &[f64], ranges: &[Range<usize>]) -> Vec<f64> {
    let mut window: Vec<f64> = Vec::with_capacity(s.len());
    let (mut lo, mut hi) = (0, 0);
    let place = |window: &[f64], v: f64| window.partition_point(|x| x.total_cmp(&v).is_lt());
    let finite = |r: Range<usize>| s[r].iter().copied().filter(|v| v.is_finite());
    s.iter()
        .zip(ranges)
        .map(|(&sk, r)| {
            // Grown before it is cut, so that what leaves is always there.
            for v in finite(hi..r.end.max(hi)).chain(finite(r.start.min(lo)..lo)) {
                window.insert(place(&window, v), v);
            }
            for v in finite(lo.min(r.start)..r.start).chain(finite(r.end..hi.max(r.end))) {
                window.remove(place(&window, v));
            }
            (lo, hi) = (r.start, r.end);
            sk - median_sorted(&window)
        })
        .collect()
}

/// Which samples of `c` are peaks: the largest value over the `half`
/// samples either side, all of them at or after `first` (where `c` is
/// defined) and inside `c`. A one-sample local maximum is not enough: the
/// LTA moves in steps, which leave small dips on an arrival's flanks.
fn peaks(c: &[f64], first: usize, half: usize) -> Vec<bool> {
    (0..c.len())
        .map(|i| {
            i >= first + half
                && i + half < c.len()
                && c[i - half..=i + half].iter().all(|&v| v <= c[i])
        })
        .collect()
}

/// Selects, filters and gates one station and computes its characteristic
/// function (module docs, steps 1–4).
fn prepare(
    epicentre: (f64, f64),
    input: &DepthPhaseInput,
    table: &DepthPhaseTable,
    cfg: &DepthPhaseConfig,
    depths: &[f64],
) -> Result<Prepared, DepthPhaseError> {
    let delta_deg = geo::distance_deg(epicentre.0, epicentre.1, input.lat, input.lon);
    if !(delta_deg >= cfg.delta_deg.0 && delta_deg <= cfg.delta_deg.1) {
        return Err(DepthPhaseError::OutOfRange { delta_deg });
    }
    let tr = &input.trace;
    let rate = tr.rate;
    if !(rate.is_finite() && rate >= cfg.min_rate_hz) {
        return Err(DepthPhaseError::LowRate { rate_hz: rate });
    }
    let predicted: Vec<[Option<f64>; 2]> = depths
        .iter()
        .map(|&h| predicted_delays(table, delta_deg, h))
        .collect();
    let max_delay = predicted
        .iter()
        .flatten()
        .flatten()
        .copied()
        .filter(|d| d.is_finite())
        .fold(f64::NEG_INFINITY, f64::max);
    if !max_delay.is_finite() {
        return Err(DepthPhaseError::NoPrediction { delta_deg });
    }
    let delays: Vec<[Option<f64>; 2]> = predicted.into_iter().map(|d| usable(d, cfg)).collect();

    // Step 1: the window, on the record's own samples.
    let p = input.p_time;
    let (from, to) = (p - cfg.pre_p_s, p + max_delay + cfg.post_s);
    let not_covered = DepthPhaseError::NotCovered { from, to };
    let (a, b) = ((from - tr.start) * rate, (to - tr.start) * rate);
    let n = tr.data.len() as f64;
    if !(a.is_finite() && b.is_finite() && a >= -0.5 && b <= n - 0.5) {
        return Err(not_covered);
    }
    let (a, b) = (
        a.round().max(0.0) as usize,
        (b.round() as usize).min(tr.data.len() - 1),
    );
    let mut x: Vec<f64> = tr
        .data
        .read(a..b + 1)
        .iter()
        .map(|&v| f64::from(v))
        .collect();
    if x.iter().any(|v| !v.is_finite()) {
        return Err(DepthPhaseError::Gap);
    }
    let w0 = tr.start + a as f64 / rate;

    // Step 2: filter, envelope.
    demean(&mut x);
    detrend_linear(&mut x);
    taper(&mut x, cfg.taper_fraction, TaperKind::Hann);
    let sos = butter(
        cfg.order,
        Band::Bandpass(cfg.band_hz.0, cfg.band_hz.1),
        rate,
    )?;
    sosfiltfilt(&sos, &mut x)?;
    let env = envelope(&x);
    let len = env.len();
    let at = |t: Epoch| ((t - w0) * rate).round().clamp(0.0, (len - 1) as f64) as usize;

    // Step 3: the SNR gate.
    let noise = median(&env[at(p - cfg.noise_s.0)..=at(p - cfg.noise_s.1)]);
    let amp = env[at(p + cfg.p_window_s.0)..=at(p + cfg.p_window_s.1)]
        .iter()
        .copied()
        .fold(0.0, f64::max);
    let snr = if noise.is_finite() && noise > 0.0 {
        amp / noise
    } else {
        0.0
    };
    if snr.is_nan() || snr < cfg.min_snr {
        return Err(DepthPhaseError::LowSnr { snr });
    }

    // Step 4: the characteristic function.
    let e2: Vec<f64> = env.iter().map(|e| e * e).collect();
    let n = |s: f64| ((s * rate).round() as usize).max(1);
    let ch = characteristic(
        &e2,
        (at(p + cfg.p_align_s.0), at(p + cfg.p_align_s.1)),
        (n(cfg.sta_s), n(cfg.lta_s), n(cfg.min_lta_s)),
        n(cfg.max_pulse_s),
        n(LTA_STRIDE_S),
    );
    let t_ref = w0 + ch.i_ref / rate;
    // The search starts where the function is defined (a peak needs a
    // defined sample before it).
    let s0 = (((t_ref + cfg.search_start_s - w0) * rate - 1e-9)
        .ceil()
        .max(0.0) as usize)
        .max(ch.i_first);
    let s1 =
        (((t_ref + max_delay + cfg.search_end_s - w0) * rate + 1e-9).floor() as usize).min(len - 1);
    if s0 > s1 {
        return Err(not_covered);
    }
    let is_peak = peaks(&ch.c, ch.i_first, n(cfg.sta_s) / 2);
    let peaks = is_peak[s0..=s1].to_vec();
    let mut cf: Vec<f64> = ch.c[s0..=s1].to_vec();
    let top = cf.iter().copied().fold(0.0, f64::max);
    if top > 0.0 {
        cf.iter_mut().for_each(|c| *c /= top);
    }
    Ok(Prepared {
        code: input.code.clone(),
        delta_deg,
        snr,
        rate,
        tau0: w0 + s0 as f64 / rate - t_ref,
        cf,
        peaks,
        delays,
    })
}

/// Whether `input` passes the selection and the SNR gate of
/// [`measure_depth`] (module docs, steps 1–3): its distance and P's SNR,
/// or why it is not used.
pub fn check_station(
    epicentre: (f64, f64),
    input: &DepthPhaseInput,
    table: &DepthPhaseTable,
    cfg: &DepthPhaseConfig,
) -> Result<StationCheck, DepthPhaseError> {
    cfg.validate()?;
    let p = prepare(epicentre, input, table, cfg, &cfg.depths_km())?;
    Ok(StationCheck {
        delta_deg: p.delta_deg,
        snr: p.snr,
    })
}

/// The focal depth of a source at `epicentre` (latitude, longitude) from
/// the depth phases on `stations`' vertical records (module docs).
pub fn measure_depth(
    epicentre: (f64, f64),
    stations: &[DepthPhaseInput],
    table: &DepthPhaseTable,
    cfg: &DepthPhaseConfig,
) -> DepthPhaseOutcome {
    let unresolved = |reason| DepthPhaseOutcome::Unresolved { reason };
    if let Err(e) = cfg.validate() {
        return unresolved(Unresolved::InvalidConfig(e));
    }
    let depths = cfg.depths_km();
    let used: Vec<Prepared> = stations
        .iter()
        .filter_map(|s| match prepare(epicentre, s, table, cfg, &depths) {
            Ok(p) => Some(p),
            Err(e) => {
                log::debug!("depth phases: {} not used: {e}", s.code);
                None
            }
        })
        .collect();
    let n = used.len();
    if n < cfg.min_stations {
        return unresolved(Unresolved::TooFewStations { n });
    }

    // Step 5: each station's score at each depth, and their mean.
    let scores: Vec<Vec<f64>> = used
        .iter()
        .map(|p| {
            p.delays
                .iter()
                .map(|&ds| score(p.amplitudes(ds, cfg)))
                .collect()
        })
        .collect();
    let mean = |pick: &mut dyn FnMut(usize) -> usize| -> Vec<f64> {
        let mut s = vec![0.0; depths.len()];
        for i in 0..n {
            for (sk, v) in s.iter_mut().zip(&scores[pick(i)]) {
                *sk += v;
            }
        }
        s.iter_mut().for_each(|v| *v /= n as f64);
        s
    };
    let stack = mean(&mut |i| i);

    // Step 6: the decision, on the stack's excess over its background.
    let ranges = background_ranges(&depths, cfg);
    let excess = excess_over_background(&stack, &ranges);
    let (k, depth_km, half_width) = peak_extent(&excess, &depths, cfg.peak_level);
    let peak = stack[k];
    let back = stack[k] - excess[k];
    let contrast = if back > 0.0 {
        peak / back
    } else if peak > 0.0 {
        f64::INFINITY
    } else {
        0.0
    };
    let at_depth: Vec<[Option<(f64, f64)>; 2]> = used
        .iter()
        .map(|p| {
            usable(predicted_delays(table, p.delta_deg, depth_km), cfg)
                .map(|d| d.and_then(|d| p.window_max(d, cfg)))
        })
        .collect();
    let seen = |a: &Option<(f64, f64)>| a.is_some_and(|(v, _)| v >= cfg.phase_amplitude);
    let paired = at_depth
        .iter()
        .filter(|a| seen(&a[0]) && seen(&a[1]))
        .count();
    let pair_fraction = paired as f64 / n as f64;
    let apart = cfg.separation_km.max(cfg.separation_fraction * depth_km);
    let last = excess.len() - 1;
    let second = (0..excess.len())
        .filter(|&j| (depths[j] - depth_km).abs() > apart && excess[j] > 0.0)
        .filter(|&j| {
            (j == 0 || excess[j] >= excess[j - 1]) && (j == last || excess[j] >= excess[j + 1])
        })
        .max_by(|&a, &b| excess[a].total_cmp(&excess[b]).then(b.cmp(&a)));
    let second_ratio = match second {
        Some(j) if excess[k] > 0.0 => excess[j] / excess[k],
        _ => 0.0,
    };
    let best = StackPeak {
        depth_km,
        n_stations: n,
        peak,
        contrast,
        pair_fraction,
        second_ratio,
    };
    if !(peak > 0.0 && peak >= cfg.min_peak && contrast >= cfg.min_contrast) {
        return unresolved(Unresolved::NoCoherentPeak(best));
    }
    if pair_fraction < cfg.min_pair_fraction {
        return unresolved(Unresolved::UnpairedPhases(best));
    }
    if let Some(j) = second
        && second_ratio >= cfg.max_second_ratio
    {
        return unresolved(Unresolved::Ambiguous {
            best,
            second_km: depths[j],
        });
    }

    // The uncertainty: the peak's width and the bootstrap's spread.
    let mut rng = SplitMix64(cfg.seed);
    let mut boot: Vec<f64> = (0..cfg.bootstrap)
        .map(|_| {
            let draw: Vec<usize> = (0..n).map(|_| rng.below(n)).collect();
            let s = mean(&mut |i| draw[i]);
            peak_extent(
                &excess_over_background(&s, &ranges),
                &depths,
                cfg.peak_level,
            )
            .1
        })
        .collect();
    boot.sort_by(f64::total_cmp);
    let spread = if boot.is_empty() {
        0.0
    } else {
        0.5 * (quantile(&boot, 0.84) - quantile(&boot, 0.16))
    };
    let uncertainty_km = cfg.min_uncertainty_km.max(half_width).max(spread);
    if uncertainty_km > cfg.max_uncertainty_km {
        return unresolved(Unresolved::Unstable {
            best,
            uncertainty_km,
        });
    }

    // Step 7: the observed delays.
    let stations = used
        .iter()
        .zip(&at_depth)
        .map(|(p, a)| {
            let obs = |a: &Option<(f64, f64)>| {
                a.filter(|(v, _)| *v >= cfg.phase_amplitude)
                    .map(|(_, i)| p.tau0 + i / p.rate)
            };
            StationDepthPhases {
                code: p.code.clone(),
                delta_deg: p.delta_deg,
                pp_delay_obs: obs(&a[0]),
                sp_delay_obs: obs(&a[1]),
            }
        })
        .collect();
    DepthPhaseOutcome::Resolved(DepthPhaseResult {
        depth_km,
        uncertainty_km,
        n_stations: n,
        peak,
        contrast,
        pair_fraction,
        stations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_extent_takes_the_middle_of_a_flat_top() {
        let h: Vec<f64> = (0..11).map(f64::from).collect();
        let s = [0.0, 0.1, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 0.1, 0.0];
        let (k, c, w) = peak_extent(&s, &h, 0.9);
        assert_eq!(k, 3);
        assert!((c - 5.0).abs() < 1e-12);
        // Edges at 2.8 and 7.2 (0.9 is 80 % of the way from 0.5 to 1.0).
        assert!((w - 2.2).abs() < 1e-12, "{w}");
        // At the grid's end the range stops there.
        let (_, c, w) = peak_extent(&[1.0, 1.0, 0.0], &[0.0, 1.0, 2.0], 0.9);
        assert!(
            (c - 0.55).abs() < 1e-12 && (w - 0.55).abs() < 1e-12,
            "{c} {w}"
        );
    }

    #[test]
    fn refine_peak_finds_a_parabola_vertex() {
        // y = −(x − 2.3)²: the vertex at 2.3.
        let y: Vec<f64> = (0..5).map(|x| -(f64::from(x) - 2.3).powi(2)).collect();
        assert!((refine_peak(&y, 2) - 2.3).abs() < 1e-12);
        assert_eq!(refine_peak(&y, 0), 0.0);
        assert_eq!(refine_peak(&[1.0, 1.0, 1.0], 1), 1.0);
    }

    #[test]
    fn median_and_quantiles() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
        assert!(median(&[]).is_nan());
        let v = [0.0, 1.0, 2.0, 3.0, 4.0];
        assert_eq!(quantile(&v, 0.5), 2.0);
        assert!((quantile(&v, 0.16) - 0.64).abs() < 1e-12);
        assert_eq!(quantile(&v, 1.0), 4.0);
    }

    #[test]
    fn splitmix_is_deterministic_and_in_range() {
        // SplitMix64's reference output for seed 0 (Vigna's splitmix64.c).
        let mut r = SplitMix64(0);
        assert_eq!(r.next_u64(), 0xE220_A839_7B1D_CDAF);
        let mut a = SplitMix64(7);
        let mut b = SplitMix64(7);
        for _ in 0..1000 {
            let (x, y) = (a.below(13), b.below(13));
            assert_eq!(x, y);
            assert!(x < 13);
        }
    }

    #[test]
    fn the_characteristic_function_keeps_p_s_pulse_out_of_its_lta() {
        // Unit noise level, P a 5 s triangle peaking at sample 125 (10 Hz),
        // then a box arrival 10 times the noise at 190–200.
        let mut e2 = vec![1.0; 260];
        for (i, v) in e2.iter_mut().enumerate().take(151).skip(100) {
            *v = 1.0 + 99.0 * (1.0 - (i as f64 - 125.0).abs() / 25.0);
        }
        e2[190..=200].iter_mut().for_each(|v| *v = 10.0);
        let ch = characteristic(&e2, (95, 160), (11, 80, 10), 200, 1);
        // P's energy peak: the triangle's apex (STA centred, 11 samples).
        assert!((ch.i_ref - 125.0).abs() < 1e-9, "{}", ch.i_ref);
        // The pulse ends on its falling side at sample 144, where the STA
        // drops below the mean of the 80 samples before its window; the
        // function is defined once the LTA holds 10 samples after that (its
        // window ends half an STA before the sample).
        assert_eq!(ch.i_first, 144 + 10 + 5);
        assert!(ch.c[..ch.i_first].iter().all(|&c| c == 0.0));
        // At the arrival the LTA is the coda's, 1/ln 2: c = 10·ln 2 − 1.
        // Reaching back over the pulse (samples 110–190), its median
        // would be 4.96 and c 0.40.
        let expect = 10.0 * std::f64::consts::LN_2 - 1.0;
        assert!((ch.c[195] - expect).abs() < 1e-12, "{}", ch.c[195]);
        // On the flat coda the ratio is ln 2 < 1: c is 0.
        assert_eq!(ch.c[170], 0.0);
        // Undefined at the end, where the centred STA leaves the record.
        assert_eq!(ch.c[259], 0.0);
    }

    #[test]
    fn peaks_are_maxima_over_a_neighbourhood() {
        let c = [0.0, 1.0, 2.0, 1.5, 1.6, 1.0, 0.0, 3.0, 0.0, 0.0];
        let at = |p: Vec<bool>| -> Vec<usize> { (0..p.len()).filter(|&i| p[i]).collect() };
        assert_eq!(at(peaks(&c, 0, 1)), [2, 4, 7]);
        // Over two samples either side the bump at 4 is a flank of 2.
        assert_eq!(at(peaks(&c, 0, 2)), [2, 7]);
        // Not before the function is defined (and half beyond it).
        assert_eq!(at(peaks(&c, 3, 1)), [4, 7]);
        assert_eq!(at(peaks(&c, 0, 5)), Vec::<usize>::new());
    }

    #[test]
    fn the_excess_is_over_a_local_median() {
        let cfg = DepthPhaseConfig::default();
        let h: Vec<f64> = (0..=100).map(f64::from).collect();
        // A spike on a flat level stands out by its height above it.
        let mut s = vec![0.2; h.len()];
        s[50] = 1.0;
        let e = excess_over_background(&s, &background_ranges(&h, &cfg));
        assert!((e[50] - 0.8).abs() < 1e-12);
        assert!(
            e.iter()
                .enumerate()
                .all(|(i, &v)| i == 50 || v.abs() < 1e-12)
        );
        // A level rising with depth leaves none where the window (max(10
        // km, h/2) either side) fits in the grid.
        let s: Vec<f64> = h.iter().map(|&x| 0.01 * x).collect();
        let e = excess_over_background(&s, &background_ranges(&h, &cfg));
        for (i, &x) in h.iter().enumerate() {
            if x + cfg.background_km.max(cfg.background_fraction * x) <= 100.0
                && x >= cfg.background_km
            {
                assert!(e[i].abs() < 1e-12, "{x} km: {}", e[i]);
            }
        }
    }

    /// The sliding window gives the excess of a sort of every range, bit
    /// for bit: over random stacks with ties, zeros of both signs, NaN and
    /// infinities, uneven and repeated depths, and ranges that grow, shrink
    /// and (a fraction above 1) move back.
    #[test]
    fn the_sliding_background_equals_sorting_every_range() {
        let mut rng = SplitMix64(17);
        let mut uniform = move || rng.next_u64() as f64 / u64::MAX as f64;
        for round in 0..400 {
            let n = [0, 1, 2, 7, 60, 300][round % 6];
            let mut h: Vec<f64> = (0..n)
                .map(|_| (700.0 * uniform()).round() / [1.0, 7.0][round % 2])
                .collect();
            h.sort_by(f64::total_cmp);
            let s: Vec<f64> = (0..n)
                .map(|_| match (uniform() * 12.0) as u32 {
                    0 => f64::NAN,
                    1 => f64::INFINITY,
                    2 => -0.0,
                    3 => 0.0,
                    4..=7 => (uniform() * 4.0).round() / 4.0,
                    _ => uniform(),
                })
                .collect();
            let cfg = DepthPhaseConfig {
                background_km: 40.0 * uniform(),
                background_fraction: 1.6 * uniform(),
                ..DepthPhaseConfig::default()
            };
            let ranges = background_ranges(&h, &cfg);
            let got = excess_over_background(&s, &ranges);
            let want: Vec<f64> = s
                .iter()
                .zip(&ranges)
                .map(|(&v, r)| v - median(&s[r.clone()]))
                .collect();
            let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&got), bits(&want), "round {round}, {n} depths");
        }
    }

    #[test]
    fn score_counts_a_missing_phase_as_zero() {
        assert_eq!(score([Some(0.8), Some(0.6)]), 0.7);
        assert_eq!(score([None, Some(0.6)]), 0.3);
        assert_eq!(score([None, None]), 0.0);
    }
}
