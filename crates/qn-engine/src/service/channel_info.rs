//! Channel QC and the per-channel details report.

use qn_core::{ChannelInfo, Epoch, Nslc};

use crate::sources::SourceProtocol;
use crate::stations::add_metadata_spans;

use super::Actor;
use super::api::{
    ChannelBufferInfo, ChannelDetailsReport, ChannelEventInfo, ChannelEventPickInfo,
    ChannelQcIssue, ChannelResponseDetails, ChannelSourceInfo, EngineEvent, StationQcIssue,
};

impl Actor {
    pub(super) fn refresh_station_qc(&mut self, force_emit: bool) {
        let now = self.effective_now();
        let (t0, t1) = if self.offline_mode {
            let Some((s0, s1)) = self.offline_span else {
                return;
            };
            qc_window(s0, s1)
        } else {
            (now - 180.0, now)
        };
        if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
            return;
        }
        let mut traces = Vec::new();
        for nslc in &self.subscribed {
            if let Some(buffer) = self.store.buffer(nslc) {
                traces.extend(buffer.extract(t0, t1));
            }
        }
        let flagged = qn_pipeline::qc::scan_qc(&traces);
        let issues: Vec<StationQcIssue> = flagged
            .stations
            .into_iter()
            .map(|(sid, issue)| StationQcIssue {
                station: sid.to_string(),
                reason: issue.code().to_string(),
            })
            .collect();
        let channels: Vec<ChannelQcIssue> = flagged
            .channels
            .into_iter()
            .map(|(nslc, issue)| ChannelQcIssue {
                nslc: nslc.to_string(),
                reason: issue.code().to_string(),
            })
            .collect();
        if force_emit || issues != self.last_station_qc || channels != self.last_channel_qc {
            self.last_station_qc = issues.clone();
            self.last_channel_qc = channels.clone();
            self.emit(EngineEvent::StationQc {
                stations: issues,
                channels,
            });
        }
    }

    pub(super) fn inspect_channel_details(
        &self,
        nslc: &Nslc,
        req_t0: Option<Epoch>,
        req_t1: Option<Epoch>,
    ) -> ChannelDetailsReport {
        let now = self.effective_now();
        let sid = nslc.station_id();
        let station = self.stations.iter().find(|s| s.id == sid);

        let mut sibling_channels: Vec<String> = self
            .subscribed
            .iter()
            .filter(|n| n.is_station(&sid))
            .map(ToString::to_string)
            .collect();
        if let Some(st) = station {
            for ch in &st.channels {
                let key = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha).to_string();
                if !sibling_channels.contains(&key) {
                    sibling_channels.push(key);
                }
            }
        }
        sibling_channels.sort();
        sibling_channels.dedup();

        // Buffer & coverage stats
        let (buf_start, buf_end, segments, gaps, samples, buf_rate) =
            if let Some(buf) = self.store.buffer(nslc) {
                let segs = buf.segments();
                let n_seg = segs.len();
                let n_samples: usize = segs.iter().map(|s| s.data.len()).sum();
                let rate = segs
                    .last()
                    .map(|s| s.rate)
                    .filter(|r| r.is_finite() && *r > 0.0);
                let start = buf.start().filter(|t| t.is_finite());
                let end = buf.end().filter(|t| t.is_finite());
                // Clock tears split segments but are not gaps.
                (start, end, n_seg, buf.gaps().len(), n_samples, rate)
            } else {
                (None, None, 0, 0, 0, None)
            };
        let buf_duration_s = match (buf_start, buf_end) {
            (Some(a), Some(b)) if b > a => b - a,
            _ => 0.0,
        };

        // Choose inspection window for QC & response lookup
        let (inspect_t0, inspect_t1) = match (req_t0, req_t1) {
            (Some(a), Some(b)) if a.is_finite() && b.is_finite() && b > a => Some(qc_window(a, b)),
            _ => match (buf_start, buf_end) {
                (Some(a), Some(b)) if b > a => Some(qc_window(a, b)),
                _ => None,
            },
        }
        .unzip();

        // Run quantitative QC on the longest contiguous trace in the inspected window
        let qc = match (self.store.buffer(nslc), inspect_t0, inspect_t1) {
            (Some(buf), Some(a), Some(b)) => {
                let extracted = buf.extract(a, b);
                extracted
                    .iter()
                    .max_by_key(|tr| tr.data.len())
                    .map(qn_pipeline::qc::inspect_trace_qc)
            }
            _ => None,
        };
        let qc_status = match &qc {
            None => "no_data".to_string(),
            Some(m) if m.finite_count == 0 => "no_data".to_string(),
            Some(m) => m
                .issue
                .map_or_else(|| "pass".to_string(), |i| i.code().to_string()),
        };
        let sid_str = sid.to_string();
        let station_qc_issue = self
            .last_station_qc
            .iter()
            .find(|item| item.station == sid_str)
            .map(|item| item.reason.clone());

        // Source info
        let source = if self.offline_mode {
            if !self.offline_files.is_empty() {
                ChannelSourceInfo {
                    mode: "file".into(),
                    name: self.offline_files.join(", "),
                    protocol: "file".into(),
                    endpoint: String::new(),
                    files: self.offline_files.clone(),
                    latency_s: None,
                }
            } else {
                ChannelSourceInfo {
                    mode: "history".into(),
                    name: "FDSN / WaveServer".into(),
                    protocol: "fdsn".into(),
                    endpoint: String::new(),
                    files: Vec::new(),
                    latency_s: None,
                }
            }
        } else {
            let matched_src = self
                .sources
                .iter()
                .find(|src| src.subscribed.contains(nslc))
                .or_else(|| {
                    self.sources
                        .iter()
                        .find(|src| src.stations.iter().any(|st| st.id == sid))
                });
            let latency_s = buf_end.and_then(|end| {
                let lat = now - end;
                lat.is_finite().then_some(lat.max(0.0))
            });
            match matched_src {
                Some(src) => {
                    let protocol = match src.config.protocol {
                        SourceProtocol::Seedlink => "seedlink",
                        SourceProtocol::Fdsn => "fdsn",
                        SourceProtocol::Winston => "winston",
                        SourceProtocol::Earthworm => "earthworm",
                    };
                    let endpoint = match src.config.protocol {
                        SourceProtocol::Fdsn => src
                            .config
                            .effective_fdsn()
                            .unwrap_or_else(|| src.config.endpoint.trim())
                            .to_string(),
                        _ => {
                            let host = src.config.effective_host();
                            if host.is_empty() {
                                src.config.effective_fdsn().unwrap_or_default().to_string()
                            } else {
                                host
                            }
                        }
                    };
                    ChannelSourceInfo {
                        mode: "live".into(),
                        name: src.config.name.clone(),
                        protocol: protocol.into(),
                        endpoint,
                        files: Vec::new(),
                        latency_s,
                    }
                }
                None => ChannelSourceInfo {
                    mode: "live".into(),
                    name: self.aggregate_source_name().unwrap_or_default(),
                    protocol: "seedlink".into(),
                    endpoint: String::new(),
                    files: Vec::new(),
                    latency_s,
                },
            }
        };

        // Response details at reference epoch (origin time if finite, else midpoint of window, else now)
        let mid_window = match (inspect_t0, inspect_t1) {
            (Some(a), Some(b)) => Some(0.5 * (a + b)),
            _ => None,
        };
        let ref_epoch = self
            .session
            .workspace()
            .current()
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .or(mid_window)
            .unwrap_or(now);

        let in_force = station.and_then(|s| s.channel(nslc, Some(ref_epoch)));
        // The sensor's direction reads from any epoch, its response does not.
        let ch_info = in_force.or_else(|| station.and_then(|s| s.channel(nslc, None)));

        let hit = crate::responses::lookup_response_hit(nslc, ref_epoch);
        let elsewhen = |mut spans| {
            add_metadata_spans(&mut spans, &self.stations, nslc, ChannelInfo::has_response);
            spans
        };
        let response = match hit.lookup {
            crate::responses::ResponseLookup::Matched(ep) => {
                let sens = ep.overall_sensitivity();
                let mut zeros_count = 0usize;
                let mut poles_count = 0usize;
                let mut norm_a0 = None;
                let mut has_paz = false;
                for stg in &ep.stages {
                    if let Some(qn_dsp::RespFilter::Paz(p)) = &stg.filter {
                        has_paz = true;
                        zeros_count += p.zeros.len();
                        poles_count += p.poles.len();
                        if norm_a0.is_none() && p.a0.is_finite() {
                            norm_a0 = Some(p.a0);
                        }
                    }
                }
                ChannelResponseDetails {
                    status: "matched_db".into(),
                    format: ep.format.clone(),
                    source_file: ep.source_file.clone(),
                    sensitivity: (sens.is_finite() && sens != 0.0).then_some(sens),
                    sensitivity_freq: ep.sensitivity.map(|(_, f)| f).filter(|f| f.is_finite()),
                    input_units: ep.input_units().to_string(),
                    epoch_start: ep.start.is_finite().then_some(ep.start),
                    epoch_end: ep.end.filter(|e| e.is_finite()),
                    stage_count: ep.stages.len(),
                    has_paz,
                    zeros_count,
                    poles_count,
                    normalization_a0: norm_a0,
                    available_epochs: Vec::new(),
                    temporary: hit.temporary,
                }
            }
            crate::responses::ResponseLookup::OutOfRange(spans) => {
                metadata_response_or(in_force, elsewhen(spans))
            }
            crate::responses::ResponseLookup::NotFound => {
                metadata_response_or(in_force, elsewhen(Vec::new()))
            }
        };

        // Current event participation
        let view = self.session.view();
        let origin = view.origin.as_ref();
        let here = |nslc: &str| Nslc::parse(nslc).is_some_and(|n| n.is_station(&sid));
        let arrivals: Vec<_> = origin
            .iter()
            .flat_map(|o| &o.arrivals)
            .filter(|a| here(&a.nslc))
            .collect();
        let (dist_km, azimuth_deg) = match (
            origin.and_then(|o| o.lat.zip(o.lon)),
            station.filter(|s| s.lat.is_finite() && s.lon.is_finite()),
        ) {
            (Some((lat, lon)), Some(s)) => {
                let (d, az, _) = qn_core::geo::distance_azimuth(lat, lon, s.lat, s.lon);
                (d.is_finite().then_some(d), az.is_finite().then_some(az))
            }
            _ => (None, None),
        };
        let used_in_magnitudes = if origin.is_some() {
            view.magnitudes
                .iter()
                .filter(|m| m.value.is_some() && m.stations.contains(&sid_str))
                .map(|m| m.mag_type.clone())
                .collect()
        } else {
            Vec::new()
        };
        let picks = view
            .picks
            .iter()
            .filter(|p| here(&p.nslc))
            .map(|p| {
                let arrival = arrivals
                    .iter()
                    .find(|a| a.phase.as_deref() == Some(p.phase.as_str()));
                ChannelEventPickInfo {
                    phase: p.phase.clone(),
                    time: p.time,
                    nslc: p.nslc.clone(),
                    method: p.method.clone(),
                    weight: p.weight,
                    residual: arrival.and_then(|a| a.residual),
                    used: arrival.is_some_and(|a| a.used),
                }
            })
            .collect();

        let sample_rate = buf_rate.or_else(|| {
            ch_info
                .map(|c| c.rate)
                .filter(|r| r.is_finite() && *r > 0.0)
        });

        ChannelDetailsReport {
            nslc: nslc.to_string(),
            net: nslc.net.clone(),
            sta: nslc.sta.clone(),
            loc: nslc.loc.clone(),
            cha: nslc.cha.clone(),
            station_name: station.map(|s| s.name.clone()).unwrap_or_default(),
            lat: station.map(|s| s.lat).filter(|v| v.is_finite()),
            lon: station.map(|s| s.lon).filter(|v| v.is_finite()),
            elev_m: station.map(|s| s.elev_m).filter(|v| v.is_finite()),
            sample_rate,
            azimuth: ch_info.map(|c| c.azimuth).filter(|v| v.is_finite()),
            dip: ch_info.map(|c| c.dip).filter(|v| v.is_finite()),
            sibling_channels,
            source,
            buffer: ChannelBufferInfo {
                start: buf_start,
                end: buf_end,
                duration_s: buf_duration_s,
                segments,
                gaps,
                samples,
                inspect_t0,
                inspect_t1,
            },
            qc_status,
            station_qc_issue,
            qc,
            response,
            event: ChannelEventInfo {
                has_origin: origin.is_some(),
                dist_km,
                azimuth_deg,
                used_in_locate: arrivals.iter().any(|a| a.used),
                used_in_magnitudes,
                picks,
            },
        }
    }
}

/// The QC window of `[t0, t1]`: its centred 600 s when it is longer.
fn qc_window(t0: Epoch, t1: Epoch) -> (Epoch, Epoch) {
    if t1 - t0 > 600.0 {
        let mid = 0.5 * (t0 + t1);
        ((mid - 300.0).max(t0), (mid + 300.0).min(t1))
    } else {
        (t0, t1)
    }
}

/// The response of the station metadata `ch` in force when it has a gain or
/// poles and zeros; else none: `out_of_range` with the epochs known at other
/// times (`available_epochs`), `missing` without any.
fn metadata_response_or(
    ch: Option<&ChannelInfo>,
    available_epochs: Vec<crate::responses::ResponseEpochSpan>,
) -> ChannelResponseDetails {
    match ch {
        Some(ch)
            if ch.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0) || ch.paz.is_some() =>
        {
            response_from_channel_info(ch)
        }
        _ => ChannelResponseDetails {
            status: if available_epochs.is_empty() {
                "missing".into()
            } else {
                "out_of_range".into()
            },
            available_epochs,
            ..ChannelResponseDetails::default()
        },
    }
}

fn response_from_channel_info(ch: &ChannelInfo) -> ChannelResponseDetails {
    let units = match &ch.units {
        qn_core::ResponseUnits::Velocity => "M/S".to_string(),
        qn_core::ResponseUnits::Acceleration => "M/S**2".to_string(),
        qn_core::ResponseUnits::Displacement => "M".to_string(),
        qn_core::ResponseUnits::Other(s) => s.clone(),
    };
    let (has_paz, zeros_count, poles_count, normalization_a0, sens, sens_freq) = match &ch.paz {
        Some(p) => (
            true,
            p.zeros.len(),
            p.poles.len(),
            p.normalization.is_finite().then_some(p.normalization),
            ch.sensitivity
                .or(Some(p.sensitivity))
                .filter(|v| v.is_finite() && *v != 0.0),
            ch.sensitivity_freq
                .or(Some(p.sensitivity_freq))
                .filter(|v| v.is_finite()),
        ),
        None => (
            false,
            0,
            0,
            None,
            ch.sensitivity.filter(|v| v.is_finite() && *v != 0.0),
            ch.sensitivity_freq.filter(|v| v.is_finite()),
        ),
    };
    ChannelResponseDetails {
        status: "matched_metadata".into(),
        format: "StationXML".into(),
        sensitivity: sens,
        sensitivity_freq: sens_freq,
        input_units: units,
        epoch_start: ch.start.filter(|v| v.is_finite()),
        epoch_end: ch.end.filter(|v| v.is_finite()),
        stage_count: if has_paz { 1 } else { 0 },
        has_paz,
        zeros_count,
        poles_count,
        normalization_a0,
        ..ChannelResponseDetails::default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, PoisonError};

    use crossbeam_channel::{Receiver, unbounded};
    use qn_core::{Paz, Phase, ResponseUnits, Station, StationId, Trace};

    use crate::responses::{
        INSTALL_TEST_LOCK, ResponseOrigin, ResponseStore, import_stationxml_str, install_responses,
        install_temporary_responses, parse_stationxml_responses,
    };
    use crate::service::{EngineConfig, ManualClock};

    use super::*;

    /// 2023-01-01T00:00:00Z.
    const NOW: Epoch = 1_672_531_200.0;

    /// An actor with no worker threads or sources, on a clock at [`NOW`].
    fn actor() -> (Actor, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(NOW)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, rx)
    }

    fn wave(n: usize, a: f64) -> Vec<f32> {
        (0..n)
            .map(|i| ((i as f64 * 0.31).sin() * a + (i as f64 * 0.017).cos() * a * 0.3) as f32)
            .collect()
    }

    fn insert(actor: &mut Actor, nslc: &Nslc, t0: Epoch, rate: f64, data: Vec<f32>) {
        actor
            .store
            .insert_live(Trace::new(nslc.clone(), t0, rate, data), NOW);
    }

    /// QZ.SNAP: HHZ has a multi-stage response in the store, HHN only an
    /// epoch that ended in 2015, HH2 the same plus poles and zeros in the
    /// station metadata, HHE a gain in the station metadata only, HH1
    /// nothing.
    const RESPONSES_XML: &str = r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="QZ"><Station code="SNAP">
    <Channel code="HHZ" locationCode="" startDate="2020-01-01T00:00:00Z">
      <Response>
        <InstrumentSensitivity><Value>1500.0</Value><Frequency>1.0</Frequency>
          <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity>
        <Stage number="1">
          <PolesZeros>
            <InputUnits><Name>M/S</Name></InputUnits>
            <OutputUnits><Name>V</Name></OutputUnits>
            <PzTransferFunctionType>LAPLACE (RADIANS/SECOND)</PzTransferFunctionType>
            <NormalizationFactor>2.0</NormalizationFactor>
            <NormalizationFrequency>1.0</NormalizationFrequency>
            <Zero number="0"><Real>0</Real><Imaginary>0</Imaginary></Zero>
            <Pole number="0"><Real>-0.037</Real><Imaginary>0.037</Imaginary></Pole>
            <Pole number="1"><Real>-0.037</Real><Imaginary>-0.037</Imaginary></Pole>
          </PolesZeros>
          <StageGain><Value>1500.0</Value><Frequency>1.0</Frequency></StageGain>
        </Stage>
      </Response>
    </Channel>
    <Channel code="HHN" locationCode="" startDate="2010-01-01T00:00:00Z" endDate="2015-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>700.0</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
    <Channel code="HH2" locationCode="" startDate="2010-01-01T00:00:00Z" endDate="2015-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>700.0</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#;

    fn snap(cha: &str) -> Nslc {
        Nslc::new("QZ", "SNAP", "", cha)
    }

    fn snap_station() -> Station {
        let channel = |cha: &str| ChannelInfo {
            cha: cha.into(),
            rate: 20.0,
            azimuth: 0.0,
            dip: -90.0,
            start: Some(1.5e9),
            ..ChannelInfo::default()
        };
        Station {
            id: StationId::new("QZ", "SNAP"),
            lat: 24.5,
            lon: 121.25,
            elev_m: 150.0,
            name: "Snapshot Hill".into(),
            channels: vec![
                channel("HHZ"),
                channel("HHN"),
                ChannelInfo {
                    sensitivity: Some(900.0),
                    sensitivity_freq: Some(5.0),
                    units: ResponseUnits::Acceleration,
                    azimuth: 90.0,
                    dip: 0.0,
                    ..channel("HHE")
                },
                ChannelInfo {
                    paz: Some(Paz {
                        zeros: vec![num_complex::Complex64::new(0.0, 0.0)],
                        poles: vec![num_complex::Complex64::new(-1.0, 1.0)],
                        normalization: 3.0,
                        normalization_freq: 1.0,
                        sensitivity: 800.0,
                        sensitivity_freq: 2.0,
                        input_units: ResponseUnits::Velocity,
                        hertz: false,
                    }),
                    ..channel("HH2")
                },
            ],
        }
    }

    const CHANNEL_DETAILS_SNAPSHOT: &str = r#"{
  "nslc": "QZ.SNAP..HHZ",
  "net": "QZ",
  "sta": "SNAP",
  "loc": "",
  "cha": "HHZ",
  "station_name": "Snapshot Hill",
  "lat": 24.5,
  "lon": 121.25,
  "elev_m": 150.0,
  "sample_rate": 20.0,
  "azimuth": 0.0,
  "dip": -90.0,
  "sibling_channels": [
    "QZ.SNAP..HH2",
    "QZ.SNAP..HHE",
    "QZ.SNAP..HHN",
    "QZ.SNAP..HHZ",
    "QZ.SNAP..HHZ1"
  ],
  "source": {
    "mode": "live",
    "name": "",
    "protocol": "seedlink",
    "endpoint": "",
    "files": [],
    "latency_s": 100.0
  },
  "buffer": {
    "start": 1672530300.0,
    "end": 1672531100.0,
    "duration_s": 800.0,
    "segments": 2,
    "gaps": 1,
    "samples": 15800,
    "inspect_t0": 1672530400.0,
    "inspect_t1": 1672531000.0
  },
  "qc_status": "pass",
  "station_qc_issue": null,
  "qc": {
    "issue": null,
    "sample_count": 8000,
    "finite_count": 8000,
    "sample_rate": 20.0,
    "duration_s": 400.0,
    "min": -1039.452392578125,
    "max": 1039.7366943359375,
    "mean": -0.33723968231491747,
    "rms": 590.973518596499,
    "peak_to_peak": 2079.1890869140625,
    "all_integer": false,
    "same_consecutive_pct": 0.0,
    "clipped_pct": 0.0125,
    "local_ac_2s": 1493.4615478515625,
    "baseline_iqr_2s": 336.4263000488281,
    "baseline_p95_2s": 493.4261474609375,
    "baseline_p95_10s": 273.8383560180664,
    "drift_iqr_ratio": 0.22526612789783462,
    "drift_p95_ratio": 0.33039092849143775,
    "drift_10s_ratio": 0.1833581563663289,
    "lp_hf_db": null,
    "ulp_lp_db": null,
    "block_median_crossings": null,
    "block_median_trend_r2": null
  },
  "response": {
    "status": "matched_db",
    "format": "StationXML",
    "source_file": "FDSN (test)",
    "sensitivity": 1500.0,
    "sensitivity_freq": 1.0,
    "input_units": "M/S",
    "epoch_start": 1577836800.0,
    "epoch_end": null,
    "stage_count": 1,
    "has_paz": true,
    "zeros_count": 1,
    "poles_count": 2,
    "normalization_a0": 2.0,
    "available_epochs": [],
    "temporary": false
  },
  "event": {
    "has_origin": false,
    "dist_km": null,
    "azimuth_deg": null,
    "used_in_locate": false,
    "used_in_magnitudes": [],
    "picks": [
      {
        "phase": "P",
        "time": 1672530600.0,
        "nslc": "QZ.SNAP..HHZ",
        "method": "manual",
        "weight": 0,
        "residual": null,
        "used": false
      },
      {
        "phase": "S",
        "time": 1672530620.0,
        "nslc": "QZ.SNAP..HHN",
        "method": "manual",
        "weight": 0,
        "residual": null,
        "used": false
      }
    ]
  }
}"#;

    const MISSING_RESPONSE: &str = r#"{"status":"missing","format":"","source_file":"","sensitivity":null,"sensitivity_freq":null,"input_units":"","epoch_start":null,"epoch_end":null,"stage_count":0,"has_paz":false,"zeros_count":0,"poles_count":0,"normalization_a0":null,"available_epochs":[],"temporary":false}"#;

    /// The report of a station with a store response, a buffer with a gap,
    /// QC over the centred 600 s, and two picks.
    #[test]
    fn channel_details_report_snapshot() {
        let _guard = INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        install_responses(ResponseStore::open_in_memory().unwrap());
        assert_eq!(
            import_stationxml_str(RESPONSES_XML, "FDSN (test)").unwrap(),
            3
        );

        let (mut actor, _rx) = actor();
        actor.stations = vec![snap_station()];
        actor.subscribed = vec![snap("HHE"), snap("HHZ"), snap("HHZ1")];
        insert(
            &mut actor,
            &snap("HHZ"),
            NOW - 900.0,
            20.0,
            wave(20 * 500, 800.0),
        );
        insert(
            &mut actor,
            &snap("HHZ"),
            NOW - 390.0,
            20.0,
            vec![7.0; 20 * 290],
        );
        let _ = actor.session.place(snap("HHZ"), Phase::P, NOW - 600.0);
        let _ = actor.session.place(snap("HHN"), Phase::S, NOW - 580.0);

        let report = actor.inspect_channel_details(&snap("HHZ"), None, None);
        assert_eq!(
            serde_json::to_string_pretty(&report).unwrap(),
            CHANNEL_DETAILS_SNAPSHOT
        );

        let response = |nslc: &Nslc| {
            let report = actor.inspect_channel_details(nslc, None, None);
            serde_json::to_string(&report.response).unwrap()
        };
        // Only an epoch that ended: its span.
        let ended = r#"{"status":"out_of_range","format":"","source_file":"","sensitivity":null,"sensitivity_freq":null,"input_units":"","epoch_start":null,"epoch_end":null,"stage_count":0,"has_paz":false,"zeros_count":0,"poles_count":0,"normalization_a0":null,"available_epochs":[{"start":1262304000.0,"end":1420070400.0,"source_file":"FDSN (test)","format":"StationXML"}],"temporary":false}"#;
        assert_eq!(response(&snap("HHN")), ended);
        // An ended epoch and poles and zeros in the metadata: the metadata.
        assert_eq!(
            response(&snap("HH2")),
            r#"{"status":"matched_metadata","format":"StationXML","source_file":"","sensitivity":800.0,"sensitivity_freq":2.0,"input_units":"M/S","epoch_start":1500000000.0,"epoch_end":null,"stage_count":1,"has_paz":true,"zeros_count":1,"poles_count":1,"normalization_a0":3.0,"available_epochs":[],"temporary":false}"#
        );
        // No epoch, a gain in the metadata: the metadata.
        assert_eq!(
            response(&snap("HHE")),
            r#"{"status":"matched_metadata","format":"StationXML","source_file":"","sensitivity":900.0,"sensitivity_freq":5.0,"input_units":"M/S**2","epoch_start":1500000000.0,"epoch_end":null,"stage_count":0,"has_paz":false,"zeros_count":0,"poles_count":0,"normalization_a0":null,"available_epochs":[],"temporary":false}"#
        );
        // No epoch of its own, but one of its station's HH channels ended.
        assert_eq!(response(&snap("HH1")), ended);
        // Nothing anywhere.
        assert_eq!(
            response(&Nslc::new("QZ", "GONE", "", "BHZ")),
            MISSING_RESPONSE
        );
    }

    /// A temporary epoch answers before a saved one of the same channel and
    /// says so; once it is removed the saved one answers again.
    #[test]
    fn channel_details_mark_a_temporary_response() {
        let _guard = INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let saved = ResponseStore::open_in_memory().unwrap();
        let temporary = ResponseStore::open_temporary().unwrap();
        install_responses(saved.clone());
        install_temporary_responses(temporary.clone());
        let xml = |value: f64| {
            format!(
                r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="QZ"><Station code="TEMP">
    <Channel code="HHZ" locationCode="" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>{value}</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
            )
        };
        let parsed = |value, label| parse_stationxml_responses(&xml(value), label).unwrap();
        saved
            .insert_epochs(parsed(100.0, "saved.xml"), ResponseOrigin::User)
            .unwrap();
        temporary
            .insert_epochs(parsed(200.0, "temp.xml"), ResponseOrigin::User)
            .unwrap();

        let (actor, _rx) = actor();
        let nslc = Nslc::new("QZ", "TEMP", "", "HHZ");
        let response = actor.inspect_channel_details(&nslc, None, None).response;
        assert_eq!(response.status, "matched_db");
        assert!(response.temporary);
        assert_eq!(response.source_file, "temp.xml");
        assert_eq!(response.sensitivity, Some(200.0));

        temporary.clear().unwrap();
        let response = actor.inspect_channel_details(&nslc, None, None).response;
        assert_eq!(response.status, "matched_db");
        assert!(!response.temporary);
        assert_eq!(response.source_file, "saved.xml");
        assert_eq!(response.sensitivity, Some(100.0));
    }

    /// Metadata of another time is not the response of these data: the
    /// details say so and name the dates it covers.
    #[test]
    fn channel_details_name_metadata_of_another_time() {
        let _guard = INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        install_responses(ResponseStore::open_in_memory().unwrap());
        install_temporary_responses(ResponseStore::open_temporary().unwrap());
        let (mut actor, _rx) = actor();
        let mut station = Station::new("QZ", "ENDED", 24.0, 121.0, 0.0);
        station.channels.push(ChannelInfo {
            cha: "HHZ".into(),
            azimuth: 12.0,
            sensitivity: Some(900.0),
            start: Some(100.0),
            end: Some(200.0),
            ..ChannelInfo::default()
        });
        actor.stations = vec![station];
        let nslc = Nslc::new("QZ", "ENDED", "", "HHZ");
        let report = actor.inspect_channel_details(&nslc, Some(300.0), Some(400.0));
        assert_eq!(report.response.status, "out_of_range");
        assert_eq!(report.response.sensitivity, None);
        let spans = report.response.available_epochs.iter();
        let spans: Vec<_> = spans.map(|s| (s.start, s.end)).collect();
        assert_eq!(spans, [(100.0, Some(200.0))]);
        // The sensor's direction still shows.
        assert_eq!(report.azimuth, Some(12.0));
        let report = actor.inspect_channel_details(&nslc, Some(120.0), Some(150.0));
        assert_eq!(report.response.status, "matched_metadata");
        assert_eq!(report.response.sensitivity, Some(900.0));
    }

    /// A clock tear (a seam under one sample) splits the buffer but is not a
    /// gap; one missing sample is.
    #[test]
    fn channel_details_count_missing_samples_not_clock_tears() {
        let (mut actor, _rx) = actor();
        let hhz = snap("HHZ");
        insert(&mut actor, &hhz, NOW - 100.0, 20.0, wave(20 * 40, 500.0));
        // 0.55 sample late, then one sample missing (and a 1 ms tear).
        insert(
            &mut actor,
            &hhz,
            NOW - 60.0 + 0.0275,
            20.0,
            wave(20 * 20, 500.0),
        );
        insert(
            &mut actor,
            &hhz,
            NOW - 40.0 + 0.0785,
            20.0,
            wave(20 * 20, 500.0),
        );
        let report = actor.inspect_channel_details(&hhz, None, None);
        assert_eq!((report.buffer.segments, report.buffer.gaps), (3, 1));
    }

    /// The inspected window: the request when valid, else the buffer, each
    /// cut to the centred 600 s when longer.
    #[test]
    fn channel_details_inspect_the_centred_600_seconds() {
        let (mut actor, _rx) = actor();
        let hhz = snap("HHZ");
        insert(&mut actor, &hhz, NOW - 1000.0, 20.0, wave(20 * 1000, 500.0));
        let hhn = snap("HHN");
        insert(&mut actor, &hhn, NOW - 100.0, 20.0, wave(20 * 50, 500.0));
        let window = |nslc: &Nslc, t0: Option<Epoch>, t1: Option<Epoch>| {
            let report = actor.inspect_channel_details(nslc, t0, t1);
            (report.buffer.inspect_t0, report.buffer.inspect_t1)
        };
        // A long request: its centred 600 s.
        assert_eq!(
            window(&hhz, Some(NOW - 2000.0), Some(NOW)),
            (Some(NOW - 1300.0), Some(NOW - 700.0))
        );
        // A short one as it is, even where there is no data.
        assert_eq!(
            window(&hhz, Some(NOW + 10.0), Some(NOW + 70.0)),
            (Some(NOW + 10.0), Some(NOW + 70.0))
        );
        // Exactly 600 s is not cut.
        assert_eq!(
            window(&hhz, Some(NOW - 600.0), Some(NOW)),
            (Some(NOW - 600.0), Some(NOW))
        );
        // Without a valid request: the buffer's centred 600 s.
        for (t0, t1) in [
            (None, None),
            (Some(NOW), Some(NOW - 10.0)),
            (Some(f64::NAN), Some(NOW)),
            (Some(NOW - 10.0), None),
        ] {
            assert_eq!(
                window(&hhz, t0, t1),
                (Some(NOW - 800.0), Some(NOW - 200.0)),
                "{t0:?} {t1:?}"
            );
        }
        // A short buffer as it is; no buffer, no window.
        assert_eq!(
            window(&hhn, None, None),
            (Some(NOW - 100.0), Some(NOW - 50.0))
        );
        assert_eq!(window(&snap("HHE"), None, None), (None, None));
        assert_eq!(
            window(&snap("HHE"), Some(NOW - 10.0), Some(NOW)),
            (Some(NOW - 10.0), Some(NOW))
        );
    }

    fn qc_traces(actor: &mut Actor, t0: Epoch, secs: usize) {
        let n = |sta: &str, loc: &str, cha: &str| Nslc::new("QZ", sta, loc, cha);
        let len = 20 * secs;
        let channels = [
            (n("DEAD", "", "HHZ"), vec![5.0; len]),
            (n("DEAD", "", "HHN"), wave(len, 900.0)),
            (n("MULTI", "10", "HNZ"), vec![12.0; len]),
            (n("MULTI", "00", "BHZ"), wave(len, 1500.0)),
            (n("MULTI", "00", "BHN"), vec![1.0; len]),
            (n("HORIZ", "", "HHN"), vec![3.0; len]),
            (n("HORIZ", "", "HHE"), vec![4.0; len]),
            (n("OK", "", "HHZ"), wave(len, 2000.0)),
        ];
        for (nslc, data) in channels {
            insert(actor, &nslc, t0, 20.0, data);
            actor.subscribed.push(nslc);
        }
        // Dead, but not subscribed: not judged.
        insert(actor, &n("UNSUB", "", "HHZ"), t0, 20.0, vec![9.0; len]);
        actor.subscribed.sort();
    }

    fn qc_event(rx: &Receiver<EngineEvent>) -> Option<(Vec<String>, Vec<String>)> {
        let mut out = None;
        for event in rx.try_iter() {
            if let EngineEvent::StationQc { stations, channels } = event {
                out = Some((
                    stations
                        .iter()
                        .map(|s| format!("{} {}", s.station, s.reason))
                        .collect(),
                    channels
                        .iter()
                        .map(|c| format!("{} {}", c.nslc, c.reason))
                        .collect(),
                ));
            }
        }
        out
    }

    /// Live: the last 180 s of the subscribed channels; the event is sent
    /// when forced or when the flags change.
    #[test]
    fn station_qc_snapshot_live() {
        let (mut actor, rx) = actor();
        qc_traces(&mut actor, NOW - 300.0, 300);
        actor.refresh_station_qc(false);
        let want = (
            vec![
                "QZ.DEAD dead_channel".to_string(),
                "QZ.HORIZ dead_channel".to_string(),
            ],
            vec![
                "QZ.DEAD..HHZ dead_channel".to_string(),
                "QZ.HORIZ..HHE dead_channel".to_string(),
                "QZ.HORIZ..HHN dead_channel".to_string(),
                "QZ.MULTI.00.BHN dead_channel".to_string(),
                "QZ.MULTI.10.HNZ dead_channel".to_string(),
            ],
        );
        assert_eq!(qc_event(&rx), Some(want.clone()));
        actor.refresh_station_qc(false);
        assert_eq!(qc_event(&rx), None, "nothing changed");
        actor.refresh_station_qc(true);
        assert_eq!(qc_event(&rx), Some(want));

        // The flags equal the two scans of the last 180 s.
        let mut traces = Vec::new();
        for nslc in &actor.subscribed {
            traces.extend(actor.store.extract(nslc, NOW - 180.0, NOW));
        }
        let stations: Vec<StationQcIssue> = qn_pipeline::qc::scan_station_qc(&traces)
            .into_iter()
            .map(|(sid, issue)| StationQcIssue {
                station: sid.to_string(),
                reason: issue.code().to_string(),
            })
            .collect();
        let channels: Vec<ChannelQcIssue> = qn_pipeline::qc::scan_channel_qc(&traces)
            .into_iter()
            .map(|(nslc, issue)| ChannelQcIssue {
                nslc: nslc.to_string(),
                reason: issue.code().to_string(),
            })
            .collect();
        assert_eq!(actor.last_station_qc, stations);
        assert_eq!(actor.last_channel_qc, channels);
    }

    /// Offline: the file span, cut to its centred 600 s when longer; no
    /// span, no scan.
    #[test]
    fn station_qc_snapshot_offline() {
        let (mut actor, rx) = actor();
        actor.offline_mode = true;
        actor.refresh_station_qc(true);
        assert_eq!(qc_event(&rx), None, "no span yet");

        let s0 = NOW - 1000.0;
        // Dead for the first 400 s, then healthy after a 10 s gap: the
        // centred window [s0 + 200, s0 + 800] holds more healthy record.
        let edge = Nslc::new("QZ", "EDGE", "", "HHZ");
        insert(&mut actor, &edge, s0, 20.0, vec![6.0; 20 * 400]);
        insert(&mut actor, &edge, s0 + 410.0, 20.0, wave(20 * 590, 700.0));
        actor.subscribed.push(edge);
        actor.offline_span = Some((s0, NOW));
        actor.refresh_station_qc(true);
        assert_eq!(qc_event(&rx), Some((Vec::new(), Vec::new())));

        // A 600 s span is scanned whole: more dead record than healthy.
        actor.offline_span = Some((s0, s0 + 600.0));
        actor.refresh_station_qc(false);
        assert_eq!(
            qc_event(&rx),
            Some((
                vec!["QZ.EDGE dead_channel".to_string()],
                vec!["QZ.EDGE..HHZ dead_channel".to_string()]
            ))
        );
    }

    /// The report's part of a located event: the distance, and of its
    /// station only, whatever the channel, the arrivals, picks and network
    /// magnitudes.
    #[test]
    fn channel_details_tell_the_stations_part_in_the_event() {
        use qn_core::{Arrival, Hypocenter, MagType, Magnitude, Origin, StationMagnitude};

        let (mut actor, _rx) = actor();
        actor.stations = vec![snap_station()];
        let other = Nslc::new("QZ", "OTHER", "", "HHZ");
        for (nslc, phase) in [
            (snap("HHZ"), Phase::P),
            (snap("HHN"), Phase::S),
            (other.clone(), Phase::P),
        ] {
            let _ = actor.session.place(nslc, phase, NOW - 600.0);
        }
        let arrival = |nslc: &Nslc, phase: Phase, residual: f64, used: bool| Arrival {
            pick_index: 0,
            nslc: nslc.clone(),
            phase: Some(phase),
            distance_km: 10.0,
            azimuth: 0.0,
            takeoff: 90.0,
            travel_time: 2.0,
            residual,
            weight: 1.0,
            used,
        };
        let origin = Origin {
            hypo: Hypocenter {
                time: NOW - 610.0,
                lat: 24.5,
                lon: 121.0,
                depth_km: 10.0,
            },
            // The S of another channel of the station answers for its S.
            arrivals: vec![
                arrival(&other, Phase::P, 0.9, true),
                arrival(&snap("HHZ"), Phase::P, 0.1, false),
                arrival(&snap("HHE"), Phase::S, 0.2, true),
            ],
            ..Origin::default()
        };
        let magnitude = |mag_type: MagType, value: f64, station: StationId| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: vec![StationMagnitude {
                station,
                channel: "HHZ".into(),
                mag_type,
                value,
                amplitude: 1.0,
                period: None,
                distance_km: 10.0,
                used: true,
            }],
        };
        let magnitudes = vec![
            magnitude(MagType::ML, 3.0, StationId::new("QZ", "SNAP")),
            magnitude(MagType::Mw, 3.1, StationId::new("QZ", "OTHER")),
        ];
        actor.session.set_origin(origin, Vec::new(), false);
        actor.session.set_magnitudes(magnitudes);

        let event = |nslc: &Nslc| actor.inspect_channel_details(nslc, None, None).event;
        let at = event(&snap("HHZ"));
        assert!(at.has_origin && at.used_in_locate, "{at:?}");
        let (km, azimuth, _) = qn_core::geo::distance_azimuth(24.5, 121.0, 24.5, 121.25);
        assert_eq!((at.dist_km, at.azimuth_deg), (Some(km), Some(azimuth)));
        assert_eq!(at.used_in_magnitudes, ["ML"]);
        let picks: Vec<_> = at
            .picks
            .iter()
            .map(|p| (p.phase.as_str(), p.nslc.as_str(), p.residual, p.used))
            .collect();
        assert_eq!(
            picks,
            [
                ("P", "QZ.SNAP..HHZ", Some(0.1), false),
                ("S", "QZ.SNAP..HHN", Some(0.2), true)
            ]
        );

        // A station without coordinates has no distance.
        let at = event(&other);
        assert!(at.has_origin && at.used_in_locate, "{at:?}");
        assert_eq!((at.dist_km, at.azimuth_deg), (None, None));
        assert_eq!(at.used_in_magnitudes, ["Mw"]);
        assert_eq!(at.picks.len(), 1);
        // One the event does not know has no part in it.
        let at = event(&Nslc::new("QZ", "THIRD", "", "HHZ"));
        assert!(at.has_origin && !at.used_in_locate, "{at:?}");
        assert!(at.used_in_magnitudes.is_empty() && at.picks.is_empty());
    }
}
