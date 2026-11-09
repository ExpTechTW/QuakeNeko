//! The travel-time interface shared by velocity models (`qn-velocity`) and
//! the locator (`qn-locate`): the travel time of a phase from a source to a
//! receiver, with its partial derivatives with respect to the source position
//! (what Geiger's method linearises on).
//!
//! Coordinates: latitude/longitude in degrees, source depth in km below sea
//! level (positive down), receiver elevation in km above sea level.

use crate::Phase;

/// A receiver (station) as the travel-time models see it.
#[derive(Clone, Debug, PartialEq)]
pub struct Receiver {
    /// `NET.STA`, used to find per-station tables and corrections.
    pub id: String,
    pub lat: f64,
    pub lon: f64,
    /// km above sea level.
    pub elev_km: f64,
}

/// A trial source position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub lat: f64,
    pub lon: f64,
    /// km below sea level.
    pub depth_km: f64,
}

/// A travel time and its derivatives with respect to the **source** position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TravelTime {
    /// Seconds.
    pub time: f64,
    /// ∂t/∂x for the source moving east, s/km.
    pub dtdx: f64,
    /// ∂t/∂y for the source moving north, s/km.
    pub dtdy: f64,
    /// ∂t/∂z for the source moving down, s/km.
    pub dtdz: f64,
    /// Take-off angle at the source, degrees from straight down (NaN if unknown).
    pub takeoff_deg: f64,
}

/// Anything that gives travel times: 1-D layered models, 3-D tables,
/// or a wrapper adding station corrections.
pub trait TravelTimeModel: Send + Sync {
    fn name(&self) -> &str;

    /// The first-arrival travel time of `phase` from `src` to `rcv`, or
    /// `None` when the model cannot give one (e.g. outside a 3-D grid).
    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime>;
}

/// A uniform half-space with straight rays — the reference model for tests
/// (exact travel times and derivatives). Receiver elevation is honoured.
#[derive(Clone, Debug, PartialEq)]
pub struct Homogeneous {
    pub vp: f64,
    pub vs: f64,
}

impl Homogeneous {
    pub fn new(vp: f64, vs: f64) -> Self {
        Self { vp, vs }
    }
}

impl TravelTimeModel for Homogeneous {
    fn name(&self) -> &str {
        "homogeneous"
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let v = match phase {
            Phase::P => self.vp,
            Phase::S => self.vs,
        };
        // Station position relative to the source, km: east, north, up.
        let p = crate::geo::LocalProjection::new(src.lat, src.lon);
        let (ex, ny) = p.to_xy(rcv.lat, rcv.lon);
        let dz = src.depth_km + rcv.elev_km; // vertical separation, source below station
        let r = (ex * ex + ny * ny + dz * dz).sqrt();
        if r == 0.0 {
            return Some(TravelTime {
                time: 0.0,
                dtdx: 0.0,
                dtdy: 0.0,
                dtdz: 0.0,
                takeoff_deg: f64::NAN,
            });
        }
        Some(TravelTime {
            time: r / v,
            // Moving the source toward the station shortens the path.
            dtdx: -ex / (r * v),
            dtdy: -ny / (r * v),
            dtdz: dz / (r * v),
            takeoff_deg: (ex.hypot(ny)).atan2(-dz).to_degrees(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    fn rcv(lat: f64, lon: f64) -> Receiver {
        Receiver {
            id: "XX.STA".into(),
            lat,
            lon,
            elev_km: 0.0,
        }
    }

    #[test]
    fn homogeneous_time_and_derivatives_match_finite_differences() {
        let m = Homogeneous::new(6.0, 3.5);
        let r = rcv(24.0, 121.5);
        let s = Source {
            lat: 23.8,
            lon: 121.3,
            depth_km: 12.0,
        };
        let tt = m.travel_time(Phase::P, &s, &r).unwrap();
        let p = crate::geo::LocalProjection::new(s.lat, s.lon);
        let h = 1e-3;
        let at = |x: f64, y: f64, z: f64| {
            let (la, lo) = p.to_latlon(x, y);
            m.travel_time(
                Phase::P,
                &Source {
                    lat: la,
                    lon: lo,
                    depth_km: s.depth_km + z,
                },
                &r,
            )
            .unwrap()
            .time
        };
        assert_abs_diff_eq!(
            tt.dtdx,
            (at(h, 0.0, 0.0) - at(-h, 0.0, 0.0)) / (2.0 * h),
            epsilon = 1e-6
        );
        assert_abs_diff_eq!(
            tt.dtdy,
            (at(0.0, h, 0.0) - at(0.0, -h, 0.0)) / (2.0 * h),
            epsilon = 1e-6
        );
        assert_abs_diff_eq!(
            tt.dtdz,
            (at(0.0, 0.0, h) - at(0.0, 0.0, -h)) / (2.0 * h),
            epsilon = 1e-6
        );
        let ts = m.travel_time(Phase::S, &s, &r).unwrap();
        assert_abs_diff_eq!(ts.time / tt.time, 6.0 / 3.5, epsilon = 1e-12);
    }

    #[test]
    fn homogeneous_vertical_ray_and_elevation() {
        let m = Homogeneous::new(5.0, 3.0);
        let mut r = rcv(23.0, 121.0);
        let s = Source {
            lat: 23.0,
            lon: 121.0,
            depth_km: 10.0,
        };
        let tt = m.travel_time(Phase::P, &s, &r).unwrap();
        assert_abs_diff_eq!(tt.time, 2.0);
        assert_abs_diff_eq!(tt.takeoff_deg, 180.0, epsilon = 1e-9); // straight up
        r.elev_km = 5.0;
        assert_abs_diff_eq!(m.travel_time(Phase::P, &s, &r).unwrap().time, 3.0);
    }
}
