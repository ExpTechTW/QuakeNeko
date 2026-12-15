//! Channel QC and the per-channel details report.

use qn_core::{ChannelInfo, Epoch, Nslc};

use super::Actor;
use super::api::{
    ChannelBufferInfo, ChannelDetailsReport, ChannelEventInfo, ChannelEventPickInfo,
    ChannelQcIssue, ChannelResponseDetails, ChannelSourceInfo, EngineEvent, StationQcIssue,
};
use super::source_config::SourceProtocol;

impl Actor {
    pub(super) fn refresh_station_qc(&mut self, force_emit: bool) {
        let now = self.effective_now();
        let (t0, t1) = if self.offline_mode {
            let Some((s0, s1)) = self.offline_span else {
                return;
            };
            if s1 - s0 > 600.0 {
                let mid = 0.5 * (s0 + s1);
                ((mid - 300.0).max(s0), (mid + 300.0).min(s1))
            } else {
                (s0, s1)
            }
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
        let flagged_stations = qn_pipeline::qc::scan_station_qc(&traces);
        let flagged_channels = qn_pipeline::qc::scan_channel_qc(&traces);
        let issues: Vec<StationQcIssue> = flagged_stations
            .into_iter()
            .map(|(sid, issue)| StationQcIssue {
                station: sid.to_string(),
                reason: issue.code().to_string(),
            })
            .collect();
        let channels: Vec<ChannelQcIssue> = flagged_channels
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
        let ch_info = station.and_then(|s| s.channel(nslc, Some(now)));

        let mut sibling_channels: Vec<String> = self
            .subscribed
            .iter()
            .filter(|n| n.station_id() == sid)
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
                (start, end, n_seg, n_seg.saturating_sub(1), n_samples, rate)
            } else {
                (None, None, 0, 0, 0, None)
            };
        let buf_duration_s = match (buf_start, buf_end) {
            (Some(a), Some(b)) if b > a => b - a,
            _ => 0.0,
        };

        // Choose inspection window for QC & response lookup
        let (inspect_t0, inspect_t1) = match (req_t0, req_t1) {
            (Some(a), Some(b)) if a.is_finite() && b.is_finite() && b > a => {
                if b - a > 600.0 {
                    let mid = 0.5 * (a + b);
                    (Some((mid - 300.0).max(a)), Some((mid + 300.0).min(b)))
                } else {
                    (Some(a), Some(b))
                }
            }
            _ => match (buf_start, buf_end) {
                (Some(a), Some(b)) if b > a => {
                    if b - a > 600.0 {
                        let mid = 0.5 * (a + b);
                        (Some((mid - 300.0).max(a)), Some((mid + 300.0).min(b)))
                    } else {
                        (Some(a), Some(b))
                    }
                }
                _ => (None, None),
            },
        };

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
            .event()
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .or(mid_window)
            .unwrap_or(now);

        let response = match crate::responses::lookup_response(nslc, ref_epoch) {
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
                }
            }
            crate::responses::ResponseLookup::OutOfRange(spans) => {
                if let Some(ch) = ch_info
                    && (ch.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0)
                        || ch.paz.is_some())
                {
                    response_from_channel_info(ch)
                } else {
                    ChannelResponseDetails {
                        status: "out_of_range".into(),
                        format: String::new(),
                        source_file: String::new(),
                        sensitivity: None,
                        sensitivity_freq: None,
                        input_units: String::new(),
                        epoch_start: None,
                        epoch_end: None,
                        stage_count: 0,
                        has_paz: false,
                        zeros_count: 0,
                        poles_count: 0,
                        normalization_a0: None,
                        available_epochs: spans,
                    }
                }
            }
            crate::responses::ResponseLookup::NotFound => {
                if let Some(ch) = ch_info
                    && (ch.sensitivity.is_some_and(|v| v.is_finite() && v != 0.0)
                        || ch.paz.is_some())
                {
                    response_from_channel_info(ch)
                } else {
                    ChannelResponseDetails {
                        status: "missing".into(),
                        format: String::new(),
                        source_file: String::new(),
                        sensitivity: None,
                        sensitivity_freq: None,
                        input_units: String::new(),
                        epoch_start: None,
                        epoch_end: None,
                        stage_count: 0,
                        has_paz: false,
                        zeros_count: 0,
                        poles_count: 0,
                        normalization_a0: None,
                        available_epochs: Vec::new(),
                    }
                }
            }
        };

        // Current event participation
        let view = self.session.view();
        let (has_origin, dist_km, azimuth_deg, used_in_locate, used_in_magnitudes, picks) =
            if let Some(origin) = view.origin.as_ref() {
                let (d_km, az_deg) = match (
                    origin.lat,
                    origin.lon,
                    station.map(|s| s.lat).filter(|v| v.is_finite()),
                    station.map(|s| s.lon).filter(|v| v.is_finite()),
                ) {
                    (Some(olat), Some(olon), Some(slat), Some(slon)) => {
                        let (d, az, _) = qn_core::geo::distance_azimuth(olat, olon, slat, slon);
                        (d.is_finite().then_some(d), az.is_finite().then_some(az))
                    }
                    _ => (None, None),
                };
                let used_loc = origin
                    .arrivals
                    .iter()
                    .any(|a| a.used && Nslc::parse(&a.nslc).is_some_and(|n| n.station_id() == sid));
                let used_mags: Vec<String> = view
                    .magnitudes
                    .iter()
                    .filter(|m| m.value.is_some() && m.stations.contains(&sid_str))
                    .map(|m| m.mag_type.clone())
                    .collect();
                let mut sta_picks = Vec::new();
                for p in &view.picks {
                    if Nslc::parse(&p.nslc).is_some_and(|n| n.station_id() == sid) {
                        let arr = origin.arrivals.iter().find(|a| {
                            a.phase.as_deref() == Some(p.phase.as_str())
                                && Nslc::parse(&a.nslc).is_some_and(|n| n.station_id() == sid)
                        });
                        sta_picks.push(ChannelEventPickInfo {
                            phase: p.phase.clone(),
                            time: p.time,
                            nslc: p.nslc.clone(),
                            method: p.method.clone(),
                            weight: p.weight,
                            residual: arr.and_then(|a| a.residual),
                            used: arr.is_some_and(|a| a.used),
                        });
                    }
                }
                (true, d_km, az_deg, used_loc, used_mags, sta_picks)
            } else {
                let sta_picks: Vec<ChannelEventPickInfo> = view
                    .picks
                    .iter()
                    .filter(|p| Nslc::parse(&p.nslc).is_some_and(|n| n.station_id() == sid))
                    .map(|p| ChannelEventPickInfo {
                        phase: p.phase.clone(),
                        time: p.time,
                        nslc: p.nslc.clone(),
                        method: p.method.clone(),
                        weight: p.weight,
                        residual: None,
                        used: false,
                    })
                    .collect();
                (false, None, None, false, Vec::new(), sta_picks)
            };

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
                has_origin,
                dist_km,
                azimuth_deg,
                used_in_locate,
                used_in_magnitudes,
                picks,
            },
        }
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
        source_file: String::new(),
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
        available_epochs: Vec::new(),
    }
}
