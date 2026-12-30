//! Station and channel metadata, including poles-and-zeros responses.

use crate::{Epoch, Nslc, StationId};
use num_complex::Complex64;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// The physical quantity a response's input is in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResponseUnits {
    /// m
    Displacement,
    /// m/s
    #[default]
    Velocity,
    /// m/s²
    Acceleration,
    Other(String),
}

impl ResponseUnits {
    /// Interprets StationXML / SEED unit names (`M`, `nm/s`, `M/S**2`,
    /// `cm/s2`, `gal`, …): the quantity, and how many of the named unit make
    /// one of its SI unit (1e9 for `NM/S`, 100 for `GAL`, 1 for a name that
    /// is no ground motion). A sensitivity in counts per named unit times
    /// this is in counts per SI unit, which [`Paz`] and [`ChannelInfo`] hold.
    pub fn from_seed(s: &str) -> (Self, f64) {
        let name = s.trim().to_ascii_uppercase().replace(' ', "");
        let name = if name == "GAL" { "CM/S**2" } else { &name };
        let (per_si, metric) = if let Some(rest) = name.strip_prefix('N') {
            (1e9, rest)
        } else if let Some(rest) = name.strip_prefix('C') {
            (1e2, rest)
        } else if name.starts_with("MM") {
            (1e3, &name[1..])
        } else {
            (1.0, name)
        };
        let units = match metric {
            "M" | "METER" | "METERS" => Self::Displacement,
            "M/S" | "M/SEC" => Self::Velocity,
            "M/S**2" | "M/(S**2)" | "M/SEC**2" | "M/(SEC**2)" | "M/S^2" | "M/S2" | "M/S/S" => {
                Self::Acceleration
            }
            _ => return (Self::Other(s.trim().to_string()), 1.0),
        };
        (units, per_si)
    }
}

/// An analogue stage as poles and zeros, with the overall sensitivity.
///
/// `eval(f)` is the normalised transfer function `A0 · Π(s − zₖ) / Π(s − pₖ)`
/// with `s = 2πif` for [`Paz::hertz`] = false (Laplace, rad/s; SEED type A)
/// or `s = if` when true (SEED type B). The full response in counts per
/// input unit is `sensitivity · eval(f)` (assuming `A0` normalises `|eval|`
/// to 1 at `normalization_freq`, as StationXML does).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paz {
    pub zeros: Vec<Complex64>,
    pub poles: Vec<Complex64>,
    /// A0.
    pub normalization: f64,
    pub normalization_freq: f64,
    /// Overall sensitivity, counts per SI unit of `input_units`.
    pub sensitivity: f64,
    pub sensitivity_freq: f64,
    pub input_units: ResponseUnits,
    /// SEED type B (Hz) instead of type A (rad/s).
    pub hertz: bool,
}

impl Paz {
    fn eval_raw(&self, f: f64) -> Complex64 {
        let s = if self.hertz {
            Complex64::new(0.0, f)
        } else {
            Complex64::new(0.0, 2.0 * PI * f)
        };
        let num: Complex64 = self.zeros.iter().map(|z| s - z).product();
        let den: Complex64 = self.poles.iter().map(|p| s - p).product();
        num / den
    }

    pub fn eval(&self, f: f64) -> Complex64 {
        self.eval_raw(f) * self.normalization
    }

    /// Counts per input unit at frequency `f`.
    pub fn response(&self, f: f64) -> Complex64 {
        self.eval(f) * self.sensitivity
    }

    /// The A0 that makes `|eval(normalization_freq)| = 1`.
    pub fn computed_normalization(&self) -> f64 {
        1.0 / self.eval_raw(self.normalization_freq).norm()
    }
}

/// One channel's metadata at a station.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub loc: String,
    pub cha: String,
    pub rate: f64,
    /// Degrees clockwise from north.
    pub azimuth: f64,
    /// Degrees down from horizontal (−90 = up, as SEED for Z).
    pub dip: f64,
    /// Sensor burial depth, metres.
    pub depth_m: f64,
    pub start: Option<Epoch>,
    pub end: Option<Epoch>,
    /// Overall sensitivity in counts per SI unit of `units`.
    pub sensitivity: Option<f64>,
    pub sensitivity_freq: Option<f64>,
    pub units: ResponseUnits,
    pub paz: Option<Paz>,
}

impl ChannelInfo {
    /// Whether the epoch covers time `t` (open-ended epochs cover everything after start).
    pub fn active_at(&self, t: Epoch) -> bool {
        self.start.is_none_or(|s| t >= s) && self.end.is_none_or(|e| t < e)
    }

    /// A usable sensitivity, or poles and zeros.
    pub fn has_response(&self) -> bool {
        self.paz.is_some() || self.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0)
    }
}

/// A station with its coordinates and channels.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Station {
    pub id: StationId,
    pub lat: f64,
    pub lon: f64,
    /// Metres above sea level.
    pub elev_m: f64,
    pub name: String,
    pub channels: Vec<ChannelInfo>,
}

impl Station {
    pub fn new(net: &str, sta: &str, lat: f64, lon: f64, elev_m: f64) -> Self {
        Self {
            id: StationId::new(net, sta),
            lat,
            lon,
            elev_m,
            ..Default::default()
        }
    }

    pub fn elev_km(&self) -> f64 {
        self.elev_m / 1000.0
    }

    /// Every epoch of the channel with `nslc`'s location and channel codes.
    pub fn epochs<'a>(&'a self, nslc: &Nslc) -> impl DoubleEndedIterator<Item = &'a ChannelInfo> {
        self.channels
            .iter()
            .filter(|c| c.loc == nslc.loc && c.cha == nslc.cha)
    }

    /// The epoch of the channel `nslc` that covers `t`: none when no epoch
    /// does, for another instrument may have stood there then. Of several,
    /// the first dated epoch with a known response, else the first covering
    /// epoch with a known response, else the first covering epoch. Without
    /// a time, the last dated epoch, else an undated epoch.
    pub fn channel(&self, nslc: &Nslc, t: Option<Epoch>) -> Option<&ChannelInfo> {
        let dated = |c: &ChannelInfo| c.start.is_some() || c.end.is_some();
        let Some(t) = t else {
            return self
                .epochs(nslc)
                .rfind(|c| dated(c))
                .or_else(|| self.epochs(nslc).next_back());
        };
        if let Some(c) = self
            .epochs(nslc)
            .filter(|c| c.active_at(t))
            .find(|c| dated(c) && c.has_response())
        {
            return Some(c);
        }
        if let Some(c) = self
            .epochs(nslc)
            .filter(|c| c.active_at(t))
            .find(|c| c.has_response())
        {
            return Some(c);
        }
        self.epochs(nslc).find(|c| c.active_at(t))
    }

    /// All NSLCs of this station's channels (deduplicated, sorted).
    pub fn nslcs(&self) -> Vec<Nslc> {
        let mut v: Vec<Nslc> = self
            .channels
            .iter()
            .map(|c| Nslc::new(&self.id.net, &self.id.sta, &c.loc, &c.cha))
            .collect();
        v.sort();
        v.dedup();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    /// STS-2-like velocity sensor: two zeros at 0, poles at 120 s corner.
    fn sts2() -> Paz {
        let w = 2.0 * PI / 120.0;
        let p = Complex64::from_polar(w, PI * 3.0 / 4.0);
        let mut z = Paz {
            zeros: vec![Complex64::new(0.0, 0.0); 2],
            poles: vec![p, p.conj()],
            normalization: 1.0,
            normalization_freq: 1.0,
            sensitivity: 1.5e9,
            sensitivity_freq: 1.0,
            input_units: ResponseUnits::Velocity,
            hertz: false,
        };
        z.normalization = z.computed_normalization();
        z
    }

    #[test]
    fn paz_is_flat_above_corner_and_falls_below() {
        let p = sts2();
        assert_relative_eq!(p.eval(1.0).norm(), 1.0, epsilon = 1e-12);
        assert_relative_eq!(p.eval(5.0).norm(), 1.0, epsilon = 1e-3);
        // Second-order high-pass: −40 dB/decade well below the corner.
        let r = p.eval(1.0 / 1200.0).norm() / p.eval(1.0 / 12000.0).norm();
        assert_relative_eq!(r, 100.0, epsilon = 0.5);
        assert_relative_eq!(p.response(1.0).norm(), 1.5e9, epsilon = 1.0);
    }

    #[test]
    fn hertz_and_radian_forms_agree() {
        let a = sts2();
        let mut b = a.clone();
        b.hertz = true;
        b.zeros = a.zeros.iter().map(|z| z / (2.0 * PI)).collect();
        b.poles = a.poles.iter().map(|p| p / (2.0 * PI)).collect();
        b.normalization = b.computed_normalization();
        for f in [0.01, 0.1, 1.0, 10.0] {
            assert_relative_eq!(a.eval(f).norm(), b.eval(f).norm(), epsilon = 1e-9);
        }
    }

    #[test]
    fn units_from_seed_names() {
        use ResponseUnits::{Acceleration, Displacement, Other, Velocity};
        for (name, units, per_si) in [
            ("m", Displacement, 1.0),
            ("Meters", Displacement, 1.0),
            ("CM", Displacement, 1e2),
            ("MM", Displacement, 1e3),
            ("nm", Displacement, 1e9),
            ("M/S", Velocity, 1.0),
            ("cm / s", Velocity, 1e2),
            ("MM/SEC", Velocity, 1e3),
            ("nm/s", Velocity, 1e9),
            ("m/s**2", Acceleration, 1.0),
            ("M/S2", Acceleration, 1.0),
            ("M/(S**2)", Acceleration, 1.0),
            ("CM/S**2", Acceleration, 1e2),
            ("Gal", Acceleration, 1e2),
            ("MM/S/S", Acceleration, 1e3),
            ("NM/SEC**2", Acceleration, 1e9),
            // Strain, not a length; and no ground motion at all.
            ("M/M", Other("M/M".into()), 1.0),
            (" V ", Other("V".into()), 1.0),
            ("COUNTS", Other("COUNTS".into()), 1.0),
            ("NT", Other("NT".into()), 1.0),
            ("", Other(String::new()), 1.0),
        ] {
            assert_eq!(ResponseUnits::from_seed(name), (units, per_si), "{name}");
        }
    }

    #[test]
    fn channel_lookup_takes_only_an_epoch_that_covers_the_time() {
        let mut s = Station::new("TW", "NACB", 24.17, 121.59, 130.0);
        let mk = |start, end, rate| ChannelInfo {
            loc: String::new(),
            cha: "HHZ".into(),
            rate,
            start,
            end,
            ..Default::default()
        };
        s.channels = vec![
            mk(Some(0.0), Some(100.0), 50.0),
            mk(Some(100.0), Some(200.0), 100.0),
        ];
        let n = Nslc::new("TW", "NACB", "", "HHZ");
        assert_eq!(s.channel(&n, Some(50.0)).unwrap().rate, 50.0);
        assert_eq!(s.channel(&n, Some(150.0)).unwrap().rate, 100.0);
        assert_eq!(s.channel(&n, None).unwrap().rate, 100.0);
        // Before the first and after the last: no other instrument's.
        assert!(s.channel(&n, Some(-1.0)).is_none());
        assert!(s.channel(&n, Some(200.0)).is_none());
        assert_eq!(s.epochs(&n).count(), 2);
        // An entry without dates covers every time; a known response wins.
        s.channels.insert(0, mk(None, None, 1.0));
        assert_eq!(s.channel(&n, Some(150.0)).unwrap().rate, 1.0);
        s.channels[2].sensitivity = Some(1e9);
        assert_eq!(s.channel(&n, Some(150.0)).unwrap().rate, 100.0);
        assert_eq!(s.channel(&n, Some(50.0)).unwrap().rate, 1.0);
        assert!(
            s.channel(&Nslc::new("TW", "NACB", "", "HHN"), None)
                .is_none()
        );
        assert_eq!(s.nslcs(), vec![n]);
        assert_relative_eq!(s.elev_km(), 0.13);
    }

    #[test]
    fn dated_response_beats_undated_response() {
        let mut s = Station::new("TW", "NACB", 24.17, 121.59, 130.0);
        let mk = |start, end, rate| ChannelInfo {
            loc: String::new(),
            cha: "HHZ".into(),
            rate,
            start,
            end,
            sensitivity: Some(1e9),
            ..Default::default()
        };
        // Undated with a response first, dated with a response second: both
        // cover 50.0. The dated epoch wins; without a time, the last dated
        // epoch wins even though the undated one is listed last below.
        s.channels = vec![mk(None, None, 1.0), mk(Some(0.0), Some(200.0), 100.0)];
        let n = Nslc::new("TW", "NACB", "", "HHZ");
        assert_eq!(s.channel(&n, Some(50.0)).unwrap().rate, 100.0);
        assert_eq!(s.channel(&n, None).unwrap().rate, 100.0);
        // Undated last: still the dated epoch, not the last entry.
        s.channels.reverse();
        assert_eq!(s.channel(&n, None).unwrap().rate, 100.0);
        assert_eq!(s.channel(&n, Some(50.0)).unwrap().rate, 100.0);
    }

    #[test]
    fn active_at_handles_open_epochs() {
        let c = ChannelInfo {
            start: Some(10.0),
            end: None,
            ..Default::default()
        };
        assert!(!c.active_at(5.0));
        assert!(c.active_at(10.0));
        assert!(c.active_at(1e12));
        let c = ChannelInfo::default();
        assert!(c.active_at(0.0));
    }
}
