//! SEED RESP files (the text `rdseed` / the IRIS SEED Reader writes, e.g.
//! gdms-server's `Resp_CWASN/RESP.TW.<STA>.<LOC>.<CHA>`): each channel
//! epoch's overall sensitivity, input units and sensor poles and zeros — a
//! port of gdms-eq's `internal/resp`.
//!
//! As in gdms-eq, what is read is: the channel (`B050F03` station,
//! `B052F03` location (`??` = none), `B052F04` channel), each epoch
//! (`B052F22`/`F23`, `YYYY,DDD,HH:MM:SS.FFFF`, "No Ending Time" open), stage
//! 1's poles and zeros (`B053F10-13`, `B053F15-18`), A0 (`B053F07`) and input
//! units (the first word of `B053F05`/`B054F05` of stage 1), and the stage-0
//! sensitivity (`B058F04`) and its frequency (`B058F05`). Later stages (the
//! digitiser's FIR filters) are flat far below their corners, where the
//! magnitudes measure, so the sensitivity times the stage-1 shape is the
//! response there. Epochs without a positive sensitivity or an input unit
//! are dropped; unparsable numbers read as 0 (Go's `strconv` results).
//!
//! QuakeNeko additionally reads the network (`B050F16`), the
//! transfer-function type (`B053F03`: `A` rad/s, `B` Hz; gdms-eq assumes
//! rad/s) and the normalisation frequency (`B053F08`), and takes each
//! epoch's channel from the fields before it, so a file may hold several
//! channels.

use std::collections::BTreeMap;
use std::path::Path;

use num_complex::Complex64;
use qn_core::{ChannelInfo, Epoch, Nslc, Paz, ResponseUnits, Station};

use crate::error::{PipelineError, Result};

/// One channel epoch of a RESP file.
#[derive(Clone, Debug, PartialEq)]
pub struct RespEpoch {
    /// The channel (network `""` when the file does not say).
    pub nslc: Nslc,
    /// Epoch start (`None` when unreadable: always in force before `end`).
    pub start: Option<Epoch>,
    /// Epoch end (`None`: open).
    pub end: Option<Epoch>,
    /// Overall sensitivity, counts per input unit.
    pub sensitivity: f64,
    /// Where the sensitivity is quoted, Hz.
    pub sensitivity_freq: f64,
    /// Input units as written (`M/S`, `M/S**2`, …).
    pub input_units: String,
    /// Stage 1 zeros (rad/s, or Hz when `hertz`).
    pub zeros: Vec<Complex64>,
    /// Stage 1 poles.
    pub poles: Vec<Complex64>,
    /// Stage 1 A0 normalisation factor.
    pub a0: f64,
    /// Stage 1 normalisation frequency, Hz (0 when absent).
    pub normalization_freq: f64,
    /// Stage 1 is SEED type B (Hz) rather than A (rad/s).
    pub hertz: bool,
}

impl RespEpoch {
    /// The input units as QuakeNeko's enum.
    pub fn units(&self) -> ResponseUnits {
        self.si().0
    }

    /// The quantity of the input, and the sensitivity in counts per SI unit
    /// of it.
    fn si(&self) -> (ResponseUnits, f64) {
        let (units, per_si) = ResponseUnits::from_seed(&self.input_units);
        (units, self.sensitivity * per_si)
    }

    /// Whether the epoch is in force at `t` (start inclusive, end exclusive).
    pub fn active_at(&self, t: Epoch) -> bool {
        self.start.is_none_or(|s| t >= s) && self.end.is_none_or(|e| t < e)
    }

    /// The stage-1 poles and zeros scaled to the overall sensitivity, when
    /// the file gives poles and a non-zero A0.
    pub fn paz(&self) -> Option<Paz> {
        if self.poles.is_empty() || self.a0 == 0.0 || !self.a0.is_finite() {
            return None;
        }
        let (input_units, sensitivity) = self.si();
        Some(Paz {
            zeros: self.zeros.clone(),
            poles: self.poles.clone(),
            normalization: self.a0,
            normalization_freq: if self.normalization_freq > 0.0 {
                self.normalization_freq
            } else {
                self.sensitivity_freq
            },
            sensitivity,
            sensitivity_freq: self.sensitivity_freq,
            input_units,
            hertz: self.hertz,
        })
    }

    /// Counts per input unit at `f` Hz: stage 1 scaled to the sensitivity,
    /// or the sensitivity alone without poles and zeros (gdms-eq
    /// `Epoch.Response`).
    pub fn response(&self, f: f64) -> Complex64 {
        if self.poles.is_empty() && self.zeros.is_empty() {
            return Complex64::new(self.sensitivity, 0.0);
        }
        let s = if self.hertz {
            Complex64::new(0.0, f)
        } else {
            Complex64::new(0.0, 2.0 * std::f64::consts::PI * f)
        };
        let num: Complex64 = self.zeros.iter().map(|z| s - z).product();
        let den: Complex64 = self.poles.iter().map(|p| s - p).product();
        num / den * self.a0 * self.sensitivity
    }

    /// The epoch as station metadata. RESP files carry no orientation: Z is
    /// given dip −90°, N/1 azimuth 0°, E/2 azimuth 90°.
    pub fn channel_info(&self, rate: f64) -> ChannelInfo {
        let (azimuth, dip) = match self.nslc.component() {
            'Z' | '3' => (0.0, -90.0),
            'E' | '2' => (90.0, 0.0),
            _ => (0.0, 0.0),
        };
        let (units, sensitivity) = self.si();
        ChannelInfo {
            loc: self.nslc.loc.clone(),
            cha: self.nslc.cha.clone(),
            rate,
            azimuth,
            dip,
            depth_m: 0.0,
            start: self.start,
            end: self.end,
            sensitivity: Some(sensitivity),
            sensitivity_freq: Some(self.sensitivity_freq),
            units,
            paz: self.paz(),
        }
    }
}

/// Days from 1970-01-01 to `y`-01-01 (proleptic Gregorian).
fn days_to_year(y: i64) -> i64 {
    let y1 = y - 1;
    365 * (y - 1970) + (y1.div_euclid(4) - 1969 / 4) - (y1.div_euclid(100) - 1969 / 100)
        + (y1.div_euclid(400) - 1969 / 400)
}

/// SEED `YYYY,DDD,HH:MM:SS.FFFF` (gdms-eq `parseTime`); `None` for "No
/// Ending Time" and anything without a year and day.
pub fn parse_seed_time(s: &str) -> Option<Epoch> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() < 2 {
        return None;
    }
    let y: i64 = parts[0].trim().parse().ok()?;
    let d: i64 = parts[1].trim().parse().ok()?;
    if !(1..=9999).contains(&y) || !(-1000..=1000).contains(&d) {
        return None;
    }
    let mut t = (days_to_year(y) + d - 1) as f64 * 86_400.0;
    if let Some(hms) = parts.get(2) {
        for (i, v) in hms.trim().split(':').enumerate() {
            match i {
                0 => t += v.trim().parse::<i64>().unwrap_or(0) as f64 * 3600.0,
                1 => t += v.trim().parse::<i64>().unwrap_or(0) as f64 * 60.0,
                _ => {
                    let sec = v.trim().parse::<f64>().unwrap_or(0.0);
                    if sec.is_finite() {
                        t += sec;
                    }
                }
            }
        }
    }
    Some(t)
}

fn num(v: &str) -> f64 {
    v.split_whitespace()
        .next()
        .and_then(|w| w.parse::<f64>().ok())
        .filter(|x| x.is_finite())
        .unwrap_or(0.0)
}

/// Parses the text of a RESP file into its usable channel epochs (never
/// fails: what does not parse is skipped, as gdms-eq does).
pub fn parse_resp(text: &str) -> Vec<RespEpoch> {
    let (mut net, mut sta, mut loc, mut cha) =
        (String::new(), String::new(), String::new(), String::new());
    let mut eps: Vec<RespEpoch> = Vec::new();
    let mut stage: i64 = -1;
    let mut pending_hertz = false;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.len() < 8 || !line.starts_with('B') {
            continue;
        }
        let Some(field) = line.get(..7) else { continue };
        let val = line.split_once(':').map_or("", |(_, v)| v.trim());
        let has_epoch = !eps.is_empty();
        if has_epoch
            && stage == 1
            && (line.starts_with("B053F10-13") || line.starts_with("B053F15-18"))
        {
            let fs: Vec<&str> = line.get(10..).unwrap_or("").split_whitespace().collect();
            if fs.len() >= 3
                && let (Ok(re), Ok(im)) = (fs[1].parse::<f64>(), fs[2].parse::<f64>())
                && let Some(cur) = eps.last_mut()
            {
                if &line[5..7] == "10" {
                    cur.zeros.push(Complex64::new(re, im));
                } else {
                    cur.poles.push(Complex64::new(re, im));
                }
            }
            continue;
        }
        let cur = eps.last_mut();
        match field {
            "B050F03" => sta = val.to_owned(),
            "B050F16" => net = val.to_owned(),
            "B052F03" => {
                loc = if val == "??" {
                    String::new()
                } else {
                    val.to_owned()
                }
            }
            "B052F04" => cha = val.to_owned(),
            "B052F22" => {
                eps.push(RespEpoch {
                    nslc: Nslc::new(&net, &sta, &loc, &cha),
                    start: parse_seed_time(val),
                    end: None,
                    sensitivity: 0.0,
                    sensitivity_freq: 0.0,
                    input_units: String::new(),
                    zeros: Vec::new(),
                    poles: Vec::new(),
                    a0: 0.0,
                    normalization_freq: 0.0,
                    hertz: false,
                });
                stage = -1;
            }
            "B052F23" => {
                if let Some(c) = cur {
                    c.end = parse_seed_time(val);
                }
            }
            "B053F03" => pending_hertz = val.trim_start().starts_with('B'),
            "B053F04" | "B054F04" | "B058F03" => {
                stage = val.trim().parse().unwrap_or(0);
                if field == "B053F04"
                    && stage == 1
                    && let Some(c) = cur
                {
                    c.hertz = pending_hertz;
                }
            }
            "B053F05" | "B054F05" => {
                if let Some(c) = cur
                    && c.input_units.is_empty()
                    && stage == 1
                {
                    c.input_units = val.split(' ').next().unwrap_or("").trim().to_owned();
                }
            }
            "B053F07" => {
                if let Some(c) = cur
                    && stage == 1
                {
                    c.a0 = num(val);
                }
            }
            "B053F08" => {
                if let Some(c) = cur
                    && stage == 1
                {
                    c.normalization_freq = num(val);
                }
            }
            "B058F04" => {
                if let Some(c) = cur
                    && stage == 0
                {
                    c.sensitivity = num(val);
                }
            }
            "B058F05" => {
                if let Some(c) = cur
                    && stage == 0
                {
                    c.sensitivity_freq = num(val);
                }
            }
            _ => {}
        }
    }
    eps.retain(|e| e.sensitivity > 0.0 && !e.input_units.is_empty());
    eps
}

/// Every channel's response epochs, by channel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RespSet {
    epochs: BTreeMap<Nslc, Vec<RespEpoch>>,
}

impl RespSet {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds epochs (kept in start order per channel).
    pub fn add(&mut self, epochs: impl IntoIterator<Item = RespEpoch>) {
        for e in epochs {
            let v = self.epochs.entry(e.nslc.clone()).or_default();
            v.push(e);
            v.sort_by(|a, b| {
                a.start
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&b.start.unwrap_or(f64::NEG_INFINITY))
            });
        }
    }

    /// Reads one RESP file.
    pub fn load_file(path: impl AsRef<Path>) -> Result<Vec<RespEpoch>> {
        let p = path.as_ref();
        let bytes = std::fs::read(p).map_err(|e| PipelineError::io(p, e))?;
        Ok(parse_resp(&String::from_utf8_lossy(&bytes)))
    }

    /// Reads every `RESP.*` file in `dir` (gdms-eq `LoadDir`). Errors when
    /// the directory cannot be read or holds no `RESP.*` file; a file that
    /// cannot be read is skipped (logged) unless none can.
    pub fn load_dir(dir: impl AsRef<Path>) -> Result<Self> {
        let d = dir.as_ref();
        let mut paths: Vec<_> = std::fs::read_dir(d)
            .map_err(|e| PipelineError::io(d, e))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("RESP."))
            })
            .collect();
        paths.sort();
        if paths.is_empty() {
            return Err(PipelineError::InvalidInput(format!(
                "no RESP.* files in {}",
                d.display()
            )));
        }
        let mut set = Self::new();
        let mut first_err = None;
        let mut ok = 0;
        for p in &paths {
            match Self::load_file(p) {
                Ok(e) => {
                    ok += 1;
                    set.add(e);
                }
                Err(e) => {
                    log::warn!("resp: {e}");
                    first_err.get_or_insert(e);
                }
            }
        }
        match (ok, first_err) {
            (0, Some(e)) => Err(e),
            _ => Ok(set),
        }
    }

    /// The epoch of `nslc` in force at `t`: the channel's own, else (RESP
    /// files without `B050F16`, or another network spelling) one with the
    /// same station, location and channel.
    pub fn at(&self, nslc: &Nslc, t: Epoch) -> Option<&RespEpoch> {
        if let Some(e) = self
            .epochs
            .get(nslc)
            .and_then(|v| v.iter().find(|e| e.active_at(t)))
        {
            return Some(e);
        }
        self.epochs
            .iter()
            .filter(|(k, _)| k.sta == nslc.sta && k.loc == nslc.loc && k.cha == nslc.cha)
            .flat_map(|(_, v)| v.iter())
            .find(|e| e.active_at(t))
    }

    /// Every epoch of the channels at station `sta` (any network when the
    /// file named none).
    pub fn for_station(&self, net: &str, sta: &str) -> Vec<&RespEpoch> {
        self.epochs
            .iter()
            .filter(|(k, _)| k.sta == sta && (k.net == net || k.net.is_empty()))
            .flat_map(|(_, v)| v.iter())
            .collect()
    }

    /// Number of channels.
    pub fn len(&self) -> usize {
        self.epochs.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.epochs.is_empty()
    }

    /// The channels, sorted.
    pub fn channels(&self) -> impl Iterator<Item = &Nslc> {
        self.epochs.keys()
    }

    /// Adds every epoch of the station's channels to its metadata (replacing
    /// channel entries with the same location, channel and start). `rate`
    /// is the sample rate to record (RESP files do not carry it; 0 when
    /// unknown). Returns how many epochs were attached.
    pub fn attach_to(&self, station: &mut Station, rate: f64) -> usize {
        let eps = self.for_station(&station.id.net, &station.id.sta);
        for e in &eps {
            let ci = e.channel_info(rate);
            station
                .channels
                .retain(|c| !(c.loc == ci.loc && c.cha == ci.cha && c.start == ci.start));
            station.channels.push(ci);
        }
        eps.len()
    }
}

/// Attaches every station's RESP epochs (see [`RespSet::attach_to`]);
/// returns how many epochs were attached in all.
pub fn attach_responses(stations: &mut [Station], resp: &RespSet) -> usize {
    stations.iter_mut().map(|s| resp.attach_to(s, 0.0)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::time::from_ymdhms;

    const RESP: &str = "\
#\t\t<< IRIS SEED Reader, Release 5.3 >>
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2008,358,00:00:00.0000
B052F23     End date:    2012,158,23:59:59.0000
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               5.715E+08
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      2
B053F14     Number of poles:                       5
#\t\tComplex zeroes:
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F10-13    1  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
#\t\tComplex poles:
B053F15-18    0 -4.442000E-02  4.442000E-02  0.000000E+00  0.000000E+00
B053F15-18    1 -4.442000E-02 -4.442000E-02  0.000000E+00  0.000000E+00
B053F15-18    2 -5.027000E+02  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    3 -1.005000E+03  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    4 -1.131000E+03  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  8.060000E+02
B058F05     Frequency of gain:                     1.000000E+00 HZ
B054F03     Transfer function type:                D
B054F04     Stage sequence number:                 3
B054F05     Response in units lookup:              V - Volts
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           2.518750E+08
B058F05     Frequency of sensitivity:              1.000000E+00 HZ
B058F06     Number of calibrations:                0
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2012,159,00:00:00.0000
B052F23     End date:    No Ending Time
B053F03     Transfer function type:                B [Analog (Hz)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S**2 - Acceleration
B053F07     A0 normalization factor:               1.0
B053F15-18    0 -1.000000E+02  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           4.000000E+05
B058F05     Frequency of sensitivity:              5.000000E-01 HZ
B052F22     Start date:  2000,001,00:00:00.0000
B052F23     End date:    2001,001,00:00:00.0000
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           0
";

    #[test]
    fn seed_times() {
        assert_eq!(
            parse_seed_time("2008,358,00:00:00.0000"),
            Some(from_ymdhms(2008, 12, 23, 0, 0, 0.0))
        );
        assert_eq!(
            parse_seed_time("2012,158,23:59:59.5"),
            Some(from_ymdhms(2012, 6, 6, 23, 59, 59.5))
        );
        assert_eq!(
            parse_seed_time("2026,271"),
            Some(from_ymdhms(2026, 9, 28, 0, 0, 0.0))
        );
        assert_eq!(parse_seed_time("1970,001,00:00:01"), Some(1.0));
        assert_eq!(parse_seed_time("1969,365,23:59:59"), Some(-1.0));
        assert_eq!(
            parse_seed_time("2000,060"),
            Some(from_ymdhms(2000, 2, 29, 0, 0, 0.0))
        );
        assert_eq!(
            parse_seed_time("2100,060"),
            Some(from_ymdhms(2100, 3, 1, 0, 0, 0.0))
        );
        assert_eq!(parse_seed_time("No Ending Time"), None);
        assert_eq!(parse_seed_time("x,1"), None);
        assert_eq!(parse_seed_time("99999,1"), None);
        // bad hour/minute read as 0, like Go's Atoi
        assert_eq!(parse_seed_time("1970,001,xx:01:02"), Some(62.0));
    }

    #[test]
    fn parses_epochs_stages_and_paz() {
        let eps = parse_resp(RESP);
        assert_eq!(eps.len(), 2, "the zero-sensitivity epoch is dropped");
        let a = &eps[0];
        assert_eq!(a.nslc, Nslc::new("TW", "ALS", "10", "HHZ"));
        assert_eq!(a.start, Some(from_ymdhms(2008, 12, 23, 0, 0, 0.0)));
        assert_eq!(a.end, Some(from_ymdhms(2012, 6, 6, 23, 59, 59.0)));
        assert_eq!(a.sensitivity, 2.51875e8);
        assert_eq!(a.sensitivity_freq, 1.0);
        assert_eq!(a.input_units, "M/S");
        assert_eq!(a.units(), ResponseUnits::Velocity);
        assert_eq!(a.zeros.len(), 2);
        assert_eq!(a.poles.len(), 5);
        assert_eq!(a.poles[1], Complex64::new(-4.442e-2, -4.442e-2));
        assert_eq!(a.a0, 5.715e8);
        assert_eq!(a.normalization_freq, 1.0);
        assert!(!a.hertz);
        // Metadata is per SI unit, whatever unit the file names.
        let gal = RespEpoch {
            input_units: "CM/S**2".into(),
            ..a.clone()
        };
        let info = gal.channel_info(100.0);
        assert_eq!(info.units, ResponseUnits::Acceleration);
        assert_eq!(info.sensitivity, Some(2.51875e10));
        assert_eq!(info.paz.unwrap().sensitivity, 2.51875e10);
        let p = a.paz().unwrap();
        // A0 normalises stage 1 at 1 Hz: |response(1 Hz)| = sensitivity
        assert!(
            (p.eval(1.0).norm() - 1.0).abs() < 2e-3,
            "{}",
            p.eval(1.0).norm()
        );
        assert!((a.response(1.0).norm() / a.sensitivity - 1.0).abs() < 2e-3);
        let b = &eps[1];
        assert_eq!(b.end, None);
        assert!(b.hertz);
        assert_eq!(b.units(), ResponseUnits::Acceleration);
        assert_eq!(b.sensitivity_freq, 0.5);
        assert_eq!(b.normalization_freq, 0.0);
        assert_eq!(b.paz().unwrap().normalization_freq, 0.5);
        assert!(b.active_at(from_ymdhms(2026, 9, 28, 18, 0, 0.0)));
        assert!(!a.active_at(from_ymdhms(2026, 9, 28, 18, 0, 0.0)));
        // without poles: sensitivity alone
        let mut c = b.clone();
        c.poles.clear();
        assert!(c.paz().is_none());
        assert_eq!(c.response(3.0), Complex64::new(4e5, 0.0));
        let ci = a.channel_info(100.0);
        assert_eq!(
            (ci.loc.as_str(), ci.cha.as_str(), ci.rate, ci.dip),
            ("10", "HHZ", 100.0, -90.0)
        );
        assert_eq!(ci.sensitivity, Some(2.51875e8));
        assert!(ci.paz.is_some());
        let mut e = a.clone();
        e.nslc.cha = "HHE".into();
        assert_eq!(e.channel_info(0.0).azimuth, 90.0);
        // garbage never panics
        assert!(parse_resp("B053F10-13 x\nBxxxxxxxx\nB\u{e9}\u{e9}\u{e9}\u{e9}:\n").is_empty());
        assert!(parse_resp("").is_empty());
    }

    #[test]
    fn set_lookup_attach_and_dir() {
        let mut set = RespSet::new();
        set.add(parse_resp(RESP));
        assert_eq!(set.len(), 1);
        assert!(!set.is_empty());
        assert_eq!(set.channels().count(), 1);
        let n = Nslc::new("TW", "ALS", "10", "HHZ");
        let t = from_ymdhms(2026, 9, 28, 18, 0, 0.0);
        assert_eq!(set.at(&n, t).unwrap().sensitivity, 4e5);
        assert_eq!(
            set.at(&n, from_ymdhms(2010, 1, 1, 0, 0, 0.0))
                .unwrap()
                .sensitivity,
            2.51875e8
        );
        assert!(set.at(&n, from_ymdhms(2005, 1, 1, 0, 0, 0.0)).is_none());
        // another network spelling falls back to sta/loc/cha
        let other = Nslc::new("XX", "ALS", "10", "HHZ");
        assert!(set.at(&other, t).is_some());
        assert!(set.at(&Nslc::new("TW", "ALS", "", "HHZ"), t).is_none());
        let mut st = Station::new("TW", "ALS", 23.5, 120.8, 2417.0);
        assert_eq!(set.attach_to(&mut st, 100.0), 2);
        assert_eq!(set.attach_to(&mut st, 100.0), 2, "re-attaching replaces");
        assert_eq!(st.channels.len(), 2);
        assert_eq!(st.channel(&n, Some(t)).unwrap().sensitivity, Some(4e5));
        let mut sts = vec![st.clone(), Station::new("TW", "NONE", 0.0, 0.0, 0.0)];
        assert_eq!(attach_responses(&mut sts, &set), 2);

        let dir = std::env::temp_dir().join(format!("qnp-resp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(RespSet::load_dir(&dir).is_err(), "no RESP files");
        std::fs::write(dir.join("RESP.TW.ALS.10.HHZ"), RESP).unwrap();
        std::fs::write(dir.join("other.txt"), "x").unwrap();
        let s = RespSet::load_dir(&dir).unwrap();
        assert_eq!(s, set);
        assert!(RespSet::load_dir(dir.join("missing")).is_err());
        assert!(RespSet::load_file(dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
