//! Either picker behind one type, so an application can hold and pass
//! whichever the user chose.

use crate::phasenet::PhaseNet;
use crate::stalta::StaLtaPicker;

/// Either picker, behind one type.
#[derive(Clone, Debug)]
pub enum Picker {
    /// The neural-network picker.
    PhaseNet(Box<PhaseNet>),
    /// The classic STA/LTA + AIC picker.
    StaLta(StaLtaPicker),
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
