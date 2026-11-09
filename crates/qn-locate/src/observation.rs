//! The locator's input (arrival times at known receivers) and the forward
//! problem's output (predicted arrival times).

use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{Epoch, Hypocenter, Nslc, Phase, Pick, StationId};

/// One arrival time at a known receiver, as the locator uses it.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    /// Index of the pick this came from; copied to
    /// [`Arrival::pick_index`](qn_core::Arrival::pick_index).
    pub pick_index: usize,
    /// The channel the pick was read on (copied to the arrival).
    pub nslc: Nslc,
    /// Where the station is. Observations are grouped into stations by
    /// `receiver.id`; the first observation of a station gives its position.
    pub receiver: Receiver,
    /// P or S.
    pub phase: Phase,
    /// Arrival time, epoch seconds. A non-finite time is reported but not
    /// used.
    pub time: Epoch,
    /// A-priori weight in (0, 1], usually the HYPO71 weight factor of the
    /// pick's weight code. 0 = reported with a residual but not used;
    /// negative or non-finite weights are rejected by the locator.
    pub weight: f64,
}

/// Builds observations from picks: each pick whose station `lookup` knows
/// becomes one observation with its HYPO71 weight factor (code 0 → 1,
/// 1 → 0.75, 2 → 0.5, 3 → 0.25, 4 → 0 = not used) as a-priori weight.
/// Picks on unknown stations are skipped, as HypoGo drops them.
/// `pick_index` is the index into `picks`.
pub fn observations_from_picks<F>(picks: &[Pick], lookup: F) -> Vec<Observation>
where
    F: Fn(&StationId) -> Option<Receiver>,
{
    picks
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let receiver = lookup(&p.nslc.station_id())?;
            Some(Observation {
                pick_index: i,
                nslc: p.nslc.clone(),
                receiver,
                phase: p.phase,
                time: p.time,
                weight: p.weight_factor(),
            })
        })
        .collect()
}

/// A predicted arrival, for drawing P/S markers on waveforms.
#[derive(Clone, Debug, PartialEq)]
pub struct TheoreticalArrival {
    /// [`Receiver::id`] of the station.
    pub receiver_id: String,
    /// P or S.
    pub phase: Phase,
    /// Predicted arrival time: origin time + travel time.
    pub time: Epoch,
    /// Travel time, s.
    pub travel_time: f64,
}

/// The P and S arrival times `model` predicts at each receiver for the
/// hypocentre (receiver order, P before S). Phases the model has no finite
/// travel time for are left out.
pub fn theoretical_arrivals(
    model: &dyn TravelTimeModel,
    hypo: &Hypocenter,
    receivers: &[Receiver],
) -> Vec<TheoreticalArrival> {
    let src = Source {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km: hypo.depth_km,
    };
    let mut out = Vec::with_capacity(2 * receivers.len());
    for r in receivers {
        for phase in [Phase::P, Phase::S] {
            let Some(tt) = model.travel_time(phase, &src, r) else {
                continue;
            };
            if tt.time.is_finite() {
                out.push(TheoreticalArrival {
                    receiver_id: r.id.clone(),
                    phase,
                    time: hypo.time + tt.time,
                    travel_time: tt.time,
                });
            }
        }
    }
    out
}
