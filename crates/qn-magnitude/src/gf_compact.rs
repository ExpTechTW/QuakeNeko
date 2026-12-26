//! `GFS2`, the compact form of a Green's-function store.
//!
//! The inversion uses nothing above 0.1 Hz, while a `GFS1` store holds 32-bit
//! samples up to 1 Hz. `GFS2` keeps every second sample of the traces after
//! a half-band low-pass, as whole numbers of at most 12 bits, and stores
//! their differences. Reading puts the samples between them back with the
//! same filter, so a store has the sampling interval it had before.
//!
//! Layout (little-endian): the header of `GFS1` with its own magic; for each
//! trace `start: i32` (samples of the store, even), `len: u32` (kept
//! samples), `begin: f32`, `end: f32`, `step: f32`; then the differences of
//! all traces as zigzag `u16`: every low byte, then every high byte.

use std::io;

use rayon::prelude::*;

use super::{GfStore, GfTrace, Header, LeBytes, invalid, truncated};

pub(super) const MAGIC: &[u8; 4] = b"GFS2";

/// Side taps of the half-band filter that are not zero, on each side.
const TAPS: usize = 8;

/// The half-band low-pass (Kaiser window, about 90 dB): its taps at the odd
/// offsets 1, 3, 5… The one at 0 is 0.5, those at even offsets are 0.
fn half_band() -> [f64; TAPS] {
    let bessel_i0 = |x: f64| {
        let (mut term, mut sum) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x / (2.0 * f64::from(k))).powi(2);
            sum += term;
        }
        sum
    };
    const BETA: f64 = 9.0;
    let half_width = (2 * TAPS) as f64;
    let mut taps: [f64; TAPS] = std::array::from_fn(|k| {
        let at = (2 * k + 1) as f64;
        let sinc = (std::f64::consts::FRAC_PI_2 * at).sin() / (std::f64::consts::PI * at);
        let window = bessel_i0(BETA * (1.0 - (at / half_width).powi(2)).sqrt());
        sinc * window / bessel_i0(BETA)
    });
    // Constant input stays as it is.
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t *= 0.25 / sum);
    taps
}

/// The samples of the store from the `kept` ones, two for each.
fn restore(kept: &[f64], taps: &[f64; TAPS]) -> Vec<f32> {
    let at = |i: isize| kept[i.clamp(0, kept.len() as isize - 1) as usize];
    let mut out = Vec::with_capacity(2 * kept.len());
    for i in 0..kept.len() as isize {
        out.push(at(i) as f32);
        let between = |k: usize| at(i - k as isize) + at(i + 1 + k as isize);
        let sum: f64 = taps.iter().enumerate().map(|(k, t)| t * between(k)).sum();
        out.push((2.0 * sum) as f32);
    }
    out
}

/// Reads a store after its magic.
pub(super) fn read(mut cur: LeBytes) -> io::Result<GfStore> {
    let header = Header::read(&mut cur)?;
    struct Entry {
        start: i32,
        begin: f32,
        end: f32,
        step: f32,
        /// Where its differences start, and how many there are.
        at: usize,
        len: usize,
    }
    let mut entries = Vec::new();
    let mut total = 0usize;
    for _ in 0..header.traces()? {
        let start = cur.i32()?;
        let len = cur.i32()?;
        let len = usize::try_from(len).map_err(|_| invalid("negative trace length"))?;
        entries.push(Entry {
            start,
            begin: cur.f32()?,
            end: cur.f32()?,
            step: cur.f32()?,
            at: total,
            len,
        });
        total = total.checked_add(len).ok_or_else(truncated)?;
    }
    if cur.0.len() / 2 < total {
        return Err(truncated());
    }
    let (low, high) = cur.0.split_at(total);
    let taps = half_band();
    let traces = entries
        .par_iter()
        .map(|e| {
            let span = e.at..e.at + e.len;
            let mut sum = 0i32;
            let kept: Vec<f64> = low[span.clone()]
                .iter()
                .zip(&high[span])
                .map(|(&low, &high)| {
                    let z = i32::from(u16::from_le_bytes([low, high]));
                    sum = sum.wrapping_add((z >> 1) ^ -(z & 1));
                    f64::from(sum) * f64::from(e.step)
                })
                .collect();
            GfTrace {
                itmin: e.start,
                data: restore(&kept, &taps),
                begin: e.begin,
                end: e.end,
            }
        })
        .collect();
    Ok(header.store(traces))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Largest kept number, 12 bits. Of 400 inversions with noise 399 chose
    /// the same centroid, time and stations as with the plain store, with Mw
    /// at most 0.005 off (`the_asset_gives_the_solutions_of_the_plain_store`).
    /// With 3 stations or several times the noise about 1 in 100 takes a node
    /// that fits as well, and Mw moves by up to 0.03. 14 bits make the file a
    /// quarter larger.
    const PEAK: f64 = 4_095.0;

    /// The compact form of `store`.
    pub fn write(store: &GfStore) -> Vec<u8> {
        let taps = half_band();
        let mut out = MAGIC.to_vec();
        for n in [store.n_depth, store.n_dist, store.n_comp] {
            out.extend((n as i32).to_le_bytes());
        }
        for x in [
            store.deltat,
            store.depth0_m,
            store.ddepth_m,
            store.dist0_m,
            store.ddist_m,
        ] {
            out.extend(x.to_le_bytes());
        }
        let (mut low, mut high) = (Vec::new(), Vec::new());
        for t in &store.traces {
            // From before the filter reaches the first sample until it has
            // left the last one.
            let reach = 2 * TAPS as i32 + 2;
            let mut start = (t.itmin - reach) & !1;
            let len = (t.itmin + t.data.len() as i32 + reach - start) / 2 + 1;
            let kept: Vec<f64> = (0..len)
                .map(|i| {
                    let i = start + 2 * i;
                    let side = |(k, tap): (usize, &f64)| {
                        let d = 2 * k as i32 + 1;
                        tap * (t.value(i - d) + t.value(i + d))
                    };
                    0.5 * t.value(i) + taps.iter().enumerate().map(side).sum::<f64>()
                })
                .collect();
            let peak = kept.iter().fold(0.0f64, |m, x| m.max(x.abs()));
            let step = if peak > 0.0 {
                (peak / PEAK) as f32
            } else {
                1.0
            };
            let mut q: Vec<i32> = kept
                .iter()
                .map(|x| (x / f64::from(step)).round().clamp(-PEAK, PEAK) as i32)
                .collect();
            // The flat ends say nothing: `begin` and `end` do. Keep as much of
            // them as the filter needs to see.
            let flat = |x: &[i32]| x.iter().take_while(|&&v| v == x[0]).count();
            let head = flat(&q).saturating_sub(TAPS + 1);
            q.drain(..head);
            start += 2 * head as i32;
            q.reverse();
            let tail = flat(&q).saturating_sub(TAPS + 1).min(q.len() - 1);
            q.drain(..tail);
            q.reverse();
            out.extend(start.to_le_bytes());
            out.extend((q.len() as i32).to_le_bytes());
            for x in [t.begin, t.end, step] {
                out.extend(x.to_le_bytes());
            }
            let mut last = 0;
            for v in q {
                let d = v - last;
                last = v;
                let [l, h] = (((d << 1) ^ (d >> 31)) as u16).to_le_bytes();
                low.push(l);
                high.push(h);
            }
        }
        out.extend(low);
        out.extend(high);
        out
    }

    /// The plain form of `store`.
    pub fn write_plain(store: &GfStore) -> Vec<u8> {
        let mut out = write(&GfStore {
            traces: Vec::new(),
            ..store.clone()
        });
        out[..4].copy_from_slice(b"GFS1");
        for t in &store.traces {
            out.extend(t.itmin.to_le_bytes());
            out.extend((t.data.len() as i32).to_le_bytes());
            for x in [t.begin, t.end].iter().chain(&t.data) {
                out.extend(x.to_le_bytes());
            }
        }
        out
    }

    fn store(traces: Vec<GfTrace>) -> GfStore {
        GfStore {
            deltat: 0.5,
            depth0_m: 0.0,
            ddepth_m: 2000.0,
            dist0_m: 5000.0,
            ddist_m: 5000.0,
            n_depth: 1,
            n_dist: 1,
            n_comp: traces.len(),
            traces,
        }
    }

    /// Ten traces that start and end anywhere: a ramp to a static offset with
    /// waves up to 0.15 Hz on it.
    fn smooth() -> GfStore {
        let trace = |c: i32| {
            let c0 = f64::from(c);
            let end = (c0 - 4.0) * 1e-20;
            let n = 201 + c as usize;
            let data = (0..n)
                .map(|i| {
                    let x = i as f64 / (n - 1) as f64;
                    let ramp = x * x * (3.0 - 2.0 * x);
                    let bell = (std::f64::consts::PI * x).sin().powi(4);
                    let wave = (std::f64::consts::TAU * (0.03 + 0.012 * c0) * 0.5 * i as f64).sin();
                    (end * ramp + 3e-20 * bell * wave) as f32
                })
                .collect();
            GfTrace {
                itmin: 7 * c - 30,
                data,
                begin: 0.0,
                end: end as f32,
            }
        };
        store((0..10).map(trace).collect())
    }

    /// Largest difference of two traces, in parts of the largest value.
    fn off(a: &GfTrace, b: &GfTrace) -> f64 {
        let from = a.itmin.min(b.itmin) - 50;
        let to = (a.itmin + a.data.len() as i32).max(b.itmin + b.data.len() as i32) + 50;
        let peak = (from..to).fold(0.0f64, |m, i| m.max(a.value(i).abs()));
        (from..to).fold(0.0f64, |m, i| m.max((a.value(i) - b.value(i)).abs())) / peak
    }

    #[test]
    fn compact_traces_come_back() {
        let old = smooth();
        let bytes = write(&old);
        let new = GfStore::from_raw_bytes(&bytes).unwrap();
        assert_eq!(
            (new.deltat, new.dist0_m, new.n_comp),
            (old.deltat, old.dist0_m, old.n_comp)
        );
        for (c, (a, b)) in old.traces.iter().zip(&new.traces).enumerate() {
            assert!(off(a, b) < 5e-4, "trace {c}: {}", off(a, b));
            assert_eq!((a.begin, a.end), (b.begin, b.end));
        }
        assert!(bytes.len() < write_plain(&old).len() / 3);
    }

    #[test]
    fn compact_traces_without_any_shape() {
        let flat = |begin: f32, end: f32, data: Vec<f32>| GfTrace {
            itmin: 5,
            data,
            begin,
            end,
        };
        let mut traces = vec![flat(0.0, 0.0, vec![]); 7];
        traces.extend([
            flat(0.0, 0.0, vec![0.0; 40]),
            flat(2.0, 2.0, vec![2.0; 41]),
            flat(-1.0, -1.0, vec![-1.0]),
        ]);
        let old = store(traces);
        let new = GfStore::from_raw_bytes(&write(&old)).unwrap();
        for (a, b) in old.traces.iter().zip(&new.traces) {
            for i in -40..90 {
                assert!((a.value(i) - b.value(i)).abs() < 2e-4, "{a:?} {b:?}");
            }
            assert!(b.data.len() < 24, "flat ends are left out");
        }
    }

    #[test]
    fn broken_compact_stores() {
        let bytes = write(&smooth());
        let kind = |b: &[u8]| GfStore::from_raw_bytes(b).map(|_| ()).unwrap_err().kind();
        for cut in [0, 3, 4, 20, 55, 60, 70, 56 + 200, bytes.len() - 1] {
            assert_eq!(kind(&bytes[..cut]), io::ErrorKind::UnexpectedEof, "{cut}");
        }
        let with = |at: usize, x: [u8; 4]| {
            let mut b = bytes.clone();
            b[at..at + 4].copy_from_slice(&x);
            b
        };
        for (at, x) in [
            (0, *b"GFS3"),
            (4, (-1i32).to_le_bytes()),
            (12, 9i32.to_le_bytes()),
            (60, (-1i32).to_le_bytes()),
        ] {
            assert_eq!(kind(&with(at, x)), io::ErrorKind::InvalidData, "at {at}");
        }
        assert_eq!(
            kind(&with(60, i32::MAX.to_le_bytes())),
            io::ErrorKind::UnexpectedEof
        );
        // A start far outside is a trace that has long ended.
        let far = GfStore::from_raw_bytes(&with(56, i32::MIN.to_le_bytes())).unwrap();
        assert_eq!(far.traces[0].value(i32::MAX), f64::from(far.traces[0].end));
        // More traces than there are: what follows is read as their entries.
        assert!(GfStore::from_raw_bytes(&with(4, i32::MAX.to_le_bytes())).is_err());
    }

    /// Makes the asset: `QN_GF_SOURCE=plain.bin.zst QN_GF_TARGET=compact.bin
    /// cargo test --release -p qn-magnitude pack_store -- --ignored --nocapture`,
    /// then `zstd -19 compact.bin`. The plain store is
    /// `assets/gf/gf_taiwan_reg.bin.zst` of commit 53a9835. Prints how far the two are apart in the
    /// bands of the inversion.
    #[test]
    #[ignore = "needs the plain store, which is not in the repository"]
    fn pack_store() {
        let path = |name| std::path::PathBuf::from(std::env::var_os(name).expect(name));
        let old = GfStore::load(path("QN_GF_SOURCE")).unwrap();
        let bytes = write(&old);
        std::fs::write(path("QN_GF_TARGET"), &bytes).unwrap();
        let new = GfStore::from_raw_bytes(&bytes).unwrap();
        for (lo, hi) in [(0.01, 0.05), (0.02, 0.05), (0.05, 0.10)] {
            let band = super::super::CmtBand { lo, hi };
            let nodes = [&old, &new].map(|s| super::super::FilteredStore::new(s, band));
            // From 30 s before the origin: the inversion reads nothing earlier.
            // The filter starts 60 s before it on noise of the plain store at
            // 1 Hz, which the compact one does not have; near the source
            // that start is still seen (the largest difference).
            let from = nodes[0].off as usize / 2;
            let mut off: Vec<f64> = (0..old.n_depth * old.n_dist)
                .into_par_iter()
                .map(|k| {
                    let [a, b] = [0, 1].map(|i| nodes[i].node(k / old.n_dist, k % old.n_dist));
                    let largest = |f: &dyn Fn(usize, usize) -> f64| {
                        (0..a.len())
                            .flat_map(|c| (from..a[c].len()).map(move |i| (c, i)))
                            .fold(0.0f64, |m, (c, i)| m.max(f(c, i).abs()))
                    };
                    largest(&|c, i| a[c][i] - b[c][i]) / largest(&|c, i| a[c][i])
                })
                .collect();
            off.sort_by(f64::total_cmp);
            let (mid, max) = (off[off.len() / 2], off[off.len() - 1]);
            let p99 = off[off.len() * 99 / 100];
            println!(
                "{lo}-{hi} Hz: difference of a node, median {mid:.1e}, 99 % {p99:.1e}, largest {max:.1e}"
            );
            assert!(p99 < 3e-3 && max < 2e-2);
        }
    }
}
