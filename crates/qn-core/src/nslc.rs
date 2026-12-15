//! SEED channel identifiers: network, station, location, channel.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A SEED stream identifier. Location may be empty (`"--"` and `""` are both
/// accepted on parse and normalised to `""`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Nslc {
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
}

/// A station identifier: network and station code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct StationId {
    pub net: String,
    pub sta: String,
}

fn norm_loc(loc: &str) -> String {
    let l = loc.trim();
    if l == "--" {
        String::new()
    } else {
        l.to_string()
    }
}

impl Nslc {
    pub fn new(net: &str, sta: &str, loc: &str, cha: &str) -> Self {
        Self {
            net: net.trim().to_string(),
            sta: sta.trim().to_string(),
            loc: norm_loc(loc),
            cha: cha.trim().to_string(),
        }
    }

    /// Parses `NET.STA.LOC.CHA` (dots), `NET_STA_LOC_CHA` (underscores), or
    /// the Earthworm/Swarm `STA CHA NET LOC` spacing. `LOC` may be empty or `--`.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        for sep in ['.', '_'] {
            let parts: Vec<&str> = s.split(sep).collect();
            if parts.len() == 4 && !parts[1].is_empty() && !parts[3].is_empty() {
                return Some(Self::new(parts[0], parts[1], parts[2], parts[3]));
            }
        }
        let parts: Vec<&str> = s.split_whitespace().collect();
        match parts.len() {
            3 => Some(Self::new(parts[2], parts[0], "", parts[1])),
            4 => Some(Self::new(parts[2], parts[0], parts[3], parts[1])),
            _ => None,
        }
    }

    pub fn station_id(&self) -> StationId {
        StationId {
            net: self.net.clone(),
            sta: self.sta.clone(),
        }
    }

    /// Whether this channel belongs to station `id`; the same as
    /// `self.station_id() == *id` without allocating.
    pub fn is_station(&self, id: &StationId) -> bool {
        self.net == id.net && self.sta == id.sta
    }

    /// The component code: the channel's last character (`Z`, `N`, `E`, `1`, `2`…).
    pub fn component(&self) -> char {
        self.cha.chars().last().unwrap_or('?')
    }

    /// Band + instrument code: the channel's first two characters (`HH`, `BH`, `EH`…).
    pub fn band_instrument(&self) -> &str {
        let n = self
            .cha
            .char_indices()
            .nth(2)
            .map(|(i, _)| i)
            .unwrap_or(self.cha.len());
        &self.cha[..n]
    }

    /// The same stream with a different component code.
    pub fn with_component(&self, c: char) -> Self {
        let mut out = self.clone();
        out.cha = format!("{}{}", self.band_instrument(), c);
        out
    }

    /// Whether this is a vertical component (`Z` or `3`).
    pub fn is_vertical(&self) -> bool {
        matches!(self.component(), 'Z' | '3')
    }

    /// Whether this is a horizontal component (`N`, `E`, `1`, `2`, `R`, `T`).
    pub fn is_horizontal(&self) -> bool {
        matches!(self.component(), 'N' | 'E' | '1' | '2' | 'R' | 'T')
    }

    /// The SeedLink selector for this stream: `LLCCC`, with `--` standing for
    /// an empty location (`00BHZ`, `--HHZ`).
    pub fn seedlink_selector(&self) -> String {
        let loc = if self.loc.is_empty() {
            "--".to_string()
        } else {
            self.loc.clone()
        };
        format!("{loc}{}", self.cha)
    }
}

impl fmt::Display for Nslc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}.{}", self.net, self.sta, self.loc, self.cha)
    }
}

impl StationId {
    pub fn new(net: &str, sta: &str) -> Self {
        Self {
            net: net.trim().to_string(),
            sta: sta.trim().to_string(),
        }
    }

    /// Parses `NET.STA`.
    pub fn parse(s: &str) -> Option<Self> {
        let (n, s) = s.trim().split_once('.')?;
        if s.is_empty() || s.contains('.') {
            return None;
        }
        Some(Self::new(n, s))
    }
}

impl fmt::Display for StationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.net, self.sta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dotted_and_normalises_location() {
        let a = Nslc::parse("IU.ANMO.00.BHZ").unwrap();
        assert_eq!(a, Nslc::new("IU", "ANMO", "00", "BHZ"));
        assert_eq!(a.to_string(), "IU.ANMO.00.BHZ");
        let b = Nslc::parse("TW.NACB..HHZ").unwrap();
        assert_eq!(b.loc, "");
        assert_eq!(b.to_string(), "TW.NACB..HHZ");
        assert_eq!(Nslc::parse("TW.NACB.--.HHZ").unwrap(), b);
    }

    #[test]
    fn parses_underscored_and_swarm_spacing() {
        assert_eq!(
            Nslc::parse("IU_ANMO_00_BHZ").unwrap(),
            Nslc::new("IU", "ANMO", "00", "BHZ")
        );
        assert_eq!(
            Nslc::parse("ANMO BHZ IU 00").unwrap(),
            Nslc::new("IU", "ANMO", "00", "BHZ")
        );
        assert_eq!(
            Nslc::parse("ANMO BHZ IU").unwrap(),
            Nslc::new("IU", "ANMO", "", "BHZ")
        );
        assert_eq!(Nslc::parse("IU.ANMO"), None);
        assert_eq!(Nslc::parse("IU..00.BHZ"), None);
    }

    #[test]
    fn component_helpers() {
        let a = Nslc::new("IU", "ANMO", "00", "BHZ");
        assert_eq!(a.component(), 'Z');
        assert_eq!(a.band_instrument(), "BH");
        assert!(a.is_vertical() && !a.is_horizontal());
        let n = a.with_component('N');
        assert_eq!(n.cha, "BHN");
        assert!(n.is_horizontal());
        assert_eq!(a.with_component('1').cha, "BH1");
        assert_eq!(a.station_id(), StationId::new("IU", "ANMO"));
    }

    #[test]
    fn seedlink_selector_uses_dashes_for_empty_location() {
        assert_eq!(
            Nslc::new("IU", "ANMO", "00", "BHZ").seedlink_selector(),
            "00BHZ"
        );
        assert_eq!(
            Nslc::new("TW", "NACB", "", "HHZ").seedlink_selector(),
            "--HHZ"
        );
    }

    #[test]
    fn is_station_agrees_with_comparing_station_ids() {
        let ids = [
            StationId::new("TW", "NACB"),
            StationId::new("TW", "NACBX"),
            StationId::new("TWX", "NACB"),
            StationId::new("", ""),
            StationId::new("IU", "TATO"),
        ];
        for n in [
            Nslc::new("TW", "NACB", "", "HHZ"),
            Nslc::new("TW", "NACB", "10", "HLE"),
            Nslc::new("TW", "NACBX", "", "HHZ"),
            Nslc::new("IU", "TATO", "00", "BHZ"),
            Nslc::default(),
        ] {
            for id in &ids {
                assert_eq!(n.is_station(id), n.station_id() == *id, "{n} {id}");
            }
        }
    }

    #[test]
    fn station_id_parse_display() {
        let s = StationId::parse("TW.NACB").unwrap();
        assert_eq!(s.to_string(), "TW.NACB");
        assert_eq!(StationId::parse("TW"), None);
        assert_eq!(StationId::parse("TW.NACB.00"), None);
    }

    #[test]
    fn ordering_is_lexicographic_by_field() {
        let mut v = [
            Nslc::new("TW", "B", "", "HHZ"),
            Nslc::new("IU", "Z", "", "BHZ"),
            Nslc::new("TW", "A", "", "HHZ"),
        ];
        v.sort();
        assert_eq!(v[0].net, "IU");
        assert_eq!(v[1].sta, "A");
    }
}
