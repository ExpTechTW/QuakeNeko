//! Samples packed without loss: digitiser counts are whole numbers of few
//! bits, and take a quarter to a third of their size as `f32`.

use std::ops::Range;

/// Samples in a block. Every block has its own offset and width, so a range
/// is unpacked without the samples before it.
const BLOCK: usize = 128;
/// A block's samples are dealt out to this many streams of bits, one after
/// the other, so that this many are unpacked at once.
const LANES: usize = 4;
/// `f32` holds every whole number up to here.
const MAX_COUNT: f32 = 16_777_216.0;

/// The next 32 bits of every stream.
type Words = [u32; LANES];

#[derive(Clone, Copy, Debug)]
struct Block {
    /// The smallest sample of the block; the others are stored as what they
    /// are above it.
    least: i32,
    /// Bits a sample takes, 0 to 26: a stream has 32 samples, so this is
    /// also how many words it takes.
    width: u32,
    /// Its first word.
    at: u32,
}

/// A run of whole numbers, 128 to a block: each block is its smallest value
/// and what every sample is above it, in as many bits as the block needs.
#[derive(Clone, Debug)]
pub struct Packed {
    len: usize,
    blocks: Box<[Block]>,
    words: Box<[Words]>,
}

impl Packed {
    /// `samples` packed, or `None` when they are not all counts: a value
    /// with a fraction, NaN, −0, or beyond ±2²⁴; or when packing saves no
    /// more than a quarter.
    pub fn new(samples: &[f32]) -> Option<Packed> {
        let mut blocks = Vec::with_capacity(samples.len().div_ceil(BLOCK));
        let mut size = 0;
        for block in samples.chunks(BLOCK) {
            let mut whole = true;
            let (mut least, mut most) = (i32::MAX, i32::MIN);
            for &v in block {
                let count = v as i32;
                whole &= v.abs() <= MAX_COUNT && (count as f32).to_bits() == v.to_bits();
                least = least.min(count);
                most = most.max(count);
            }
            if !whole {
                return None;
            }
            let width = u32::BITS - most.abs_diff(least).leading_zeros();
            blocks.push(Block {
                least,
                width,
                at: u32::try_from(size).ok()?,
            });
            size += width as usize;
        }
        let held = size * size_of::<Words>() + size_of_val(&blocks[..]);
        if held * 4 >= size_of_val(samples) * 3 {
            return None;
        }
        let mut words = vec![[0; LANES]; size].into_boxed_slice();
        for (block, samples) in blocks.iter().zip(samples.chunks(BLOCK)) {
            let words = &mut words[block.at as usize..];
            for (i, &v) in samples.iter().enumerate() {
                let above = (v as i32).abs_diff(block.least);
                let bit = i / LANES * block.width as usize;
                let (word, shift, lane) = (bit / 32, bit as u32 % 32, i % LANES);
                if above != 0 {
                    words[word][lane] |= above << shift;
                }
                if above.leading_zeros() < shift {
                    words[word + 1][lane] |= above >> (32 - shift);
                }
            }
        }
        Some(Packed {
            len: samples.len(),
            blocks: blocks.into(),
            words,
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Memory it takes, in bytes.
    pub fn bytes(&self) -> usize {
        size_of_val(&self.blocks[..]) + size_of_val(&self.words[..])
    }

    /// The samples of block `index`; the last one's are followed by others.
    fn unpack(&self, index: usize) -> [f32; BLOCK] {
        let Block { least, width, at } = self.blocks[index];
        let mut out = [least as f32; BLOCK];
        if width == 0 {
            return out;
        }
        let words = &self.words[at as usize..][..width as usize];
        let mask = (1 << width) - 1;
        for (row, out) in out.as_chunks_mut::<LANES>().0.iter_mut().enumerate() {
            let bit = row * width as usize;
            let (word, shift) = (bit / 32, bit as u32 % 32);
            let low = words[word];
            let high = if shift + width > 32 {
                words[word + 1]
            } else {
                [0; LANES]
            };
            for lane in 0..LANES {
                // Two shifts: by 32 at once is none.
                let above = (low[lane] >> shift) | (high[lane] << 1 << (31 - shift));
                out[lane] = (least + (above & mask) as i32) as f32;
            }
        }
        out
    }

    /// Calls `each` with the samples of `range`, a piece at a time.
    pub fn pieces(&self, range: Range<usize>, mut each: impl FnMut(&[f32])) {
        assert!(range.start <= range.end && range.end <= self.len);
        let mut from = range.start;
        while from < range.end {
            let (index, first) = (from / BLOCK, from % BLOCK);
            let n = (BLOCK - first).min(range.end - from);
            each(&self.unpack(index)[first..first + n]);
            from += n;
        }
    }

    /// The samples of `range`, added to `out`.
    pub fn read(&self, range: Range<usize>, out: &mut Vec<f32>) {
        out.reserve(range.len());
        self.pieces(range, |piece| out.extend_from_slice(piece));
    }

    /// One sample.
    pub fn get(&self, index: usize) -> f32 {
        let mut out = 0.0;
        self.pieces(index..index + 1, |piece| out = piece[0]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random, the same in every run.
    fn noise(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn all(packed: &Packed) -> Vec<f32> {
        let mut out = Vec::new();
        packed.read(0..packed.len(), &mut out);
        out
    }

    #[test]
    fn counts_come_back_as_they_were() {
        let mut seed = 7;
        for (n, spread, offset) in [
            (1000, 1, 0),
            (1000, 200, -40_000),
            (128, 70_000, 12),
            (129, 3, 16_777_000),
            (5000, 4_000_000, -2_000_000),
        ] {
            let samples: Vec<f32> = (0..n)
                .map(|_| (offset + (noise(&mut seed) % spread) as i64) as f32)
                .collect();
            let packed = Packed::new(&samples).unwrap();
            assert_eq!(packed.len(), n);
            assert_eq!(all(&packed), samples);
            for _ in 0..50 {
                let a = noise(&mut seed) as usize % n;
                let b = a + noise(&mut seed) as usize % (n - a + 1);
                let mut part = vec![9.0];
                packed.read(a..b, &mut part);
                assert_eq!(part[0], 9.0);
                assert_eq!(part[1..], samples[a..b]);
                assert_eq!(packed.get(a), samples[a]);
            }
        }
    }

    #[test]
    fn a_flat_line_takes_no_bits() {
        let packed = Packed::new(&[-5.0; 12_800]).unwrap();
        assert_eq!(packed.bytes(), 100 * size_of::<Block>());
        assert_eq!(all(&packed), vec![-5.0; 12_800]);
    }

    /// The largest step a block can hold: from −2²⁴ to 2²⁴, 26 bits.
    #[test]
    fn the_whole_range_of_counts_fits() {
        let mut samples = vec![0.0f32; 1280];
        samples[3] = -MAX_COUNT;
        samples[4] = MAX_COUNT;
        samples[7] = MAX_COUNT - 1.0;
        assert_eq!(all(&Packed::new(&samples).unwrap()), samples);
    }

    #[test]
    fn what_are_not_counts_is_left_alone() {
        let counts = vec![1.0f32; 1000];
        for odd in [0.5, f32::NAN, f32::INFINITY, -0.0, 16_777_218.0, -3e9] {
            let mut samples = counts.clone();
            samples[700] = odd;
            assert!(Packed::new(&samples).is_none(), "{odd}");
        }
        assert!(Packed::new(&counts).is_some());
        // Too little to be worth it, or nothing to save.
        assert!(Packed::new(&[]).is_none());
        assert!(Packed::new(&counts[..4]).is_none());
        let mut seed = 3;
        let wide: Vec<f32> = (0..1000)
            .map(|_| (noise(&mut seed) % 33_554_433) as f32 - MAX_COUNT)
            .collect();
        assert!(Packed::new(&wide).is_none());
    }
}
