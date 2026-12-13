//! One interface over both pickers, so an application can run either over
//! many stations.

use crate::error::Result;
use crate::input::ThreeComponent;
use crate::phasenet::PhaseNet;
use crate::stalta::StaLtaPicker;
use qn_core::{Epoch, Pick};

/// Anything that turns one station's three components into P/S picks.
///
/// Implementations are `Send + Sync` and single-threaded per call: parallelise
/// over stations (e.g. with rayon's `par_iter`) in the application.
pub trait PhasePicker: Send + Sync {
    /// A short human-readable name.
    fn name(&self) -> &str;
    /// P and S picks for one station, sorted by time.
    fn pick(&self, station: &ThreeComponent) -> Result<Vec<Pick>>;
}

impl PhasePicker for PhaseNet {
    fn name(&self) -> &str {
        PhaseNet::MODEL_NAME
    }

    fn pick(&self, station: &ThreeComponent) -> Result<Vec<Pick>> {
        PhaseNet::pick(self, station)
    }
}

impl PhasePicker for StaLtaPicker {
    fn name(&self) -> &str {
        StaLtaPicker::NAME
    }

    fn pick(&self, station: &ThreeComponent) -> Result<Vec<Pick>> {
        StaLtaPicker::pick(self, station)
    }
}

/// Either picker, behind one type.
#[derive(Clone, Debug)]
pub enum Picker {
    /// The neural-network picker.
    PhaseNet(Box<PhaseNet>),
    /// The classic STA/LTA + AIC picker.
    StaLta(StaLtaPicker),
}

impl Picker {
    /// P and S picks for one station, sorted by time.
    pub fn pick(&self, station: &ThreeComponent) -> Result<Vec<Pick>> {
        match self {
            Picker::PhaseNet(p) => p.pick(station),
            Picker::StaLta(p) => p.pick(station),
        }
    }

    /// [`pick`](Self::pick), reporting how far the picker has read the
    /// record: PhaseNet calls `on_progress` with the end of the furthest
    /// window it has finished (see [`PhaseNet::run_with_progress`]). STA/LTA
    /// has no such position and never calls it.
    pub fn pick_with_progress(
        &self,
        station: &ThreeComponent,
        on_progress: &dyn Fn(Epoch),
    ) -> Result<Vec<Pick>> {
        match self {
            Picker::PhaseNet(p) => p.pick_with_progress(station, on_progress),
            Picker::StaLta(p) => p.pick(station),
        }
    }

    /// Picks every station in turn; one result per station, in order. A
    /// failing station does not stop the others.
    pub fn pick_all<'a>(
        &self,
        stations: impl IntoIterator<Item = &'a ThreeComponent>,
    ) -> Vec<Result<Vec<Pick>>> {
        stations.into_iter().map(|s| self.pick(s)).collect()
    }

    /// The picker's name.
    pub fn name(&self) -> &str {
        match self {
            Picker::PhaseNet(_) => PhaseNet::MODEL_NAME,
            Picker::StaLta(_) => StaLtaPicker::NAME,
        }
    }
}

impl PhasePicker for Picker {
    fn name(&self) -> &str {
        Picker::name(self)
    }

    fn pick(&self, station: &ThreeComponent) -> Result<Vec<Pick>> {
        Picker::pick(self, station)
    }
}

impl From<PhaseNet> for Picker {
    fn from(p: PhaseNet) -> Self {
        Picker::PhaseNet(Box::new(p))
    }
}

impl From<StaLtaPicker> for Picker {
    fn from(p: StaLtaPicker) -> Self {
        Picker::StaLta(p)
    }
}
