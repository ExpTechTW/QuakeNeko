//! Three-component input and its alignment into gap-free segments.

use crate::error::{PickerError, Result};
use qn_core::{Epoch, Nslc, Trace};

/// One station's (or instrument's) three components, raw counts.
///
/// `n` and `e` may be missing: a missing horizontal is replaced by the other
/// one, and a vertical-only station has Z copied into both horizontals — the
/// way gdms-eq feeds single-component stations to PhaseNet. Traces may contain
/// NaN where data are missing (as [`qn_core::TraceBuffer::contiguous`] fills
/// gaps); the pickers never fill gaps, they split the record there.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreeComponent {
    /// The vertical component.
    pub z: Trace,
    /// The north (or `1`) component.
    pub n: Option<Trace>,
    /// The east (or `2`) component.
    pub e: Option<Trace>,
}

/// Which horizontals a [`ThreeComponent`] actually has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Horizontals {
    Both,
    One,
    None,
}

impl ThreeComponent {
    /// Bundles three components.
    pub fn new(z: Trace, n: Option<Trace>, e: Option<Trace>) -> Self {
        Self { z, n, e }
    }

    /// A vertical-only station.
    pub fn vertical_only(z: Trace) -> Self {
        Self {
            z,
            n: None,
            e: None,
        }
    }

    /// Groups traces by the last letter of their channel code: `Z`; `N` or `1`;
    /// `E` or `2`. Errors when there is no vertical, when a component appears
    /// twice, or on any other component letter.
    pub fn from_traces(traces: impl IntoIterator<Item = Trace>) -> Result<Self> {
        let (mut z, mut n, mut e) = (None, None, None);
        for tr in traces {
            let c = tr.nslc.component().to_ascii_uppercase();
            let slot = match c {
                'Z' => &mut z,
                'N' | '1' => &mut n,
                'E' | '2' => &mut e,
                _ => {
                    return Err(PickerError::UnknownComponent {
                        channel: tr.nslc.to_string(),
                        component: c,
                    });
                }
            };
            if slot.is_some() {
                return Err(PickerError::DuplicateComponent(c));
            }
            *slot = Some(tr);
        }
        let z = z.ok_or(PickerError::MissingVertical)?;
        Ok(Self { z, n, e })
    }

    /// Whether at least one horizontal is present.
    pub fn has_horizontals(&self) -> bool {
        self.n.is_some() || self.e.is_some()
    }

    pub(crate) fn horizontals(&self) -> Horizontals {
        match (&self.n, &self.e) {
            (Some(_), Some(_)) => Horizontals::Both,
            (None, None) => Horizontals::None,
            _ => Horizontals::One,
        }
    }

    /// The channel S picks are reported on: N if present, else E, else Z.
    pub(crate) fn s_nslc(&self) -> &Nslc {
        self.n
            .as_ref()
            .or(self.e.as_ref())
            .map_or(&self.z.nslc, |t| &t.nslc)
    }
}

/// One gap-free run where all three components have finite samples, on the
/// vertical's sample grid; raw counts as `f64`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Segment3 {
    /// Index of the first sample within the aligned span.
    pub offset: usize,
    /// Time of the first sample.
    pub start: Epoch,
    pub z: Vec<f64>,
    pub n: Vec<f64>,
    pub e: Vec<f64>,
}

impl Segment3 {
    pub(crate) fn len(&self) -> usize {
        self.z.len()
    }
}

/// The span the three components share and its gap-free segments.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Aligned {
    /// Time of the first sample of the shared span (on Z's grid).
    pub start: Epoch,
    pub rate: f64,
    /// Samples in the shared span.
    pub len: usize,
    pub segments: Vec<Segment3>,
}

/// Two sample rates are the same when they differ by less than this fraction
/// (as in `qn_core::Trace`).
const RATE_TOL: f64 = 1e-6;

pub(crate) fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() <= RATE_TOL * a.abs().max(b.abs())
}

/// Puts the components on the vertical's grid (other components' starts
/// rounded to the nearest Z sample, as gdms-eq's `Read3C` anchors its grid at
/// Z), intersects their spans and splits the result wherever any component is
/// non-finite. `min_rate` is the lowest acceptable rate.
pub(crate) fn align(tc: &ThreeComponent, min_rate: f64) -> Result<Aligned> {
    let rate = tc.z.rate;
    if !rate.is_finite() || rate < min_rate || rate <= 0.0 {
        return Err(PickerError::UnsupportedRate {
            rate,
            min: min_rate,
        });
    }
    for tr in [&tc.n, &tc.e].into_iter().flatten() {
        if !same_rate(tr.rate, rate) {
            return Err(PickerError::RateMismatch {
                channel: tr.nslc.to_string(),
                expected: rate,
                found: tr.rate,
            });
        }
    }
    let (n, e) = match (&tc.n, &tc.e) {
        (Some(n), Some(e)) => (n, e),
        (Some(h), None) | (None, Some(h)) => (h, h),
        (None, None) => (&tc.z, &tc.z),
    };
    let offset = |t: &Trace| -> i64 {
        let o = ((t.start - tc.z.start) * rate).round();
        // Clamp absurd offsets instead of overflowing; they never overlap anyway.
        o.clamp(-(i64::MAX / 4) as f64, (i64::MAX / 4) as f64) as i64
    };
    let (on, oe) = (offset(n), offset(e));
    let lo = 0i64.max(on).max(oe);
    let hi = (tc.z.len() as i64)
        .min(on + n.len() as i64)
        .min(oe + e.len() as i64);
    let start = tc.z.start + lo as f64 / rate;
    if hi <= lo {
        return Ok(Aligned {
            start,
            rate,
            len: 0,
            segments: Vec::new(),
        });
    }
    let len = (hi - lo) as usize;
    let at = |t: &Trace, o: i64, i: i64| t.data[(i - o) as usize] as f64;
    let mut segments = Vec::new();
    let mut cur: Option<Segment3> = None;
    for i in lo..hi {
        let (vz, vn, ve) = (at(&tc.z, 0, i), at(n, on, i), at(e, oe, i));
        if vz.is_finite() && vn.is_finite() && ve.is_finite() {
            let seg = cur.get_or_insert_with(|| {
                let rem = (hi - i) as usize;
                Segment3 {
                    offset: (i - lo) as usize,
                    start: tc.z.start + i as f64 / rate,
                    z: Vec::with_capacity(rem),
                    n: Vec::with_capacity(rem),
                    e: Vec::with_capacity(rem),
                }
            });
            seg.z.push(vz);
            seg.n.push(vn);
            seg.e.push(ve);
        } else if let Some(seg) = cur.take() {
            segments.push(seg);
        }
    }
    segments.extend(cur);
    Ok(Aligned {
        start,
        rate,
        len,
        segments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(cha: &str, start: f64, rate: f64, data: Vec<f32>) -> Trace {
        Trace::new(Nslc::new("TW", "TEST", "", cha), start, rate, data)
    }

    #[test]
    fn from_traces_groups_and_rejects() {
        let tc = ThreeComponent::from_traces([
            tr("HH1", 0.0, 100.0, vec![1.0]),
            tr("HHZ", 0.0, 100.0, vec![2.0]),
            tr("HH2", 0.0, 100.0, vec![3.0]),
        ])
        .expect("groups");
        assert_eq!(tc.z.data, vec![2.0]);
        assert_eq!(tc.n.as_ref().map(|t| t.data[0]), Some(1.0));
        assert_eq!(tc.e.as_ref().map(|t| t.data[0]), Some(3.0));
        assert!(tc.has_horizontals());
        assert_eq!(tc.horizontals(), Horizontals::Both);
        assert_eq!(tc.s_nslc().cha, "HH1");

        assert!(matches!(
            ThreeComponent::from_traces([tr("HHN", 0.0, 100.0, vec![])]),
            Err(PickerError::MissingVertical)
        ));
        assert!(matches!(
            ThreeComponent::from_traces([
                tr("HHZ", 0.0, 100.0, vec![]),
                tr("HHZ", 0.0, 100.0, vec![])
            ]),
            Err(PickerError::DuplicateComponent('Z'))
        ));
        assert!(matches!(
            ThreeComponent::from_traces([
                tr("HHZ", 0.0, 100.0, vec![]),
                tr("HHX", 0.0, 100.0, vec![])
            ]),
            Err(PickerError::UnknownComponent { component: 'X', .. })
        ));
        let v = ThreeComponent::vertical_only(tr("HHZ", 0.0, 100.0, vec![]));
        assert!(!v.has_horizontals());
        assert_eq!(v.horizontals(), Horizontals::None);
        assert_eq!(v.s_nslc().cha, "HHZ");
        let one = ThreeComponent::new(
            tr("HHZ", 0.0, 1.0, vec![]),
            None,
            Some(tr("HHE", 0.0, 1.0, vec![])),
        );
        assert_eq!(one.horizontals(), Horizontals::One);
        assert_eq!(one.s_nslc().cha, "HHE");
    }

    #[test]
    fn align_offsets_rounding_and_intersection() {
        let z = tr("HHZ", 100.0, 100.0, (0..10).map(|i| i as f32).collect());
        // N starts 2.4 samples later -> rounds to 2; E starts 1 sample earlier.
        let n = tr(
            "HHN",
            100.024,
            100.0,
            (0..10).map(|i| 100.0 + i as f32).collect(),
        );
        let e = tr(
            "HHE",
            99.99,
            100.0,
            (0..10).map(|i| 200.0 + i as f32).collect(),
        );
        let a = align(&ThreeComponent::new(z, Some(n), Some(e)), 20.0).expect("aligned");
        assert_eq!(a.len, 7); // Z 0..10, N 2..12, E -1..9 -> 2..9
        assert!((a.start - 100.02).abs() < 1e-9);
        assert_eq!(a.segments.len(), 1);
        let s = &a.segments[0];
        assert_eq!(s.offset, 0);
        assert_eq!(s.z, vec![2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        assert_eq!(s.n[0], 100.0);
        assert_eq!(s.e[0], 203.0);
        assert_eq!(s.len(), 7);
    }

    #[test]
    fn align_errors_and_empty() {
        let z = tr("HHZ", 0.0, 10.0, vec![0.0; 10]);
        assert!(matches!(
            align(&ThreeComponent::vertical_only(z), 20.0),
            Err(PickerError::UnsupportedRate { .. })
        ));
        for bad in [0.0, -5.0, f64::NAN, f64::INFINITY] {
            let z = tr("HHZ", 0.0, bad, vec![0.0; 10]);
            assert!(
                align(&ThreeComponent::vertical_only(z), 0.0).is_err(),
                "{bad}"
            );
        }
        let z = tr("HHZ", 0.0, 100.0, vec![0.0; 10]);
        let n = tr("HHN", 0.0, 50.0, vec![0.0; 10]);
        assert!(matches!(
            align(&ThreeComponent::new(z.clone(), Some(n), None), 20.0),
            Err(PickerError::RateMismatch { .. })
        ));
        let late = tr("HHN", 10.0, 100.0, vec![0.0; 10]);
        let a = align(&ThreeComponent::new(z.clone(), Some(late), None), 20.0).expect("ok");
        assert_eq!(a.len, 0);
        assert!(a.segments.is_empty());
        let empty = tr("HHZ", 0.0, 100.0, vec![]);
        assert!(
            align(&ThreeComponent::vertical_only(empty), 20.0)
                .expect("ok")
                .segments
                .is_empty()
        );
    }

    #[test]
    fn align_splits_at_nan_and_substitutes_components() {
        let mut d: Vec<f32> = (0..20).map(|i| i as f32).collect();
        d[5] = f32::NAN;
        d[6] = f32::NAN;
        let z = tr("HHZ", 0.0, 100.0, (0..20).map(|i| -(i as f32)).collect());
        let mut e: Vec<f32> = vec![1.0; 20];
        e[15] = f32::NAN;
        let tc = ThreeComponent::new(
            z.clone(),
            Some(tr("HHN", 0.0, 100.0, d)),
            Some(tr("HHE", 0.0, 100.0, e)),
        );
        let a = align(&tc, 20.0).expect("ok");
        let spans: Vec<(usize, usize)> = a.segments.iter().map(|s| (s.offset, s.len())).collect();
        assert_eq!(spans, vec![(0, 5), (7, 8), (16, 4)]);
        assert!((a.segments[1].start - 0.07).abs() < 1e-12);

        // vertical only: Z copied into both horizontals
        let a = align(&ThreeComponent::vertical_only(z.clone()), 20.0).expect("ok");
        assert_eq!(a.segments[0].n, a.segments[0].z);
        assert_eq!(a.segments[0].e, a.segments[0].z);
        // one horizontal: copied into the other
        let n = tr("HHN", 0.0, 100.0, vec![3.0; 20]);
        let a = align(&ThreeComponent::new(z, Some(n), None), 20.0).expect("ok");
        assert_eq!(a.segments[0].e, vec![3.0; 20]);
    }
}
