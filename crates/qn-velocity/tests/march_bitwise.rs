//! Bit-level pins on the fast-marching solver: the library against a verbatim
//! copy of the pre-optimisation solver (`reference/march_old.rs`), and an
//! FNV-1a checksum of a heterogeneous field captured from that solver.

#[path = "reference/march_old.rs"]
mod march_old;

use qn_velocity::tt3d::{MarchGrid, march};

/// A heterogeneous medium on irregular levels: lateral and vertical
/// gradients, a step, a low-velocity lens and deterministic noise.
fn medium(nx: usize, ny: usize, nz: usize, h: f64) -> (MarchGrid, Vec<f32>) {
    let mut z = vec![0.0];
    for k in 1..nz {
        let dz = 0.4 + 0.6 * ((k * 7 % 5) as f64) / 4.0 + 0.02 * k as f64;
        z.push(z[k - 1] + dz);
    }
    let g = MarchGrid {
        nx,
        ny,
        x0: -(nx as f64 - 1.0) * h * 0.45,
        y0: -(ny as f64 - 1.0) * h * 0.55,
        h,
        z: z.clone(),
    };
    let mut s = vec![0f32; g.size()];
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for (k, &zz) in z.iter().enumerate() {
        for j in 0..ny {
            for i in 0..nx {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let noise = ((state >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 0.3;
                let x = g.x0 + i as f64 * h;
                let y = g.y0 + j as f64 * h;
                let mut v = 3.2 + 0.08 * zz + 0.03 * x - 0.02 * y + noise;
                if zz > 0.35 * z[nz - 1] + 0.05 * x {
                    v += 1.1;
                }
                let lens = (x - 3.0).powi(2) + (y + 2.0).powi(2) + (zz - 6.0).powi(2);
                if lens < 16.0 {
                    v -= 0.9;
                }
                s[g.index(i, j, k)] = (1.0 / v) as f32;
            }
        }
    }
    (g, s)
}

/// `f` in the reference's node order.
fn reference_order(g: &MarchGrid, f: &[f32]) -> Vec<f32> {
    let mut out = vec![0f32; f.len()];
    for k in 0..g.z.len() {
        for j in 0..g.ny {
            for i in 0..g.nx {
                out[march_old::index(g, i, j, k)] = f[g.index(i, j, k)];
            }
        }
    }
    out
}

/// The library's field for the slownesses `s`, in the reference's order.
fn solved(g: &MarchGrid, s: &[f32], (sx, sy, sz): (f64, f64, f64)) -> Vec<f32> {
    reference_order(g, &march(g, s, sx, sy, sz).unwrap())
}

fn fnv1a(fields: &[Vec<f32>]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for f in fields {
        for v in f {
            for b in v.to_bits().to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    h
}

fn sources(g: &MarchGrid) -> Vec<(f64, f64, f64)> {
    let zmax = g.z[g.z.len() - 1];
    let xmax = g.x0 + (g.nx - 1) as f64 * g.h;
    let ymax = g.y0 + (g.ny - 1) as f64 * g.h;
    vec![
        (0.3, -0.2, 0.0),
        (g.x0, g.y0, zmax),
        (xmax, ymax, 0.5 * zmax),
        (0.5 * (g.x0 + xmax) + 0.7, g.y0 + 0.4 * g.h, 3.3),
    ]
}

fn assert_same(what: &str, g: &MarchGrid, s: &[f32]) {
    let old_s = reference_order(g, s);
    for src in sources(g) {
        let want = march_old::march(g, &old_s, src.0, src.1, src.2).unwrap();
        let got = solved(g, s, src);
        assert_eq!(got.len(), want.len());
        for (n, (a, b)) in got.iter().zip(&want).enumerate() {
            assert_eq!(
                a.to_bits(),
                b.to_bits(),
                "{what} source {src:?} node {n}: {a} vs {b}"
            );
        }
    }
}

#[test]
fn march_matches_the_reference_bit_for_bit() {
    for (nx, ny, nz, h) in [(23, 19, 14, 1.0), (31, 27, 22, 0.75), (9, 40, 6, 2.0)] {
        let (g, s) = medium(nx, ny, nz, h);
        assert_same(&format!("{nx}×{ny}×{nz}"), &g, &s);
    }
    assert_same("two nodes per axis", &medium(2, 2, 2, 1.0).0, &[0.2; 8]);
}

/// Uniform and layered media, where nodes on opposite sides of the source
/// share an arrival time and it does not matter which is accepted first, and
/// one whose contrasts spread the front over very different times. This does
/// not cover every exact tie: the reference breaks one by its heap's layout,
/// the library by node index, and where the order matters the times differ.
#[test]
fn march_matches_the_reference_on_symmetry_and_contrasts() {
    let (g, noisy) = medium(25, 25, 18, 1.0);
    let by_level = |v: &dyn Fn(usize) -> f64| -> Vec<f32> {
        (0..g.size())
            .map(|n| (1.0 / v(n % g.z.len())) as f32)
            .collect()
    };
    assert_same("uniform", &g, &by_level(&|_| 6.0));
    assert_same("layers", &g, &by_level(&|k| 4.0 + (k / 5) as f64));
    let contrasts: Vec<f32> = (noisy.iter().enumerate())
        .map(|(n, s)| if (n / 7) % 5 == 0 { s * 300.0 } else { *s })
        .collect();
    assert_same("contrasts", &g, &contrasts);
}

/// Captured from the solver before the node-array merge (commit 6aa399c).
#[test]
fn march_heterogeneous_checksum() {
    let (g, s) = medium(61, 61, 40, 1.0);
    let fields: Vec<Vec<f32>> = sources(&g)
        .into_iter()
        .map(|src| solved(&g, &s, src))
        .collect();
    assert!(fields.iter().flatten().all(|t| t.is_finite() && *t >= 0.0));
    assert_eq!(fnv1a(&fields), MARCH_61X61X40_FNV);
}

const MARCH_61X61X40_FNV: u64 = 0xa305_2682_ebeb_2881;

/// `cargo test --release -p qn-velocity --test march_bitwise -- --ignored --nocapture`;
/// `QN_MARCH_GRID=387,387,64` times another grid (that one is the default
/// domain's horizontal size).
#[test]
#[ignore = "timing, not a check"]
fn time_march_against_the_reference() {
    use std::time::Instant;
    let dims: Vec<usize> = std::env::var("QN_MARCH_GRID")
        .unwrap_or_else(|_| "161,161,48".into())
        .split(',')
        .map(|v| v.trim().parse().unwrap())
        .collect();
    let (g, s) = medium(dims[0], dims[1], dims[2], 1.0);
    let old_s = reference_order(&g, &s);
    let rounds = if g.size() > 4_000_000 { 3 } else { 15 };
    let n = g.size() as f64;
    let src = (0.3, -0.2, 2.0);
    let time = |f: &dyn Fn() -> Vec<f32>| {
        let t = Instant::now();
        std::hint::black_box(f());
        t.elapsed().as_secs_f64()
    };
    // Interleaved rounds, best of each: the machine's load drifts.
    let (mut old, mut new) = (f64::INFINITY, f64::INFINITY);
    for _ in 0..rounds {
        old = old.min(time(&|| {
            march_old::march(&g, &old_s, src.0, src.1, src.2).unwrap()
        }));
        new = new.min(time(&|| march(&g, &s, src.0, src.1, src.2).unwrap()));
    }
    eprintln!(
        "march {}×{}×{}: reference {:.3} s ({:.0} ns/node), library {:.3} s ({:.0} ns/node)",
        g.nx,
        g.ny,
        g.z.len(),
        old,
        old * 1e9 / n,
        new,
        new * 1e9 / n
    );
}
