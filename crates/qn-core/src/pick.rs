//! Phase picks.

use crate::{Epoch, Nslc};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Phase {
    P,
    S,
}

impl Phase {
    pub fn as_char(self) -> char {
        match self {
            Phase::P => 'P',
            Phase::S => 'S',
        }
    }

    pub fn from_char(c: char) -> Option<Self> {
        match c.to_ascii_uppercase() {
            'P' => Some(Phase::P),
            'S' => Some(Phase::S),
            _ => None,
        }
    }
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_char())
    }
}

/// First-motion polarity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Polarity {
    Up,
    Down,
    #[default]
    Unknown,
}

impl Polarity {
    /// HYPO71 first-motion character: `U`, `D`, or blank.
    pub fn as_char(self) -> char {
        match self {
            Polarity::Up => 'U',
            Polarity::Down => 'D',
            Polarity::Unknown => ' ',
        }
    }
}

/// Onset sharpness (HYPO71 `I`/`E` remark).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Onset {
    Impulsive,
    #[default]
    Emergent,
    Questionable,
}

impl Onset {
    pub fn as_char(self) -> char {
        match self {
            Onset::Impulsive => 'I',
            Onset::Emergent => 'E',
            Onset::Questionable => '?',
        }
    }
}

/// Who or what made a pick.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PickSource {
    #[default]
    Manual,
    /// Classic STA/LTA trigger refined by AIC.
    StaLta,
    /// A neural-network picker, named by model (e.g. `"PhaseNet ETHZ"`).
    Ml(String),
}

/// One phase arrival read on one channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub nslc: Nslc,
    pub phase: Phase,
    pub time: Epoch,
    /// One-sigma timing uncertainty, seconds.
    #[serde(with = "crate::serde_nan", default = "crate::serde_nan::nan")]
    pub uncertainty: f64,
    /// HYPO71 weight code 0 (best) … 4 (not used).
    pub weight: u8,
    pub polarity: Polarity,
    pub onset: Onset,
    pub source: PickSource,
    /// Model probability for ML picks (0–1).
    pub probability: Option<f32>,
    /// Signal-to-noise ratio the automatic picker measured at the pick
    /// (PhaseNet: 1–8 Hz RMS of the 3 s after over the 9.5 s before; STA/LTA:
    /// its own onset SNR). `None` for manual picks, which are never gated on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snr: Option<f32>,
}

/// Uncertainty bounds (s) for HYPO71 weight codes 0, 1, 2, 3; beyond the last is 4.
pub const DEFAULT_WEIGHT_BOUNDS: [f64; 4] = [0.05, 0.1, 0.2, 0.4];

impl Pick {
    pub fn manual(nslc: Nslc, phase: Phase, time: Epoch) -> Self {
        Self {
            nslc,
            phase,
            time,
            uncertainty: 0.05,
            weight: 0,
            polarity: Polarity::Unknown,
            onset: Onset::Impulsive,
            source: PickSource::Manual,
            probability: None,
            snr: None,
        }
    }

    /// The HYPO71 a-priori weight factor for this pick's weight code:
    /// 0 → 1, 1 → 0.75, 2 → 0.5, 3 → 0.25, 4+ → 0 (not used).
    pub fn weight_factor(&self) -> f64 {
        weight_factor(self.weight)
    }

    /// Sets `weight` from `uncertainty` using `bounds`.
    pub fn set_weight_from_uncertainty(&mut self, bounds: &[f64; 4]) {
        self.weight = weight_code(self.uncertainty, bounds);
    }

    /// The HYPO71-style phase remark, e.g. `IPU0` or `ES 2`.
    pub fn remark(&self) -> String {
        format!(
            "{}{}{}{}",
            self.onset.as_char(),
            self.phase.as_char(),
            self.polarity.as_char(),
            self.weight.min(4)
        )
    }
}

/// HYPO71 weight factor for a weight code.
pub fn weight_factor(code: u8) -> f64 {
    match code {
        0..=3 => 1.0 - code as f64 / 4.0,
        _ => 0.0,
    }
}

/// HYPO71 weight code for a timing uncertainty.
pub fn weight_code(uncertainty: f64, bounds: &[f64; 4]) -> u8 {
    bounds
        .iter()
        .position(|&b| uncertainty <= b)
        .map(|i| i as u8)
        .unwrap_or(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_codes_and_factors() {
        let b = DEFAULT_WEIGHT_BOUNDS;
        assert_eq!(weight_code(0.01, &b), 0);
        assert_eq!(weight_code(0.05, &b), 0);
        assert_eq!(weight_code(0.06, &b), 1);
        assert_eq!(weight_code(0.3, &b), 3);
        assert_eq!(weight_code(1.0, &b), 4);
        assert_eq!(weight_factor(0), 1.0);
        assert_eq!(weight_factor(1), 0.75);
        assert_eq!(weight_factor(3), 0.25);
        assert_eq!(weight_factor(4), 0.0);
        assert_eq!(weight_factor(9), 0.0);
    }

    #[test]
    fn manual_pick_defaults_and_remark() {
        let mut p = Pick::manual(Nslc::new("TW", "NACB", "", "HHZ"), Phase::P, 100.0);
        p.polarity = Polarity::Up;
        assert_eq!(p.remark(), "IPU0");
        assert_eq!(p.weight_factor(), 1.0);
        p.uncertainty = 0.15;
        p.set_weight_from_uncertainty(&DEFAULT_WEIGHT_BOUNDS);
        assert_eq!(p.weight, 2);
        p.phase = Phase::S;
        p.onset = Onset::Emergent;
        p.polarity = Polarity::Unknown;
        assert_eq!(p.remark(), "ES 2");
    }

    #[test]
    fn phase_chars() {
        assert_eq!(Phase::from_char('p'), Some(Phase::P));
        assert_eq!(Phase::from_char('S'), Some(Phase::S));
        assert_eq!(Phase::from_char('X'), None);
        assert_eq!(Phase::S.to_string(), "S");
    }

    #[test]
    fn pick_serde_round_trip() {
        let mut p = Pick::manual(Nslc::new("TW", "NACB", "", "HHZ"), Phase::S, 1.5);
        p.source = PickSource::Ml("PhaseNet ETHZ".into());
        p.probability = Some(0.9);
        let s = serde_json::to_string(&p).unwrap();
        assert!(!s.contains("snr"), "no SNR, no field: {s}");
        let q: Pick = serde_json::from_str(&s).unwrap();
        assert_eq!(p, q);
        p.snr = Some(3.5);
        let s = serde_json::to_string(&p).unwrap();
        let q: Pick = serde_json::from_str(&s).unwrap();
        assert_eq!(q.snr, Some(3.5));
        assert_eq!(p, q);
    }

    #[test]
    fn pick_json_without_snr_still_parses() {
        let old = r#"{"nslc":{"net":"TW","sta":"NACB","loc":"","cha":"HHZ"},"phase":"P",
            "time":1.5,"uncertainty":0.05,"weight":0,"polarity":"Unknown",
            "onset":"Impulsive","source":"Manual","probability":null}"#;
        let p: Pick = serde_json::from_str(old).unwrap();
        assert_eq!(p.snr, None);
        assert_eq!(p.time, 1.5);
    }
}
