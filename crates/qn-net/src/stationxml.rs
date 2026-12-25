//! A focused FDSN StationXML reader: stations, channels, overall
//! sensitivity and the first analogue poles-and-zeros stage.

use crate::fdsn::FdsnError;
use num_complex::Complex64;
use qn_core::{ChannelInfo, Paz, ResponseUnits, Station, StationId};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use std::collections::HashMap;

fn xml_err(e: impl std::fmt::Display) -> FdsnError {
    FdsnError::Xml(e.to_string())
}

/// Poles and zeros being collected from one `PolesZeros` element.
#[derive(Default)]
struct PzBuild {
    kind: String,
    norm: f64,
    norm_freq: f64,
    zeros: Vec<Complex64>,
    poles: Vec<Complex64>,
    units: String,
    current: Complex64,
}

/// Per-channel response state.
#[derive(Default)]
struct ChannelBuild {
    info: ChannelInfo,
    sens: Option<f64>,
    sens_freq: Option<f64>,
    sens_units: Option<String>,
    gain_product: Option<f64>,
    first_gain_freq: Option<f64>,
    pz: Option<PzBuild>,
    paz: Option<(PzBuild, bool)>,
}

#[derive(Default)]
struct Parser {
    stations: Vec<Station>,
    index: HashMap<StationId, usize>,
    net: String,
    sta: Option<Station>,
    cha: Option<ChannelBuild>,
    path: Vec<String>,
    text: String,
}

fn attr(e: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>, FdsnError> {
    for a in e.attributes() {
        let a = a.map_err(xml_err)?;
        if a.key.local_name().as_ref() == name {
            return Ok(Some(a.unescape_value().map_err(xml_err)?.into_owned()));
        }
    }
    Ok(None)
}

fn time_attr(e: &BytesStart<'_>, name: &[u8]) -> Result<Option<f64>, FdsnError> {
    match attr(e, name)? {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(None),
        Some(s) => qn_core::time::parse(&s)
            .map(Some)
            .ok_or_else(|| FdsnError::Xml(format!("bad date {s:?}"))),
    }
}

fn number(s: &str) -> Result<f64, FdsnError> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| FdsnError::Xml(format!("bad number {s:?}")))
}

impl Parser {
    /// Whether the element path ends with `names` (innermost last).
    fn at(&self, names: &[&str]) -> bool {
        self.path.len() >= names.len()
            && self.path[self.path.len() - names.len()..]
                .iter()
                .zip(names)
                .all(|(a, b)| a == b)
    }

    fn start(&mut self, e: &BytesStart<'_>) -> Result<(), FdsnError> {
        let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
        if self.path.is_empty() && name != "FDSNStationXML" {
            return Err(FdsnError::Xml(format!(
                "root element is <{name}>, not FDSNStationXML"
            )));
        }
        match name.as_str() {
            "Network" => self.net = attr(e, b"code")?.unwrap_or_default(),
            "Station" if self.at(&["Network"]) => {
                let code = attr(e, b"code")?.unwrap_or_default();
                self.sta = Some(Station::new(&self.net, &code, 0.0, 0.0, 0.0));
            }
            "Channel" if self.at(&["Station"]) => {
                self.cha = Some(ChannelBuild {
                    info: ChannelInfo {
                        loc: attr(e, b"locationCode")?
                            .unwrap_or_default()
                            .trim()
                            .to_string(),
                        cha: attr(e, b"code")?.unwrap_or_default(),
                        start: time_attr(e, b"startDate")?,
                        end: time_attr(e, b"endDate")?,
                        ..Default::default()
                    },
                    ..Default::default()
                });
            }
            "PolesZeros" if self.at(&["Stage"]) => {
                if let Some(c) = self.cha.as_mut()
                    && c.paz.is_none()
                {
                    c.pz = Some(PzBuild::default());
                }
            }
            "Zero" | "Pole" => {
                if let Some(pz) = self.cha.as_mut().and_then(|c| c.pz.as_mut()) {
                    pz.current = Complex64::new(0.0, 0.0);
                }
            }
            _ => {}
        }
        self.path.push(name);
        self.text.clear();
        Ok(())
    }

    fn end(&mut self) -> Result<(), FdsnError> {
        let text = std::mem::take(&mut self.text);
        let t = text.trim();
        let Some(name) = self.path.last().cloned() else {
            return Err(FdsnError::Xml("unbalanced end tag".into()));
        };
        let n = name.as_str();
        let sta_field = self.at(&["Station", n]);
        let site_name = self.at(&["Station", "Site", "Name"]);
        let in_pz = self.at(&["PolesZeros", n]);
        let in_zp = self.at(&["PolesZeros", "Zero", n]) || self.at(&["PolesZeros", "Pole", n]);
        let in_units = self.at(&["PolesZeros", "InputUnits", "Name"]);
        let sens = self.at(&["InstrumentSensitivity", n]);
        let sens_units = self.at(&["InstrumentSensitivity", "InputUnits", "Name"]);
        let chan = self.at(&["Channel", n]);
        let gain = self.at(&["Stage", "StageGain", n]);
        let channel_done = self.at(&["Station", "Channel"]);
        let station_done = self.at(&["Network", "Station"]);

        if let Some(s) = self.sta.as_mut() {
            match n {
                "Latitude" if sta_field => s.lat = number(t)?,
                "Longitude" if sta_field => s.lon = number(t)?,
                "Elevation" if sta_field => s.elev_m = number(t)?,
                "Name" if site_name => s.name = t.to_string(),
                _ => {}
            }
        }
        if let Some(c) = self.cha.as_mut() {
            if chan {
                match n {
                    "Depth" => c.info.depth_m = number(t)?,
                    "Azimuth" => c.info.azimuth = number(t)?,
                    "Dip" => c.info.dip = number(t)?,
                    "SampleRate" => c.info.rate = number(t)?,
                    _ => {}
                }
            } else if sens {
                match n {
                    "Value" => c.sens = Some(number(t)?),
                    "Frequency" => c.sens_freq = Some(number(t)?),
                    _ => {}
                }
            } else if sens_units {
                c.sens_units = Some(t.to_string());
            } else if gain {
                match n {
                    "Value" => c.gain_product = Some(c.gain_product.unwrap_or(1.0) * number(t)?),
                    "Frequency" if c.first_gain_freq.is_none() => {
                        c.first_gain_freq = Some(number(t)?)
                    }
                    _ => {}
                }
            }
            if let Some(pz) = c.pz.as_mut() {
                if in_zp {
                    match n {
                        "Real" => pz.current.re = number(t)?,
                        "Imaginary" => pz.current.im = number(t)?,
                        _ => {}
                    }
                } else if in_units {
                    pz.units = t.to_string();
                } else if in_pz {
                    match n {
                        "PzTransferFunctionType" => pz.kind = t.to_ascii_uppercase(),
                        "NormalizationFactor" => pz.norm = number(t)?,
                        "NormalizationFrequency" => pz.norm_freq = number(t)?,
                        "Zero" => pz.zeros.push(pz.current),
                        "Pole" => pz.poles.push(pz.current),
                        _ => {}
                    }
                }
            }
            if n == "PolesZeros"
                && let Some(pz) = c.pz.take()
                && pz.kind.contains("LAPLACE")
            {
                let hertz = pz.kind.contains("HERTZ");
                c.paz = Some((pz, hertz));
            }
        }
        if n == "Channel"
            && channel_done
            && let (Some(c), Some(s)) = (self.cha.take(), self.sta.as_mut())
        {
            s.channels.push(finish_channel(c));
        } else if n == "Station"
            && station_done
            && let Some(s) = self.sta.take()
        {
            self.add_station(s);
        }
        self.path.pop();
        Ok(())
    }

    fn add_station(&mut self, s: Station) {
        match self.index.get(&s.id) {
            Some(&i) => {
                let have = &mut self.stations[i];
                if have.name.is_empty() {
                    have.name = s.name;
                }
                have.channels.extend(s.channels);
            }
            None => {
                self.index.insert(s.id.clone(), self.stations.len());
                self.stations.push(s);
            }
        }
    }
}

fn finish_channel(c: ChannelBuild) -> ChannelInfo {
    let mut info = c.info;
    let pz_units = c
        .paz
        .as_ref()
        .map(|(pz, _)| pz.units.clone())
        .filter(|u| !u.is_empty());
    let units_name = c.sens_units.or(pz_units);
    let (units, per_si) = units_name
        .as_deref()
        .map_or((ResponseUnits::default(), 1.0), ResponseUnits::from_seed);
    info.units = units;
    info.sensitivity = c.sens.or(c.gain_product).map(|s| s * per_si);
    info.sensitivity_freq = if c.sens.is_some() {
        c.sens_freq
    } else {
        c.first_gain_freq
    };
    info.paz = c.paz.map(|(pz, hertz)| Paz {
        zeros: pz.zeros,
        poles: pz.poles,
        normalization: pz.norm,
        normalization_freq: pz.norm_freq,
        sensitivity: info.sensitivity.unwrap_or(0.0),
        sensitivity_freq: info.sensitivity_freq.unwrap_or(pz.norm_freq),
        input_units: info.units.clone(),
        hertz,
    });
    info
}

/// Parses FDSN StationXML into stations (one per network + station code;
/// epochs merged), channels with `rate`, orientation, depth, epoch,
/// `InstrumentSensitivity` (falling back to the product of stage gains) and
/// the first `LAPLACE` poles-and-zeros stage as [`Paz`] (`hertz` for
/// `LAPLACE (HERTZ)`; `DIGITAL (Z-TRANSFORM)` stages are skipped).
/// `Paz::sensitivity` is 0 when the response has no gain at all.
pub fn parse_station_xml(xml: &str) -> Result<Vec<Station>, FdsnError> {
    let mut r = Reader::from_str(xml);
    r.config_mut().check_end_names = true;
    let mut p = Parser::default();
    let mut saw_root = false;
    loop {
        match r.read_event().map_err(xml_err)? {
            Event::Start(e) => {
                saw_root = true;
                p.start(&e)?;
            }
            Event::Empty(e) => {
                saw_root = true;
                p.start(&e)?;
                p.end()?;
            }
            Event::End(_) => p.end()?,
            Event::Text(t) => p.text.push_str(&t.decode().map_err(xml_err)?),
            Event::CData(t) => p.text.push_str(&t.decode().map_err(xml_err)?),
            Event::GeneralRef(g) => {
                if let Some(c) = g.resolve_char_ref().map_err(xml_err)? {
                    p.text.push(c);
                } else {
                    let name = g.decode().map_err(xml_err)?;
                    match quick_xml::escape::resolve_predefined_entity(&name) {
                        Some(s) => p.text.push_str(s),
                        None => return Err(FdsnError::Xml(format!("unknown entity &{name};"))),
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !saw_root {
        return Err(FdsnError::Xml("empty document".into()));
    }
    if !p.path.is_empty() {
        return Err(FdsnError::Xml(format!(
            "document ends inside <{}>",
            p.path.join("/")
        )));
    }
    Ok(p.stations)
}
