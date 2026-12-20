//! The IRIS Synthetics Engine (Syngine) over blocking HTTP: Instaseis
//! Green's functions and synthetic seismograms from the EarthScope
//! (formerly IRIS DMC) service, <https://service.earthscope.org/irisws/syngine/1/>
//! (`service.iris.edu` redirects there).
//!
//! **Green's functions** ([`GreensRequest`], [`SyngineClient::greens`]):
//! `greensfunction=1` with `sourcedistanceindegrees` (on a sphere) and
//! `sourcedepthinmeters` returns the ten Instaseis elementary seismograms
//! `ZSS ZDS ZDD ZEP RSS RDS RDD REP TSS TDS` (Instaseis
//! `get_greens_function`, "the one assumed by Seiscomp", Minson & Dreger
//! 2008), ground displacement in metres per N·m, the first sample at
//! `origintime` (the database's source shift removed). The request this
//! client sends, e.g.
//!
//! ```text
//! /irisws/syngine/1/query?model=prem_a_10s&greensfunction=1
//!     &sourcedistanceindegrees=46.36&sourcedepthinmeters=20000
//!     &origintime=1970-01-01T00:00:00&starttime=0&endtime=2400
//!     &dt=1&units=displacement&format=miniseed
//! ```
//!
//! **Synthetics** ([`SyntheticRequest`], [`SyngineClient::synthetic`]): a
//! moment tensor `Mrr,Mtt,Mpp,Mrt,Mrp,Mtp` (N·m) at a source and a receiver
//! by latitude and longitude, which Syngine reads as geographic (WGS84) and
//! turns geocentric before the spherical model (as Instaseis
//! `elliptic_to_geocentric_latitude`).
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
/// Longest server message kept in an error.
const MAX_MESSAGE: usize = 2000;

/// A Green's-function request: the model, the source depth, the epicentral
/// distance on a sphere, the sampling interval and the length after the
/// origin.
#[derive(Clone, Debug, PartialEq)]
pub struct GreensRequest {
    /// Syngine model name, e.g. [`PREM_A_10S`].
    pub model: String,
    /// Source depth, metres (whole metres are sent).
    pub depth_m: u32,
    /// Epicentral distance, degrees (sent to 1e-4°).
    pub distance_deg: f64,
    /// Sampling interval, s (Syngine only upsamples its database).
    pub dt_s: f64,
    /// Seconds after the origin the functions reach.
    pub length_s: f64,
}

/// A synthetic-seismogram request (for checks against the Green's
/// functions): a moment tensor at a source, a receiver, components.
#[derive(Clone, Debug, PartialEq)]
pub struct SyntheticRequest {
    /// Syngine model name.
    pub model: String,
    /// Source latitude and longitude, degrees (geographic).
    pub source_lat: f64,
    pub source_lon: f64,
    /// Source depth, metres.
    pub depth_m: u32,
    /// Receiver latitude and longitude, degrees (geographic).
    pub receiver_lat: f64,
    pub receiver_lon: f64,
    /// `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]`, N·m.
    pub moment_tensor: [f64; 6],
    /// Components, e.g. `ZNE` or `ZRT`.
    pub components: String,
    /// Sampling interval, s.
    pub dt_s: f64,
    /// Seconds after the origin the seismograms reach.
    pub length_s: f64,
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

    /// The Green's-function query URL of `r`.
    pub fn greens_url(&self, r: &GreensRequest) -> String {
        format!(
            "{}{SYNGINE_PATH}?model={}&greensfunction=1&sourcedistanceindegrees={:.4}\
             &sourcedepthinmeters={}&origintime={ORIGIN}&starttime=0&endtime={}\
             &dt={}&units=displacement&format=miniseed",
            self.base,
            r.model,
            r.distance_deg,
            r.depth_m,
            fmt_num(r.length_s),
            fmt_num(r.dt_s),
        )
    }

    /// The synthetic-seismogram query URL of `r`.
    pub fn synthetic_url(&self, r: &SyntheticRequest) -> String {
        let mt: Vec<String> = r.moment_tensor.iter().map(|m| format!("{m:e}")).collect();
        format!(
            "{}{SYNGINE_PATH}?model={}&sourcelatitude={:.8}&sourcelongitude={:.8}\
             &sourcedepthinmeters={}&receiverlatitude={:.8}&receiverlongitude={:.8}\
             &sourcemomenttensor={}&components={}&origintime={ORIGIN}&starttime=0\
             &endtime={}&dt={}&units=displacement&format=miniseed",
            self.base,
            r.model,
            r.source_lat,
            r.source_lon,
            r.depth_m,
            r.receiver_lat,
            r.receiver_lon,
            mt.join(","),
            r.components,
            fmt_num(r.length_s),
            fmt_num(r.dt_s),
        )
    }

    /// The ten Green's functions of `r` as traces named by their channel
    /// codes (`ZSS` …), the first sample at the origin (epoch 0).
    pub fn greens(&self, r: &GreensRequest) -> Result<Vec<Trace>, FdsnError> {
        check(r.dt_s, r.length_s)?;
        if !(r.distance_deg.is_finite() && (0.0..=180.0).contains(&r.distance_deg)) {
            return Err(FdsnError::InvalidQuery(format!(
                "distance {}°",
                r.distance_deg
            )));
        }
        self.traces(&self.greens_url(r))
    }

    /// The synthetic seismograms of `r` (channels `LXZ`, `LXN`, … for a
    /// 1 s interval), the first sample at the origin (epoch 0).
    pub fn synthetic(&self, r: &SyntheticRequest) -> Result<Vec<Trace>, FdsnError> {
        check(r.dt_s, r.length_s)?;
        self.traces(&self.synthetic_url(r))
    }

    fn traces(&self, url: &str) -> Result<Vec<Trace>, FdsnError> {
        log::debug!("GET {url}");
        let resp = self
            .agent
            .get(url)
            .call()
            .map_err(|e| FdsnError::Transport(e.to_string()));
        let mut resp = resp?;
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
        Ok(qn_mseed::read_traces(&body)?)
    }
}

/// A sampling interval and a length Syngine can serve.
fn check(dt_s: f64, length_s: f64) -> Result<(), FdsnError> {
    if !(dt_s.is_finite() && dt_s > 0.0 && length_s.is_finite() && length_s > dt_s) {
        return Err(FdsnError::InvalidQuery(format!(
            "dt {dt_s} s, length {length_s} s"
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

    /// The Green's-function URL: the model, distance to 1e-4°, whole
    /// metres, the origin at the epoch, the length and interval without
    /// trailing zeros.
    #[test]
    fn greens_url() {
        let c = SyngineClient::new("https://service.earthscope.org/");
        let r = GreensRequest {
            model: PREM_A_10S.into(),
            depth_m: 20_000,
            distance_deg: 46.36,
            dt_s: 1.0,
            length_s: 2400.0,
        };
        assert_eq!(
            c.greens_url(&r),
            "https://service.earthscope.org/irisws/syngine/1/query?model=prem_a_10s\
             &greensfunction=1&sourcedistanceindegrees=46.3600&sourcedepthinmeters=20000\
             &origintime=1970-01-01T00:00:00&starttime=0&endtime=2400&dt=1\
             &units=displacement&format=miniseed"
        );
        let half = GreensRequest {
            dt_s: 0.5,
            length_s: 1300.5,
            ..r
        };
        assert!(c.greens_url(&half).contains("&endtime=1300.5&dt=0.5&"));
    }

    /// The synthetic URL: coordinates to 1e-8°, the tensor in N·m.
    #[test]
    fn synthetic_url() {
        let c = SyngineClient::default();
        let r = SyntheticRequest {
            model: PREM_A_10S.into(),
            source_lat: 0.0,
            source_lon: 0.0,
            depth_m: 30_000,
            receiver_lat: 30.1,
            receiver_lon: -35.25,
            moment_tensor: [1e19, -4e18, -6e18, 7e18, -3e18, 5e18],
            components: "ZNE".into(),
            dt_s: 2.0,
            length_s: 1300.0,
        };
        let u = c.synthetic_url(&r);
        assert!(u.starts_with("https://service.earthscope.org/irisws/syngine/1/query?"));
        assert!(u.contains("&receiverlatitude=30.10000000&receiverlongitude=-35.25000000"));
        assert!(u.contains("&sourcemomenttensor=1e19,-4e18,-6e18,7e18,-3e18,5e18&"));
        assert!(u.contains("&components=ZNE&"));
        assert!(u.ends_with("&endtime=1300&dt=2&units=displacement&format=miniseed"));
    }

    /// Requests Syngine cannot serve are refused before the network.
    #[test]
    fn bad_requests() {
        let c = SyngineClient::default();
        let r = GreensRequest {
            model: PREM_A_10S.into(),
            depth_m: 1000,
            distance_deg: 10.0,
            dt_s: 0.0,
            length_s: 100.0,
        };
        assert!(matches!(c.greens(&r), Err(FdsnError::InvalidQuery(_))));
        let r = GreensRequest {
            dt_s: 1.0,
            distance_deg: 181.0,
            ..r
        };
        assert!(matches!(c.greens(&r), Err(FdsnError::InvalidQuery(_))));
    }
}
