//! HYPO71's quality classes (Lee & Lahr, 1975), exactly as HypoGo's
//! `locate.classify` assigns them.

const LETTERS: [char; 4] = ['A', 'B', 'C', 'D'];

fn index(c: char) -> usize {
    match c {
        'A' => 0,
        'B' => 1,
        'C' => 2,
        _ => 3,
    }
}

/// QS, the quality of the fit, from the weighted RMS (s) and the standard
/// errors ERH and ERZ (km):
///
/// | class | RMS      | ERH    | ERZ  |
/// |-------|----------|--------|------|
/// | A     | < 0.15   | ≤ 1.0  | ≤ 2  |
/// | B     | < 0.30   | ≤ 2.5  | ≤ 5  |
/// | C     | < 0.50   | ≤ 5.0  | —    |
/// | D     | otherwise              |||
///
/// Pass `f64::INFINITY` (or NaN) for errors that could not be computed, and
/// `erz = 0` for a fixed depth (HYPO71 leaves ERZ blank then).
pub fn quality_fit(rms: f64, erh: f64, erz: f64) -> char {
    let qs = if rms < 0.15 && erh <= 1.0 && erz <= 2.0 {
        0
    } else if rms < 0.30 && erh <= 2.5 && erz <= 5.0 {
        1
    } else if rms < 0.50 && erh <= 5.0 {
        2
    } else {
        3
    };
    LETTERS[qs]
}

/// QD, the quality of the station distribution, from the number of used
/// phases, the azimuthal gap (degrees), the nearest used station's distance
/// DMIN (km) and the depth (km; negative taken as 0):
///
/// | class | phases | GAP   | DMIN                 |
/// |-------|--------|-------|----------------------|
/// | A     | ≥ 6    | ≤ 90  | ≤ max(depth, 5)      |
/// | B     | ≥ 6    | ≤ 135 | ≤ max(2·depth, 10)   |
/// | C     | ≥ 6    | ≤ 180 | ≤ 50                 |
/// | D     | otherwise                      |||
pub fn quality_geometry(n_phases: usize, gap_deg: f64, dmin_km: f64, depth_km: f64) -> char {
    let depth = depth_km.max(0.0);
    let qd = if n_phases >= 6 && gap_deg <= 90.0 && dmin_km <= depth.max(5.0) {
        0
    } else if n_phases >= 6 && gap_deg <= 135.0 && dmin_km <= (2.0 * depth).max(10.0) {
        1
    } else if n_phases >= 6 && gap_deg <= 180.0 && dmin_km <= 50.0 {
        2
    } else {
        3
    };
    LETTERS[qd]
}

/// Q, the overall class: the mean of QS and QD with ties rounded toward the
/// worse class (A+B → B, A+C → B, A+D → C, B+C → C, …). Letters other than
/// `A`–`C` count as D.
pub fn quality_overall(fit: char, geometry: char) -> char {
    LETTERS[(index(fit) + index(geometry)).div_ceil(2)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_table() {
        let inf = f64::INFINITY;
        for (rms, erh, erz, want) in [
            (0.0, 0.0, 0.0, 'A'),
            (0.149, 1.0, 2.0, 'A'),
            (0.15, 1.0, 2.0, 'B'),
            (0.1, 1.01, 2.0, 'B'),
            (0.1, 1.0, 2.01, 'B'),
            (0.299, 2.5, 5.0, 'B'),
            (0.30, 2.5, 5.0, 'C'),
            (0.1, 2.51, 1.0, 'C'),
            (0.1, 1.0, 5.01, 'C'),
            (0.1, 1.0, 1e9, 'C'), // ERZ does not matter for C
            (0.499, 5.0, inf, 'C'),
            (0.50, 1.0, 1.0, 'D'),
            (0.1, 5.01, 1.0, 'D'),
            (0.1, inf, 0.0, 'D'),
            (0.1, f64::NAN, 0.0, 'D'),
            (f64::NAN, 0.0, 0.0, 'D'),
        ] {
            assert_eq!(
                quality_fit(rms, erh, erz),
                want,
                "rms {rms} erh {erh} erz {erz}"
            );
        }
    }

    #[test]
    fn geometry_table() {
        for (n, gap, dmin, depth, want) in [
            (6, 90.0, 5.0, 0.0, 'A'),
            (6, 90.0, 12.0, 12.0, 'A'),
            (5, 10.0, 1.0, 10.0, 'D'), // too few phases for any class
            (6, 90.1, 5.0, 10.0, 'B'),
            (6, 90.0, 5.01, -3.0, 'B'), // negative depth counts as 0
            (6, 135.0, 10.0, 2.0, 'B'),
            (6, 135.0, 24.0, 12.0, 'B'),
            (6, 135.0, 24.1, 12.0, 'C'),
            (6, 135.1, 1.0, 10.0, 'C'),
            (6, 180.0, 50.0, 0.0, 'C'),
            (6, 180.1, 1.0, 10.0, 'D'),
            (6, 10.0, 50.1, 10.0, 'D'),
            (40, 360.0, 0.0, 10.0, 'D'),
        ] {
            assert_eq!(
                quality_geometry(n, gap, dmin, depth),
                want,
                "n {n} gap {gap} dmin {dmin} z {depth}"
            );
        }
    }

    #[test]
    fn overall_rounds_toward_worse() {
        let table = [
            ('A', 'A', 'A'),
            ('A', 'B', 'B'),
            ('B', 'A', 'B'),
            ('A', 'C', 'B'),
            ('A', 'D', 'C'),
            ('B', 'B', 'B'),
            ('B', 'C', 'C'),
            ('B', 'D', 'C'),
            ('C', 'C', 'C'),
            ('C', 'D', 'D'),
            ('D', 'D', 'D'),
            ('D', 'A', 'C'),
            ('x', 'A', 'C'), // unknown letters count as D
        ];
        for (s, d, want) in table {
            assert_eq!(quality_overall(s, d), want, "{s}+{d}");
        }
    }
}
