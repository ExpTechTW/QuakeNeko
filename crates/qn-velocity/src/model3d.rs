//! The 3-D model as a [`TravelTimeModel`]: per-station tables where they
//! cover the source, a 1-D model elsewhere.

use qn_core::Phase;
use qn_core::geo::LocalProjection;
use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};

use crate::layered::LayeredModel;
use crate::tt3d::{TableSet, flatten};

/// The half-width of the central differences that give the tables'
/// derivatives, km (HypoGo's `FieldStep`).
pub const DEFAULT_FD_STEP_KM: f64 = 0.5;

/// Travel times from each station's own 3-D tables, falling back to another
/// model (normally the 1-D model the tables were checked against) for
/// stations without tables and sources outside them — gdms-eq's locator with
/// `Config.Times` set, as HypoGo evaluates it.
///
/// Derivatives are central differences of the interpolated table with step
/// [`fd_step_km`](Self::fd_step_km) (0.5 km): east and north by moving the
/// source along the local azimuthal-equidistant axes, down by changing its
/// depth. When the source or any of those six neighbours is outside the
/// table, the whole answer comes from the fallback, as in HypoGo. The
/// take-off angle is that of the time gradient. The receiver's elevation is
/// the one the station's table was built for (`Receiver::elev_km` is not
/// used by the tables).
#[derive(Clone, Debug)]
pub struct Model3D<F: TravelTimeModel = LayeredModel> {
    name: String,
    tables: TableSet,
    fallback: F,
    fd_step_km: f64,
}

impl<F: TravelTimeModel> Model3D<F> {
    /// A model over `tables` with `fallback` where they have no answer.
    pub fn new(name: impl Into<String>, tables: TableSet, fallback: F) -> Self {
        Self {
            name: name.into(),
            tables,
            fallback,
            fd_step_km: DEFAULT_FD_STEP_KM,
        }
    }

    /// Uses central differences of half-width `km` for the derivatives.
    pub fn with_fd_step(mut self, km: f64) -> Self {
        self.fd_step_km = km;
        self
    }

    /// The derivative step, km.
    pub fn fd_step_km(&self) -> f64 {
        self.fd_step_km
    }

    /// The per-station tables.
    pub fn tables(&self) -> &TableSet {
        &self.tables
    }

    /// Replaces the tables (e.g. after a [`crate::TableCache::ensure`] for
    /// new stations).
    pub fn set_tables(&mut self, tables: TableSet) {
        self.tables = tables;
    }

    /// The fallback model.
    pub fn fallback(&self) -> &F {
        &self.fallback
    }

    /// The answer from the tables alone: `None` when the receiver has no
    /// table or the source (or a derivative neighbour) is outside it.
    pub fn table_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        if !(src.lat.is_finite() && src.lon.is_finite() && src.depth_km.is_finite()) {
            return None;
        }
        let tab = self.tables.lookup(&rcv.id)?.table(phase);
        // The source and its four horizontal neighbours share a depth: one
        // flattening and one level bracket.
        let zf = flatten(src.depth_km);
        let lv = tab.level(zf)?;
        let (x0, y0) = tab.fr.forward(src.lat, src.lon);
        let t = tab.at_level(x0, y0, zf, lv)?;
        let h = self.fd_step_km;
        // The neighbours go through `LocalProjection` itself: a local copy
        // of its trigonometry is not bit-identical across crates (in a debug
        // build qn-core and this crate lower `sin_cos` differently).
        let p = LocalProjection::new(src.lat, src.lon);
        let at_xy = |east: f64, north: f64| {
            let (la, lo) = p.to_latlon(east, north);
            let (x, y) = tab.fr.forward(la, lo);
            tab.at_level(x, y, zf, lv)
        };
        let (e1, e0) = (at_xy(h, 0.0)?, at_xy(-h, 0.0)?);
        let (n1, n0) = (at_xy(0.0, h)?, at_xy(0.0, -h)?);
        let z1 = tab.at(x0, y0, flatten(src.depth_km + h))?;
        let z0 = tab.at(x0, y0, flatten(src.depth_km - h))?;
        let (gx, gy, gz) = (
            (e1 - e0) / (2.0 * h),
            (n1 - n0) / (2.0 * h),
            (z1 - z0) / (2.0 * h),
        );
        let g = (gx * gx + gy * gy + gz * gz).sqrt();
        // The ray leaves the source against the gradient (moving the source
        // along the ray shortens it).
        let takeoff_deg = if g > 0.0 {
            (-gz / g).clamp(-1.0, 1.0).acos().to_degrees()
        } else {
            f64::NAN
        };
        Some(TravelTime {
            time: t,
            dtdx: gx,
            dtdy: gy,
            dtdz: gz,
            takeoff_deg,
        })
    }
}

impl<F: TravelTimeModel> TravelTimeModel for Model3D<F> {
    fn name(&self) -> &str {
        &self.name
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        self.table_time(phase, src, rcv)
            .or_else(|| self.fallback.travel_time(phase, src, rcv))
    }
}
