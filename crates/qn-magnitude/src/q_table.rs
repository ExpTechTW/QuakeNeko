//! Gutenberg & Richter's (1956) attenuation function Q(Δ, h) for vertical P
//! waves, the calibration of the IASPEI (2013) body-wave magnitudes
//! `mb = log10(A/T) + Q(Δ, h) − 3.0` and `mB_BB = log10(Vmax/2π) + Q(Δ, h)
//! − 3.0` ([`crate::teleseismic`]).
//!
//! The table is the IASPEI Magnitude Working Group's Table 2 (2013 March 27
//! summary), as the USGS/NEIC digitised it in the 1960s from Gutenberg &
//! Richter's Figure 5, committed verbatim as `data/iaspei2013_q_pz.csv`
//! (source, retrieval and extraction in `data/README.md`): Δ = 20°–100° in
//! 1° steps, h = 0, 25, 50, 75, 100, 150, …, 700 km. Between nodes Q is
//! bilinear in Δ and h, as the standard says; outside the table there is
//! none.

use std::sync::LazyLock;

/// The table as published (two header rows, then `Δ,Q(h₀),Q(h₁),…`).
pub const Q_TABLE_CSV: &str = include_str!("../data/iaspei2013_q_pz.csv");

/// The parsed table: distance nodes (°), depth nodes (km) and Q per
/// distance row.
#[derive(Clone, Debug, PartialEq)]
pub struct QTable {
    /// Distance nodes, degrees, increasing.
    pub delta_deg: Vec<f64>,
    /// Depth nodes, km, increasing.
    pub depth_km: Vec<f64>,
    /// `q[i][k]`: Q at `delta_deg[i]`, `depth_km[k]`.
    pub q: Vec<Vec<f64>>,
}

/// Parses the published layout; `Err` with the offending line.
fn parse(text: &str) -> Result<QTable, String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let number = |s: &str| s.trim().parse::<f64>().map_err(|e| format!("{s:?}: {e}"));
    let _title = lines.next().ok_or("empty table")?;
    let header = lines.next().ok_or("no depth header")?;
    let depth_km = header
        .split(',')
        .skip(1)
        .map(number)
        .collect::<Result<Vec<f64>, String>>()?;
    let (mut delta_deg, mut q) = (Vec::new(), Vec::new());
    for line in lines {
        let mut cells = line.split(',');
        delta_deg.push(number(cells.next().unwrap_or(""))?);
        let row = cells.map(number).collect::<Result<Vec<f64>, String>>()?;
        if row.len() != depth_km.len() {
            return Err(format!(
                "{line:?}: {} values, {} depths",
                row.len(),
                depth_km.len()
            ));
        }
        q.push(row);
    }
    let increasing = |v: &[f64]| v.len() >= 2 && v.windows(2).all(|w| w[0] < w[1]);
    if !increasing(&delta_deg) || !increasing(&depth_km) {
        return Err("nodes must increase".into());
    }
    Ok(QTable {
        delta_deg,
        depth_km,
        q,
    })
}

/// The committed table, parsed once. A malformed committed file is a
/// programmer error (the tests parse it).
pub static Q_TABLE: LazyLock<QTable> = LazyLock::new(|| match parse(Q_TABLE_CSV) {
    Ok(t) => t,
    Err(e) => panic!("data/iaspei2013_q_pz.csv: {e}"),
});

/// The index `i` of the cell `[v[i], v[i+1]]` holding `x` and the fraction
/// across it; `None` outside `[v₀, v_last]` or for `NaN`.
fn cell(v: &[f64], x: f64) -> Option<(usize, f64)> {
    let (first, last) = (*v.first()?, *v.last()?);
    if !(x >= first && x <= last) {
        return None;
    }
    let i = v
        .partition_point(|&n| n <= x)
        .saturating_sub(1)
        .min(v.len() - 2);
    Some((i, (x - v[i]) / (v[i + 1] - v[i])))
}

impl QTable {
    /// Q at `delta_deg`, `depth_km`: bilinear between the four neighbouring
    /// nodes (exact on a node); `None` outside the table (Δ 20°–100°,
    /// h 0–700 km) or for non-finite input.
    pub fn q(&self, delta_deg: f64, depth_km: f64) -> Option<f64> {
        let (i, fx) = cell(&self.delta_deg, delta_deg)?;
        let (k, fz) = cell(&self.depth_km, depth_km)?;
        let at = |i: usize, k: usize| self.q[i][k];
        let row = |k: usize| at(i, k) + fx * (at(i + 1, k) - at(i, k));
        Some(row(k) + fz * (row(k + 1) - row(k)))
    }

    /// The distance range covered, degrees.
    pub fn delta_range(&self) -> (f64, f64) {
        (self.delta_deg[0], self.delta_deg[self.delta_deg.len() - 1])
    }

    /// The deepest focus covered, km.
    pub fn max_depth_km(&self) -> f64 {
        self.depth_km[self.depth_km.len() - 1]
    }
}

/// [`QTable::q`] of the committed table.
pub fn q_pz(delta_deg: f64, depth_km: f64) -> Option<f64> {
    Q_TABLE.q(delta_deg, depth_km)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape and a few cells read off the printed table.
    #[test]
    fn the_committed_table() {
        let t = &*Q_TABLE;
        assert_eq!(t.delta_deg.len(), 81);
        assert_eq!(t.delta_deg[0], 20.0);
        assert_eq!(t.delta_deg[80], 100.0);
        assert!(t.delta_deg.windows(2).all(|w| w[1] - w[0] == 1.0));
        assert_eq!(
            t.depth_km,
            [
                0.0, 25.0, 50.0, 75.0, 100.0, 150.0, 200.0, 250.0, 300.0, 350.0, 400.0, 450.0,
                500.0, 550.0, 600.0, 650.0, 700.0
            ]
        );
        assert!(t.q.iter().all(|r| r.len() == 17));
        assert!(t.q.iter().flatten().all(|v| (5.9..=7.6).contains(v)));
        // Rows 20, 50 and 100 as printed.
        assert_eq!(t.q[0][..6], [6.1, 6.1, 6.1, 6.1, 6.1, 6.2]);
        assert_eq!(t.q[0][16], 6.0);
        assert_eq!(t.q[30][0], 6.7);
        assert_eq!(
            t.q[80],
            [
                7.3, 7.3, 7.3, 7.4, 7.4, 7.3, 7.2, 7.2, 7.2, 7.2, 7.2, 7.2, 7.2, 7.2, 7.2, 7.2, 7.1
            ]
        );
        assert_eq!(t.delta_range(), (20.0, 100.0));
        assert_eq!(t.max_depth_km(), 700.0);
    }

    /// Exact on every node.
    #[test]
    fn exact_at_nodes() {
        let t = &*Q_TABLE;
        for (i, d) in t.delta_deg.iter().enumerate() {
            for (k, h) in t.depth_km.iter().enumerate() {
                assert_eq!(q_pz(*d, *h), Some(t.q[i][k]), "{d}° {h} km");
            }
        }
    }

    /// Bilinear between nodes: linear along each axis, the four-corner
    /// blend inside a cell.
    #[test]
    fn bilinear_between_nodes() {
        let t = &*Q_TABLE;
        let q = |i: usize, k: usize| t.q[i][k];
        // Δ 37.25°, h 0: a quarter of the way from row 37 to row 38.
        let want = q(17, 0) + 0.25 * (q(18, 0) - q(17, 0));
        assert!((q_pz(37.25, 0.0).unwrap() - want).abs() < 1e-12);
        // Δ 21°, h 16 km: 0.64 of the way from 0 to 25 km.
        let want = q(1, 0) + 0.64 * (q(1, 1) - q(1, 0));
        assert!((q_pz(21.0, 16.0).unwrap() - want).abs() < 1e-12);
        // Inside a cell, 21.11° and 16 km (the ISC parity event).
        let (fx, fz) = (0.11, 0.64);
        let want = (1.0 - fx) * (1.0 - fz) * q(1, 0)
            + fx * (1.0 - fz) * q(2, 0)
            + (1.0 - fx) * fz * q(1, 1)
            + fx * fz * q(2, 1);
        assert!((q_pz(21.11, 16.0).unwrap() - want).abs() < 1e-12);
        // Between 600 and 650 km.
        let want = q(60, 14) + (19.2 / 50.0) * (q(60, 15) - q(60, 14));
        assert!((q_pz(80.0, 619.2).unwrap() - want).abs() < 1e-12);
    }

    #[test]
    fn nothing_outside_the_table() {
        assert_eq!(q_pz(19.99, 10.0), None);
        assert_eq!(q_pz(100.01, 10.0), None);
        assert_eq!(q_pz(50.0, -0.1), None);
        assert_eq!(q_pz(50.0, 700.1), None);
        assert_eq!(q_pz(f64::NAN, 10.0), None);
        assert_eq!(q_pz(50.0, f64::NAN), None);
        assert!(q_pz(100.0, 700.0).is_some());
    }

    #[test]
    fn malformed_tables_are_refused() {
        assert!(parse("").is_err());
        assert!(parse("D\n,0,25\n20,6.1\n").is_err());
        assert!(parse("D\n,0,25\n20,6.1,x\n").is_err());
        assert!(parse("D\n,25,0\n20,6.1,6.2\n21,6.1,6.2\n").is_err());
        assert!(parse("D\n,0,25\n20,6.1,6.2\n21,6.1,6.2\n").is_ok());
    }
}
