//! Steim-1 and Steim-2 compression (SEED manual appendix B).
//!
//! Data is a sequence of 64-byte frames of sixteen 32-bit words. Word 0 of
//! each frame holds sixteen 2-bit control nibbles (most significant first;
//! nibble 0 describes word 0 itself). In the first frame word 1 is the
//! forward integration constant X0 (the first sample) and word 2 the reverse
//! integration constant Xn (the last sample). The remaining words carry
//! first differences; the first difference relates the first sample to the
//! previous record and is not needed to decode this one.

use crate::{DecodeWarning, MseedError};

/// Bytes per Steim frame.
pub const FRAME_LEN: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    One,
    Two,
}

/// Sign-extends the low `bits` bits of `v`.
fn ext(v: u32, bits: u32) -> i32 {
    ((v << (32 - bits)) as i32) >> (32 - bits)
}

/// Decodes Steim-1 frames into `count` samples.
///
/// Returns the samples and any [`DecodeWarning`]s (integration-constant
/// mismatch, fewer differences than `count`).
pub fn decode_steim1(
    data: &[u8],
    count: usize,
    big_endian: bool,
) -> Result<(Vec<i32>, Vec<DecodeWarning>), MseedError> {
    decode(data, count, big_endian, Level::One)
}

/// Decodes Steim-2 frames into `count` samples. See [`decode_steim1`].
pub fn decode_steim2(
    data: &[u8],
    count: usize,
    big_endian: bool,
) -> Result<(Vec<i32>, Vec<DecodeWarning>), MseedError> {
    decode(data, count, big_endian, Level::Two)
}

/// The `N` signed fields of `bits` bits each that end at `v`'s lowest bit,
/// highest first.
fn fields<const N: usize>(v: u32, bits: u32) -> [i32; N] {
    std::array::from_fn(|i| ext(v >> (bits * (N - 1 - i) as u32), bits))
}

/// The samples decoded so far, integrated from their differences.
struct Series {
    out: Vec<i32>,
    x0: i32,
    last: i32,
}

impl Series {
    fn push<const N: usize>(&mut self, diffs: [i32; N]) {
        // The first difference leads to X0 from the previous record.
        if self.out.is_empty() {
            self.last = self.x0.wrapping_sub(diffs[0]);
        }
        self.out.extend_from_slice(&diffs.map(|d| {
            self.last = self.last.wrapping_add(d);
            self.last
        }));
    }
}

fn decode(
    data: &[u8],
    count: usize,
    big: bool,
    level: Level,
) -> Result<(Vec<i32>, Vec<DecodeWarning>), MseedError> {
    if count == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let frames = data.as_chunks::<FRAME_LEN>().0;
    let Some(first) = frames.first() else {
        return Err(MseedError::Steim(format!(
            "{} data bytes hold no 64-byte frame",
            data.len()
        )));
    };
    let word = |b: [u8; 4]| {
        if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        }
    };
    // Like libmseed: 8-bit differences are taken in memory order and 16-bit
    // ones as two halfwords in memory order, whatever the data byte order;
    // only larger units are swapped as whole words.
    let half = |b: [u8; 2]| {
        i32::from(if big {
            i16::from_be_bytes(b)
        } else {
            i16::from_le_bytes(b)
        })
    };
    let head = first.as_chunks::<4>().0;
    let xn = word(head[2]) as i32;
    // At most `count` samples are wanted (any beyond are padding); the last
    // word may hold up to six more.
    let mut series = Series {
        out: Vec::with_capacity(count.min(frames.len() * 15 * 7) + 6),
        x0: word(head[1]) as i32,
        last: 0,
    };
    'frames: for (f, frame) in frames.iter().enumerate() {
        let words = frame.as_chunks::<4>().0;
        let ctrl = word(words[0]);
        let skip = if f == 0 { 3 } else { 1 };
        for (w, &b) in words.iter().enumerate().skip(skip) {
            if series.out.len() >= count {
                break 'frames;
            }
            let nib = (ctrl >> (30 - 2 * w)) & 3;
            let v = word(b);
            match (level, nib) {
                (_, 0) => {}
                (_, 1) => series.push(b.map(|x| i32::from(x as i8))),
                (Level::One, 2) => series.push([half([b[0], b[1]]), half([b[2], b[3]])]),
                (Level::One, _) => series.push([v as i32]),
                (Level::Two, 2) => match v >> 30 {
                    1 => series.push(fields::<1>(v, 30)),
                    2 => series.push(fields::<2>(v, 15)),
                    3 => series.push(fields::<3>(v, 10)),
                    _ => {
                        return Err(MseedError::Steim(format!(
                            "invalid Steim-2 dnib 0 for nibble 2 (frame {f}, word {w})"
                        )));
                    }
                },
                (Level::Two, _) => match v >> 30 {
                    0 => series.push(fields::<5>(v, 6)),
                    1 => series.push(fields::<6>(v, 5)),
                    2 => series.push(fields::<7>(v, 4)),
                    _ => {
                        return Err(MseedError::Steim(format!(
                            "invalid Steim-2 dnib 3 for nibble 3 (frame {f}, word {w})"
                        )));
                    }
                },
            }
        }
    }
    let mut out = series.out;
    out.truncate(count);
    let Some(&last) = out.last() else {
        return Err(MseedError::Steim(
            "no differences in Steim frames".to_string(),
        ));
    };
    let mut warnings = Vec::new();
    if out.len() < count {
        warnings.push(DecodeWarning::SampleCountMismatch {
            header: count,
            decoded: out.len(),
        });
    } else if last != xn {
        warnings.push(DecodeWarning::IntegrationConstantMismatch {
            expected: xn,
            actual: last,
        });
    }
    Ok((out, warnings))
}

/// Encodes samples as big-endian Steim-1 frames, filling at most `frames`
/// frames. `prev` is the sample preceding `samples[0]` (pass `samples[0]`
/// for a fresh series). Returns the used frames (a multiple of 64 bytes)
/// and how many samples they hold. Steim-1 can represent any `i32` series.
pub fn encode_steim1(
    samples: &[i32],
    prev: i32,
    frames: usize,
) -> Result<(Vec<u8>, usize), MseedError> {
    encode(samples, prev, frames, Level::One)
}

/// Encodes samples as big-endian Steim-2 frames; see [`encode_steim1`].
/// Fails with [`MseedError::Encode`] if a difference between consecutive
/// samples does not fit in 30 bits.
pub fn encode_steim2(
    samples: &[i32],
    prev: i32,
    frames: usize,
) -> Result<(Vec<u8>, usize), MseedError> {
    encode(samples, prev, frames, Level::Two)
}

fn fits(d: i32, bits: u32) -> bool {
    let lim = 1i64 << (bits - 1);
    (-lim..lim).contains(&(d as i64))
}

/// Packs the differences starting at `d[0]` into one word:
/// `(nibble, word, differences used)`.
fn pack_word(d: &[i32], level: Level) -> Result<(u32, u32, usize), MseedError> {
    let all = |n: usize, bits: u32| d.len() >= n && d[..n].iter().all(|&x| fits(x, bits));
    let pack = |n: usize, bits: u32| {
        let mask = if bits == 32 {
            u32::MAX
        } else {
            (1u32 << bits) - 1
        };
        d[..n]
            .iter()
            .fold(0u32, |acc, &x| (acc << bits) | (x as u32 & mask))
    };
    Ok(match level {
        Level::One => {
            if all(4, 8) {
                (1, pack(4, 8), 4)
            } else if all(2, 16) {
                (2, pack(2, 16), 2)
            } else {
                (3, d[0] as u32, 1)
            }
        }
        Level::Two => {
            if all(7, 4) {
                (3, 2 << 30 | pack(7, 4), 7)
            } else if all(6, 5) {
                (3, 1 << 30 | pack(6, 5), 6)
            } else if all(5, 6) {
                (3, pack(5, 6), 5)
            } else if all(4, 8) {
                (1, pack(4, 8), 4)
            } else if all(3, 10) {
                (2, 3 << 30 | pack(3, 10), 3)
            } else if all(2, 15) {
                (2, 2 << 30 | pack(2, 15), 2)
            } else if all(1, 30) {
                (2, 1 << 30 | pack(1, 30), 1)
            } else {
                return Err(MseedError::Encode(format!(
                    "difference {} does not fit in Steim-2's 30 bits",
                    d.first().copied().unwrap_or(0)
                )));
            }
        }
    })
}

fn encode(
    samples: &[i32],
    prev: i32,
    frames: usize,
    level: Level,
) -> Result<(Vec<u8>, usize), MseedError> {
    if samples.is_empty() || frames == 0 {
        return Ok((Vec::new(), 0));
    }
    // First differences. The first one is informational only; keep it
    // representable so Steim-2 never fails on a jump from the previous record.
    let mut diffs = Vec::with_capacity(samples.len());
    let mut d0 = samples[0].wrapping_sub(prev);
    if level == Level::Two && !fits(d0, 30) {
        d0 = 0;
    }
    diffs.push(d0);
    diffs.extend(samples.windows(2).map(|w| w[1].wrapping_sub(w[0])));

    let mut out = Vec::with_capacity(frames * FRAME_LEN);
    let mut used = 0usize;
    for f in 0..frames {
        if used >= samples.len() {
            break;
        }
        let mut words = [0u32; 16];
        let first = if f == 0 { 3 } else { 1 };
        for w in first..16 {
            if used >= samples.len() {
                break;
            }
            let (nib, word, n) = pack_word(&diffs[used..], level)?;
            words[0] |= nib << (30 - 2 * w);
            words[w] = word;
            used += n;
        }
        if f == 0 {
            words[1] = samples[0] as u32;
        }
        for w in words {
            out.extend_from_slice(&w.to_be_bytes());
        }
    }
    let xn = samples[used - 1] as u32;
    out[8..12].copy_from_slice(&xn.to_be_bytes());
    Ok((out, used))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(words: [u32; 16]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    #[test]
    fn steim1_handcrafted_frame() {
        // ctrl: w3 = 1 (4×8), w4 = 2 (2×16), w5 = 3 (1×32)
        let ctrl = 1 << (30 - 6) | 2 << (30 - 8) | 3 << (30 - 10);
        let mut w = [0u32; 16];
        w[0] = ctrl;
        w[1] = 10; // X0
        w[2] = 10 + 1 - 2 + 3 + 1000 - 1000 + 70000; // Xn
        w[3] = u32::from_be_bytes([0, 1, (-2i8) as u8, 3]); // d0 ignored
        w[4] = (1000u32 << 16) | ((-1000i16) as u16 as u32);
        w[5] = 70000;
        let (s, warn) = decode_steim1(&frame(w), 7, true).unwrap();
        assert_eq!(s, vec![10, 11, 9, 12, 1012, 12, 70012]);
        assert!(warn.is_empty());
    }

    #[test]
    fn steim2_all_word_kinds() {
        // Differences (d0 = 0) designed to use every Steim-2 packing.
        let mut x = vec![0i32];
        let diffs: Vec<i32> = [
            vec![-8, 7, -8, 7, 1, 2, 3],     // 7×4
            vec![-16, 15, 0, 1, 2, 3],       // 6×5
            vec![-32, 31, 5, 4, 3],          // 5×6
            vec![-128, 127, 100, -100],      // 4×8
            vec![-512, 511, 300],            // 3×10
            vec![-16384, 16383],             // 2×15
            vec![-(1 << 29), (1 << 29) - 1], // 1×30 each
        ]
        .concat();
        for d in &diffs {
            x.push(x.last().unwrap() + d);
        }
        let (bytes, used) = encode_steim2(&x, x[0], 1).unwrap();
        assert_eq!(used, x.len());
        assert_eq!(bytes.len(), 64);
        let (y, warn) = decode_steim2(&bytes, x.len(), true).unwrap();
        assert_eq!(y, x);
        assert!(warn.is_empty());
        // Every nibble/dnib combination appears.
        let words: Vec<u32> = bytes
            .chunks(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let mut kinds: Vec<(u32, u32)> = (3..16)
            .map(|w| ((words[0] >> (30 - 2 * w)) & 3, words[w] >> 30))
            .filter(|(n, _)| *n != 0)
            .map(|(n, d)| if n == 1 { (1, 0) } else { (n, d) })
            .collect();
        kinds.sort();
        kinds.dedup();
        assert_eq!(
            kinds,
            vec![(1, 0), (2, 1), (2, 2), (2, 3), (3, 0), (3, 1), (3, 2)]
        );
    }

    #[test]
    fn integration_constant_mismatch_is_a_warning() {
        let x: Vec<i32> = (0..50).map(|i| i * 3 - 20).collect();
        let (mut bytes, _) = encode_steim1(&x, x[0], 2).unwrap();
        bytes[8..12].copy_from_slice(&999i32.to_be_bytes());
        let (y, warn) = decode_steim1(&bytes, x.len(), true).unwrap();
        assert_eq!(y, x);
        assert_eq!(
            warn,
            vec![DecodeWarning::IntegrationConstantMismatch {
                expected: 999,
                actual: x[49]
            }]
        );
    }

    #[test]
    fn short_data_warns_sample_count() {
        let x: Vec<i32> = (0..20).collect();
        let (bytes, _) = encode_steim2(&x, 0, 1).unwrap();
        let (y, warn) = decode_steim2(&bytes, 30, true).unwrap();
        assert_eq!(y, x);
        assert_eq!(
            warn,
            vec![DecodeWarning::SampleCountMismatch {
                header: 30,
                decoded: 20
            }]
        );
    }

    /// Converts big-endian Steim frames to libmseed's little-endian layout:
    /// whole words swapped, except 8-bit groups (kept) and Steim-1 16-bit
    /// groups (each halfword swapped in place).
    fn to_little_endian(be: &[u8], steim1: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for fr in be.chunks(64) {
            let ctrl = u32::from_be_bytes([fr[0], fr[1], fr[2], fr[3]]);
            for (w, c) in fr.chunks(4).enumerate() {
                let nib = if w == 0 {
                    0
                } else {
                    (ctrl >> (30 - 2 * w)) & 3
                };
                match nib {
                    1 => out.extend_from_slice(c),
                    2 if steim1 => out.extend_from_slice(&[c[1], c[0], c[3], c[2]]),
                    _ => out.extend_from_slice(&[c[3], c[2], c[1], c[0]]),
                }
            }
        }
        out
    }

    #[test]
    fn little_endian_frames_follow_libmseed() {
        let x: Vec<i32> = vec![
            5, 6, 8, 11, 15, -100, 70000, 70001, 70003, 69000, 69500, 69400,
        ];
        let (be, _) = encode_steim1(&x, 5, 1).unwrap();
        let le = to_little_endian(&be, true);
        assert_eq!(
            decode_steim1(&le, x.len(), false).unwrap(),
            (x.clone(), vec![])
        );
        let (be, _) = encode_steim2(&x, 5, 1).unwrap();
        let le = to_little_endian(&be, false);
        assert_eq!(decode_steim2(&le, x.len(), false).unwrap(), (x, vec![]));
    }

    #[test]
    fn errors_and_edge_cases() {
        assert_eq!(decode_steim1(&[], 0, true).unwrap().0, Vec::<i32>::new());
        assert!(matches!(
            decode_steim1(&[0; 63], 1, true),
            Err(MseedError::Steim(_))
        ));
        // All-zero frame: no differences.
        assert!(matches!(
            decode_steim2(&[0; 64], 5, true),
            Err(MseedError::Steim(_))
        ));
        // Steim-2 nibble 2 with dnib 0 and nibble 3 with dnib 3 are invalid.
        let mut w = [0u32; 16];
        w[0] = 2 << (30 - 6);
        assert!(matches!(
            decode_steim2(&frame(w), 3, true),
            Err(MseedError::Steim(_))
        ));
        w[0] = 3 << (30 - 6);
        w[3] = 3 << 30;
        assert!(matches!(
            decode_steim2(&frame(w), 3, true),
            Err(MseedError::Steim(_))
        ));
        // Encoder edge cases.
        assert_eq!(encode_steim2(&[], 0, 4).unwrap(), (vec![], 0));
        assert_eq!(encode_steim2(&[1, 2], 0, 0).unwrap(), (vec![], 0));
        let err = encode_steim2(&[0, 1 << 29], 0, 1).unwrap_err();
        assert!(matches!(err, MseedError::Encode(_)));
        // A huge jump from `prev` is tolerated (first difference is informational).
        let (b, n) = encode_steim2(&[i32::MAX - 5, i32::MAX - 4], i32::MIN, 1).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            decode_steim2(&b, 2, true).unwrap().0,
            vec![i32::MAX - 5, i32::MAX - 4]
        );
    }

    #[test]
    fn steim1_extremes_and_frame_limits() {
        let x = vec![i32::MIN, i32::MAX, 0, -1, i32::MAX, i32::MIN];
        let (b, n) = encode_steim1(&x, 0, 1).unwrap();
        assert_eq!(n, x.len());
        assert_eq!(decode_steim1(&b, n, true).unwrap(), (x, vec![]));
        // Frame capacity: 13 + 15 words; 32-bit differences use one word each.
        let big: Vec<i32> = (0..100)
            .map(|i| if i % 2 == 0 { 0 } else { 1 << 20 })
            .collect();
        let (b, n) = encode_steim1(&big, 0, 2).unwrap();
        assert_eq!(b.len(), 128);
        assert_eq!(n, 13 + 15);
        assert_eq!(decode_steim1(&b, n, true).unwrap().0, big[..n].to_vec());
    }

    /// The decoder written step by step: all differences first, then their
    /// integration.
    fn decode_in_two_passes(
        data: &[u8],
        count: usize,
        big: bool,
        level: Level,
    ) -> Result<(Vec<i32>, Vec<DecodeWarning>), String> {
        if count == 0 {
            return Ok((vec![], vec![]));
        }
        let frames = data.len() / FRAME_LEN;
        if frames == 0 {
            return Err(format!("{} data bytes hold no 64-byte frame", data.len()));
        }
        let bytes = |f: usize, w: usize| -> [u8; 4] {
            let at = f * FRAME_LEN + w * 4;
            data[at..at + 4].try_into().unwrap()
        };
        let word = |f: usize, w: usize| match big {
            true => u32::from_be_bytes(bytes(f, w)),
            false => u32::from_le_bytes(bytes(f, w)),
        };
        let mut diffs: Vec<i32> = Vec::new();
        'frames: for f in 0..frames {
            for w in 1..16 {
                if diffs.len() >= count {
                    break 'frames;
                }
                if f == 0 && w <= 2 {
                    continue;
                }
                let v = word(f, w);
                let b = bytes(f, w);
                let half = |i: usize| match big {
                    true => i16::from_be_bytes([b[i], b[i + 1]]) as i32,
                    false => i16::from_le_bytes([b[i], b[i + 1]]) as i32,
                };
                let (bits, n) = match (level, (word(f, 0) >> (30 - 2 * w)) & 3, v >> 30) {
                    (_, 0, _) => continue,
                    (_, 1, _) => {
                        diffs.extend(b.map(|x| x as i8 as i32));
                        continue;
                    }
                    (Level::One, 2, _) => {
                        diffs.extend([half(0), half(2)]);
                        continue;
                    }
                    (Level::One, _, _) => {
                        diffs.push(v as i32);
                        continue;
                    }
                    (Level::Two, 2, 1) => (30, 1),
                    (Level::Two, 2, 2) => (15, 2),
                    (Level::Two, 2, 3) => (10, 3),
                    (Level::Two, 3, 0) => (6, 5),
                    (Level::Two, 3, 1) => (5, 6),
                    (Level::Two, 3, 2) => (4, 7),
                    (Level::Two, nib, dnib) => {
                        return Err(format!(
                            "invalid Steim-2 dnib {dnib} for nibble {nib} (frame {f}, word {w})"
                        ));
                    }
                };
                diffs.extend((0..n).rev().map(|i| ext(v >> (i * bits), bits)));
            }
        }
        if diffs.is_empty() {
            return Err("no differences in Steim frames".to_string());
        }
        diffs.truncate(count);
        let mut out = vec![word(0, 1) as i32];
        for d in &diffs[1..] {
            out.push(out[out.len() - 1].wrapping_add(*d));
        }
        let (expected, actual) = (word(0, 2) as i32, out[out.len() - 1]);
        let warnings = if out.len() < count {
            vec![DecodeWarning::SampleCountMismatch {
                header: count,
                decoded: out.len(),
            }]
        } else if actual != expected {
            vec![DecodeWarning::IntegrationConstantMismatch { expected, actual }]
        } else {
            vec![]
        };
        Ok((out, warnings))
    }

    #[test]
    fn random_frames_decode_as_in_two_passes() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let (mut decoded, mut failed, mut short) = (0, 0, 0);
        for case in 0..20_000 {
            let len = next() as usize % (5 * FRAME_LEN);
            let mut data: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let big = next() % 2 == 0;
            // Mostly valid Steim-2 words, some empty ones, now and then
            // whatever the random bytes say.
            for frame in data.as_chunks_mut::<FRAME_LEN>().0 {
                let mut ctrl = 0u32;
                for w in 1..16 {
                    let (nib, dnib) = match next() % 40 {
                        0 => (next() as u32 % 4, next() as u32 % 4),
                        1..8 => (0, 0),
                        8..16 => (1, next() as u32 % 4),
                        16..28 => (2, 1 + next() as u32 % 3),
                        _ => (3, next() as u32 % 3),
                    };
                    ctrl |= nib << (30 - 2 * w);
                    let top = if big { 4 * w } else { 4 * w + 3 };
                    frame[top] = (frame[top] & 0x3f) | (dnib as u8) << 6;
                }
                let c = if big {
                    ctrl.to_be_bytes()
                } else {
                    ctrl.to_le_bytes()
                };
                frame[..4].copy_from_slice(&c);
            }
            let count = match next() % 8 {
                0 => next() as usize % 4,
                1 => 600,
                _ => next() as usize % 200,
            };
            for level in [Level::One, Level::Two] {
                // The closing constant that belongs to the data, half the time.
                if case % 2 == 0
                    && let Ok((s, _)) = decode_in_two_passes(&data, count, big, level)
                    && let Some(xn) = s.last()
                {
                    let c = if big {
                        xn.to_be_bytes()
                    } else {
                        xn.to_le_bytes()
                    };
                    data[8..12].copy_from_slice(&c);
                }
                let got = decode(&data, count, big, level).map_err(|e| match e {
                    MseedError::Steim(m) => m,
                    other => panic!("{other}"),
                });
                match &got {
                    Err(_) => failed += 1,
                    Ok((s, _)) if s.len() < count => short += 1,
                    Ok(_) => decoded += 1,
                }
                let want = decode_in_two_passes(&data, count, big, level);
                assert_eq!(got, want, "case {case}, count {count}, {len} bytes");
            }
        }
        assert!(decoded > 5000 && failed > 5000 && short > 1000);
    }
}
