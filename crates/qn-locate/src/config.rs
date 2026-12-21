//! Locator settings: HypoGo `geiger.Config` with gdms-eq's values
//! (`geiger.Local()`, which is what `gdms-eq/internal/locate` runs).

use serde::{Deserialize, Serialize};

/// How residuals are down-weighted inside the iteration, as a function of
/// `u = |residual| / k` (HypoGo `geiger.Loss`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Loss {
    /// Cauchy (Lorentzian) weight `1 / (1 + u²)`: the iteratively reweighted
    /// form of a Student-t likelihood. gdms-eq's default.
    #[default]
    Cauchy,
    /// Huber weight `min(1, 1/u)`: gdms-eq's original weighting
    /// (`locate.Config.HuberLoss`).
    Huber,
}

impl Loss {
    /// The residual weight for a scaled residual `u = |r| / k`.
    pub fn weight(self, u: f64) -> f64 {
        match self {
            Loss::Huber => {
                if u > 1.0 {
                    1.0 / u
                } else {
                    1.0
                }
            }
            Loss::Cauchy => 1.0 / (1.0 + u * u),
        }
    }
}

/// Settings of the multi-start robust Geiger locator.
///
/// [`Default`] is gdms-eq's configuration (HypoGo `geiger.Local()`). As in
/// HypoGo's `withDefaults`, a field that must be positive but is not (zero,
/// negative or NaN) takes its default value when the locator runs; the
/// fields documented as "0 = off" keep zero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocateConfig {
    /// HYPO71 XNEAR, km: full distance weight out to here. Pushed out so that
    /// the `near_stations` nearest arrivals keep full weight. Default 50.
    pub x_near: f64,
    /// HYPO71 XFAR, km: the distance weight falls linearly to zero here.
    /// Pushed out to at least `x_near + 50` (after `x_near` is widened).
    /// Default 150.
    pub x_far: f64,
    /// When positive, XFAR is also pushed out to `far_factor × XNEAR`.
    /// 0 = off (default).
    pub far_factor: f64,
    /// For a network far from the source (even the nearest arrival beyond
    /// `x_far`): XFAR is also pushed out to `XNEAR × x_far / x_near`, the
    /// configured window's shape, instead of 50 km past XNEAR, which kept
    /// only the nearest arrivals. Off by default (HypoGo); the regional
    /// locate in a global model (`qn_pipeline::locate::locate_regional`,
    /// AK135 on the desk) turns it on.
    pub regional_window: bool,
    /// The HYPO71 distance taper (`x_near`, `x_far`, `regional_window`).
    /// Off, every arrival keeps its a-priori weight at any distance: a
    /// location with teleseismic arrivals, where the far stations constrain
    /// the epicentre (`qn_pipeline::locate::locate_desk` with arrivals
    /// beyond 1000 km). Default on.
    pub distance_taper: bool,
    /// How many of the nearest **arrivals** (not stations: a station with P
    /// and S counts twice, as in HypoGo) keep full distance weight. Default 6.
    pub near_stations: usize,
    /// P / S arrivals farther than these (km) are not used. 0 = no limit
    /// (default).
    pub max_dist_p: f64,
    /// See [`max_dist_p`](Self::max_dist_p).
    pub max_dist_s: f64,
    /// Residual gate: an arrival is dropped when its residual departs from
    /// the median by more than `gate_k` robust (MAD) sigmas. Default 4.
    pub gate_k: f64,
    /// The gate never drops a P arrival for less than this, s. Default 1.0.
    pub gate_min_p: f64,
    /// The gate never drops an S arrival for less than this, s. Default 1.5.
    pub gate_min_s: f64,
    /// Relocate-and-gate rounds. Default 4.
    pub gate_rounds: usize,
    /// Residual-weighting scale k, s; the scale used is
    /// `max(huber, 1.5 × weighted RMS)`. Default 0.5.
    pub huber: f64,
    /// Residual weighting function. Default [`Loss::Cauchy`].
    pub loss: Loss,
    /// Scales every S arrival's a-priori weight. Default 0.5.
    pub s_weight: f64,
    /// Geiger iterations per round. Default 60.
    pub max_iter: usize,
    /// Deepest hypocentre, km. Default 300.
    pub max_depth: f64,
    /// Largest horizontal move of one iteration, km. Default 20.
    pub step_km: f64,
    /// Largest depth move of one iteration, km. Default 10.
    pub step_z: f64,
    /// Floor of the per-arrival standard error (s) that ERH/ERZ are scaled
    /// by, so a perfect fit of few arrivals does not claim zero error.
    /// Default 0.1.
    pub min_reading_err: f64,
    /// Depths (km) started from in addition to the start depth; a depth
    /// within 2 km of the start depth is skipped. Default 5, 10, 20, 40, 80,
    /// 150. Non-finite entries are ignored.
    pub trial_depths: Vec<f64>,
    /// Each residual's contribution to the misfit that chooses between trial
    /// starts is truncated at this many seconds. Default 1.5.
    pub misfit_cap: f64,
    /// The second epicentre starts beside the earliest P's station, offset
    /// by this many km east and north — used only when `start_offset_deg`
    /// is not positive. Default 0.
    pub start_offset_km: f64,
    /// … or, when positive, by this many degrees of latitude and longitude.
    /// Default 0.02. If neither offset is positive, 0.02° is used.
    pub start_offset_deg: f64,
    /// Start depth (km) when no start hypocentre is given. Default 10.
    pub start_depth: f64,
    /// Holds the depth fixed at this value (km): the origin is marked
    /// `depth_fixed`, its source `DepthSource::User`. Default `None`.
    pub fixed_depth: Option<f64>,
    /// Iterates the trial starts in parallel (rayon). The result does not
    /// depend on it. Default `false`.
    pub parallel: bool,
}

impl Default for LocateConfig {
    fn default() -> Self {
        Self {
            x_near: 50.0,
            x_far: 150.0,
            far_factor: 0.0,
            regional_window: false,
            distance_taper: true,
            near_stations: 6,
            max_dist_p: 0.0,
            max_dist_s: 0.0,
            gate_k: 4.0,
            gate_min_p: 1.0,
            gate_min_s: 1.5,
            gate_rounds: 4,
            huber: 0.5,
            loss: Loss::Cauchy,
            s_weight: 0.5,
            max_iter: 60,
            max_depth: 300.0,
            step_km: 20.0,
            step_z: 10.0,
            min_reading_err: 0.1,
            trial_depths: vec![5.0, 10.0, 20.0, 40.0, 80.0, 150.0],
            misfit_cap: 1.5,
            start_offset_km: 0.0,
            start_offset_deg: 0.02,
            start_depth: 10.0,
            fixed_depth: None,
            parallel: false,
        }
    }
}

impl LocateConfig {
    /// The configuration the locator actually runs with: non-positive (or
    /// NaN) values of fields that must be positive replaced by the defaults,
    /// as HypoGo's `withDefaults` does.
    pub fn effective(&self) -> LocateConfig {
        let d = LocateConfig::default();
        let pos = |v: f64, def: f64| if v > 0.0 { v } else { def };
        let off = |v: f64| if v > 0.0 { v } else { 0.0 };
        let mut c = self.clone();
        c.x_near = pos(c.x_near, d.x_near);
        c.x_far = pos(c.x_far, d.x_far);
        c.gate_k = pos(c.gate_k, d.gate_k);
        c.gate_min_p = pos(c.gate_min_p, d.gate_min_p);
        c.gate_min_s = pos(c.gate_min_s, d.gate_min_s);
        c.huber = pos(c.huber, d.huber);
        c.s_weight = pos(c.s_weight, d.s_weight);
        c.max_depth = pos(c.max_depth, d.max_depth);
        c.step_km = pos(c.step_km, d.step_km);
        c.step_z = pos(c.step_z, d.step_z);
        c.min_reading_err = pos(c.min_reading_err, d.min_reading_err);
        c.misfit_cap = pos(c.misfit_cap, d.misfit_cap);
        c.start_depth = pos(c.start_depth, d.start_depth);
        c.far_factor = off(c.far_factor);
        c.max_dist_p = off(c.max_dist_p);
        c.max_dist_s = off(c.max_dist_s);
        c.start_offset_km = off(c.start_offset_km);
        c.start_offset_deg = off(c.start_offset_deg);
        if c.near_stations == 0 {
            c.near_stations = d.near_stations;
        }
        if c.gate_rounds == 0 {
            c.gate_rounds = d.gate_rounds;
        }
        if c.max_iter == 0 {
            c.max_iter = d.max_iter;
        }
        if c.start_offset_km <= 0.0 && c.start_offset_deg <= 0.0 {
            c.start_offset_deg = d.start_offset_deg;
        }
        c.trial_depths.retain(|z| z.is_finite());
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_gdms_eq() {
        let c = LocateConfig::default();
        assert_eq!((c.x_near, c.x_far, c.near_stations), (50.0, 150.0, 6));
        assert!(c.distance_taper && !c.regional_window);
        assert_eq!(
            (c.gate_k, c.gate_min_p, c.gate_min_s, c.gate_rounds),
            (4.0, 1.0, 1.5, 4)
        );
        assert_eq!(
            (c.huber, c.s_weight, c.max_iter, c.max_depth),
            (0.5, 0.5, 60, 300.0)
        );
        assert_eq!((c.step_km, c.step_z, c.min_reading_err), (20.0, 10.0, 0.1));
        assert_eq!(c.trial_depths, vec![5.0, 10.0, 20.0, 40.0, 80.0, 150.0]);
        assert_eq!(
            (c.misfit_cap, c.start_offset_deg, c.start_depth),
            (1.5, 0.02, 10.0)
        );
        assert_eq!(c.loss, Loss::Cauchy);
        assert_eq!(c.fixed_depth, None);
        assert_eq!(c.effective(), c);
    }

    #[test]
    fn effective_replaces_non_positive_fields() {
        let c = LocateConfig {
            x_near: 0.0,
            x_far: -1.0,
            gate_k: f64::NAN,
            near_stations: 0,
            gate_rounds: 0,
            max_iter: 0,
            far_factor: -3.0,
            max_dist_s: f64::NAN,
            start_offset_deg: 0.0,
            start_offset_km: 0.0,
            trial_depths: vec![5.0, f64::NAN, f64::INFINITY, 30.0],
            ..LocateConfig::default()
        }
        .effective();
        let d = LocateConfig::default();
        assert_eq!((c.x_near, c.x_far, c.gate_k), (d.x_near, d.x_far, d.gate_k));
        assert_eq!((c.near_stations, c.gate_rounds, c.max_iter), (6, 4, 60));
        assert_eq!((c.far_factor, c.max_dist_s), (0.0, 0.0));
        assert_eq!(c.start_offset_deg, 0.02);
        assert_eq!(c.trial_depths, vec![5.0, 30.0]);
        // A km offset alone is kept.
        let k = LocateConfig {
            start_offset_deg: 0.0,
            start_offset_km: 2.0,
            ..d
        }
        .effective();
        assert_eq!((k.start_offset_deg, k.start_offset_km), (0.0, 2.0));
    }

    #[test]
    fn loss_weights() {
        assert_eq!(Loss::Cauchy.weight(0.0), 1.0);
        assert_eq!(Loss::Cauchy.weight(1.0), 0.5);
        assert_eq!(Loss::Cauchy.weight(3.0), 0.1);
        assert_eq!(Loss::Huber.weight(0.5), 1.0);
        assert_eq!(Loss::Huber.weight(1.0), 1.0);
        assert_eq!(Loss::Huber.weight(4.0), 0.25);
    }

    #[test]
    fn serde_partial_config_takes_defaults() {
        let c: LocateConfig = serde_json::from_str(r#"{"x_near": 30, "loss": "Huber"}"#).unwrap();
        assert_eq!(c.x_near, 30.0);
        assert_eq!(c.loss, Loss::Huber);
        assert_eq!(c.x_far, 150.0);
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<LocateConfig>(&s).unwrap(), c);
    }
}
