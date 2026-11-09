//! Constants specific to gdms-eq's pipeline, kept coefficient for coefficient.

use crate::butter::Sos;

/// gdms-eq `dsp.MLBand`: the causal 20th-order 1–10 Hz Butterworth band-pass
/// at 50 Hz that the shipped PhaseNet models were trained behind
/// (ml-p-s-picking `ML_SOS_BAND`). Five high-pass then five low-pass sections;
/// apply with [`crate::sosfilt`]. Changing it means retraining the model.
pub const ML_BAND_50HZ: [Sos; 10] = [
    Sos::from_row([
        0.9769037485204,
        -1.9538074970408,
        0.9769037485204,
        1.0,
        -1.946073828052,
        0.9615411660298,
    ]),
    Sos::from_row([
        0.9424328308459,
        -1.8848656616918,
        0.9424328308459,
        1.0,
        -1.877404882092,
        0.8923264412918,
    ]),
    Sos::from_row([
        0.9149691441131,
        -1.8299382882262,
        0.9149691441131,
        1.0,
        -1.822694925196,
        0.837181651256,
    ]),
    Sos::from_row([
        0.8959987277275,
        -1.791997455455,
        0.8959987277275,
        1.0,
        -1.78490427193,
        0.7990906389804,
    ]),
    Sos::from_row([
        0.8863374802187,
        -1.7726749604374,
        0.8863374802187,
        1.0,
        -1.765658260281,
        0.7796916605933,
    ]),
    Sos::from_row([
        0.8063260828207,
        -0.2700669605498,
        0.8063260828207,
        1.0,
        -0.6719798550872,
        0.938845023254,
    ]),
    Sos::from_row([
        0.8764452158503,
        -0.0724585508629,
        0.8764452158503,
        1.0,
        -0.8264759910073,
        0.8561761588872,
    ]),
    Sos::from_row([
        0.8131516681065,
        0.4489047889149,
        0.8131516681065,
        1.0,
        -1.10962299915,
        0.7141202529829,
    ]),
    Sos::from_row([
        1.228277124762,
        2.0952033850588,
        1.228277124762,
        1.0,
        -1.413006561919,
        0.5638384962434,
    ]),
    Sos::from_row([
        0.00431639855615,
        -0.001820648687,
        0.00431639855615,
        1.0,
        -0.6139497794955,
        0.9834048810788,
    ]),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::butter::sos_response;

    #[test]
    fn ml_band_passes_1_to_10_hz() {
        assert!((sos_response(&ML_BAND_50HZ, 3.0, 50.0).norm() - 1.0).abs() < 0.01);
        assert!(sos_response(&ML_BAND_50HZ, 0.2, 50.0).norm() < 1e-4);
        assert!(sos_response(&ML_BAND_50HZ, 20.0, 50.0).norm() < 1e-3);
    }
}
