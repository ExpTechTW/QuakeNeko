//! The IRIS Synthetics Engine (Syngine) over blocking HTTP: synthetic
//! seismograms (Instaseis) from the EarthScope (formerly IRIS DMC) service,
//! <https://service.earthscope.org/irisws/syngine/1/> (`service.iris.edu`
//! redirects there).
//!
//! A [`SyntheticRequest`] is a moment tensor `Mrr,Mtt,Mpp,Mrt,Mrp,Mtp` (N·m)
//! at a source, recorded at any number of receivers, all by latitude and
//! longitude, which Syngine reads as geographic (WGS84) and turns geocentric
//! before the spherical model (as Instaseis `elliptic_to_geocentric_latitude`).
//! It is sent by POST: the parameters, then a line for each receiver, here
//! named by its number so that the traces can be told apart, e.g.
//!
//! ```text
//! model=prem_a_10s
//! sourcelatitude=90.0000000000
//! …
//! 43.6473912021 135.0000000000 STACODE=R0000
//! ```
//!
//! Syngine answers in about a second and then takes some 35 ms for each
//! receiver, one request after the other however many are open. EarthScope
//! allows a client five connections to all its services together.
//!
//! The answer is miniSEED (float samples), decoded with `qn-mseed`. "No
//! data" (HTTP 204 or 404) is an [`FdsnError::Http`] here: Syngine answers
//! it only to requests it cannot serve.

use std::time::Duration;

use qn_core::Trace;

use crate::fdsn::{EARTHSCOPE_FDSN, FdsnError, USER_AGENT};

/// The Syngine query path under an FDSN base URL.
pub const SYNGINE_PATH: &str = "/irisws/syngine/1/query";

/// The long-period anisotropic PREM database W-phase Green's functions come
/// from: 10 s shortest period, 18 000 s long (the 20 s database,
/// `prem_a_20s`, holds only 1 704 s after the source shift is removed, which
/// ends the W-phase window short beyond 66°), 700 km deepest source.
pub const PREM_A_10S: &str = "prem_a_10s";

/// Largest Syngine answer read, bytes.
const BODY_LIMIT: u64 = 64 << 20;
/// Most receivers of a request: `R0000` … `R9999`.
const MAX_RECEIVERS: usize = 10_000;
/// Longest server message kept in an error.
const MAX_MESSAGE: usize = 2000;

/// A request for synthetic seismograms: a moment tensor at a source, the
/// receivers, the components.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntheticRequest {
    /// Syngine model name.
    pub model: String,
    /// Source latitude and longitude, degrees (geographic).
    pub source_lat: f64,
    pub source_lon: f64,
    /// Source depth, metres.
    pub depth_m: u32,
    /// Latitude and longitude of the receivers, degrees (geographic).
    pub receivers: Vec<(f64, f64)>,
    /// `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]`, N·m.
    pub moment_tensor: [f64; 6],
    /// Components, e.g. `ZNE` or `ZRT`.
    pub components: String,
    /// Sampling interval, s (Syngine only upsamples its database).
    pub dt_s: f64,
    /// Seconds after the origin the seismograms reach.
    pub length_s: f64,
}

impl SyntheticRequest {
    /// What is sent.
    pub fn body(&self) -> String {
        let mt: Vec<String> = self
            .moment_tensor
            .iter()
            .map(|m| format!("{m:e}"))
            .collect();
        let mut out = format!(
            "model={}\nsourcelatitude={:.10}\nsourcelongitude={:.10}\nsourcedepthinmeters={}\n\
             sourcemomenttensor={}\ncomponents={}\norigintime={ORIGIN}\nstarttime=0\n\
             endtime={}\ndt={}\nunits=displacement\nformat=miniseed\n",
            self.model,
            self.source_lat,
            self.source_lon,
            self.depth_m,
            mt.join(","),
            self.components,
            fmt_num(self.length_s),
            fmt_num(self.dt_s),
        );
        for (i, (lat, lon)) in self.receivers.iter().enumerate() {
            out.push_str(&format!("{lat:.10} {lon:.10} STACODE=R{i:04}\n"));
        }
        out
    }
}

/// The origin time sent with every request: the epoch, so the first
/// sample's time is the offset from the origin.
const ORIGIN: &str = "1970-01-01T00:00:00";

/// A blocking Syngine client.
#[derive(Clone, Debug)]
pub struct SyngineClient {
    base: String,
    agent: ureq::Agent,
}

impl Default for SyngineClient {
    fn default() -> Self {
        Self::new(EARTHSCOPE_FDSN)
    }
}

impl SyngineClient {
    /// A client for the FDSN base URL `base_url` (e.g. [`EARTHSCOPE_FDSN`]);
    /// 120 s timeout.
    pub fn new(base_url: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            base: base_url.trim().trim_end_matches('/').to_string(),
            agent,
        }
    }

    /// The synthetic seismograms of `r` at each of its receivers, in their
    /// order (channels `LXZ`, `LXN`, … for a 1 s interval), the first sample
    /// at the origin (epoch 0). A receiver that Syngine left out has none.
    pub fn synthetic(&self, r: &SyntheticRequest) -> Result<Vec<Vec<Trace>>, FdsnError> {
        check(r)?;
        let url = format!("{}{SYNGINE_PATH}", self.base);
        log::debug!("POST {url}: {} receivers", r.receivers.len());
        let mut resp = self
            .agent
            .post(&url)
            .content_type("text/plain")
            .send(r.body())
            .map_err(|e| FdsnError::Transport(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_vec()
            .map_err(|e| FdsnError::Transport(e.to_string()))?;
        if status != 200 {
            let mut message = String::from_utf8_lossy(&body).trim().to_string();
            if message.len() > MAX_MESSAGE {
                let mut cut = MAX_MESSAGE;
                while !message.is_char_boundary(cut) {
                    cut -= 1;
                }
                message.truncate(cut);
            }
            return Err(FdsnError::Http { status, message });
        }
        let mut out = vec![Vec::new(); r.receivers.len()];
        for trace in qn_mseed::read_traces(&body)? {
            let number = trace.nslc.sta.strip_prefix('R');
            let number = number.and_then(|n| n.parse::<usize>().ok());
            if let Some(at) = number.and_then(|n| out.get_mut(n)) {
                at.push(trace);
            }
        }
        Ok(out)
    }
}

/// What Syngine can serve: a sampling interval, a length, receivers whose
/// numbers fit a station code.
fn check(r: &SyntheticRequest) -> Result<(), FdsnError> {
    let (dt_s, length_s) = (r.dt_s, r.length_s);
    if !(dt_s.is_finite() && dt_s > 0.0 && length_s.is_finite() && length_s > dt_s) {
        return Err(FdsnError::InvalidQuery(format!(
            "dt {dt_s} s, length {length_s} s"
        )));
    }
    if !(1..=MAX_RECEIVERS).contains(&r.receivers.len()) {
        return Err(FdsnError::InvalidQuery(format!(
            "{} receivers",
            r.receivers.len()
        )));
    }
    Ok(())
}

/// `1`, `0.5`, `2400`: a number without trailing zeros.
fn fmt_num(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> SyntheticRequest {
        SyntheticRequest {
            model: PREM_A_10S.into(),
            source_lat: 90.0,
            source_lon: 0.0,
            depth_m: 30_000,
            receivers: vec![(30.1, -35.25), (0.0, 135.0)],
            moment_tensor: [1e19, -4e18, -6e18, 7e18, -3e18, 5e18],
            components: "ZNE".into(),
            dt_s: 2.0,
            length_s: 1300.5,
        }
    }

    /// The parameters, one a line, the tensor in N·m, the length and interval
    /// without trailing zeros; then the receivers by number.
    #[test]
    fn body() {
        assert_eq!(
            request().body(),
            "model=prem_a_10s\nsourcelatitude=90.0000000000\nsourcelongitude=0.0000000000\n\
             sourcedepthinmeters=30000\nsourcemomenttensor=1e19,-4e18,-6e18,7e18,-3e18,5e18\n\
             components=ZNE\norigintime=1970-01-01T00:00:00\nstarttime=0\nendtime=1300.5\ndt=2\n\
             units=displacement\nformat=miniseed\n\
             30.1000000000 -35.2500000000 STACODE=R0000\n\
             0.0000000000 135.0000000000 STACODE=R0001\n"
        );
    }

    /// Requests Syngine cannot serve are refused before the network.
    #[test]
    fn bad_requests() {
        let c = SyngineClient::default();
        let refused = |r: SyntheticRequest| {
            assert!(matches!(c.synthetic(&r), Err(FdsnError::InvalidQuery(_))));
        };
        refused(SyntheticRequest {
            dt_s: 0.0,
            ..request()
        });
        refused(SyntheticRequest {
            receivers: Vec::new(),
            ..request()
        });
    }
}
