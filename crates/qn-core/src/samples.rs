//! The samples of a [`crate::Trace`]: copies share one buffer, plain or
//! packed.

use std::borrow::Cow;
use std::ops::{Deref, DerefMut, Range};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Packed;

/// A trace's samples, read as `&[f32]`: a range of a buffer that its clones
/// and long slices share, so handing a day of waveforms to a job copies no
/// samples. Writing to samples someone else holds too copies them first;
/// what the others read never changes.
///
/// [`Self::pack`] makes the buffer a [`Packed`] one, for waveforms that are
/// kept and seldom read as a whole. Reading packed samples as a slice
/// unpacks all of them and keeps that until these `Samples` are dropped; a
/// clone does not have it. So a job works on clones, one channel at a time,
/// and whoever keeps the samples reads with [`Self::read`] and
/// [`Self::at`], which keep nothing.
pub struct Samples {
    store: Store,
    /// The range of the buffer these samples are; within it.
    from: usize,
    to: usize,
    /// The packed samples of the range as a slice, once read as one.
    open: OnceLock<Box<[f32]>>,
}

#[derive(Clone)]
enum Store {
    Plain(Arc<Vec<f32>>),
    Packed(Arc<Packed>),
}

impl Store {
    fn len(&self) -> usize {
        match self {
            Store::Plain(buf) => buf.len(),
            Store::Packed(packed) => packed.len(),
        }
    }
}

impl Default for Samples {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl Clone for Samples {
    fn clone(&self) -> Self {
        Samples {
            store: self.store.clone(),
            from: self.from,
            to: self.to,
            open: OnceLock::new(),
        }
    }
}

impl Samples {
    /// How many samples there are. (Of the slice, it would unpack them.)
    pub fn len(&self) -> usize {
        self.to - self.from
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `range` of these samples in the buffer.
    fn within(&self, range: Range<usize>) -> Range<usize> {
        assert!(
            range.start <= range.end && range.end <= self.len(),
            "samples {range:?} out of range of {}",
            self.len()
        );
        self.from + range.start..self.from + range.end
    }

    /// The samples of `range`: unpacked for the caller when they are packed.
    pub fn read(&self, range: Range<usize>) -> Cow<'_, [f32]> {
        let within = self.within(range);
        match &self.store {
            Store::Plain(buf) => Cow::Borrowed(&buf[within]),
            Store::Packed(packed) => {
                let mut out = Vec::new();
                packed.read(within, &mut out);
                Cow::Owned(out)
            }
        }
    }

    /// Calls `each` with the samples of `range`, in one piece or, packed, in
    /// several.
    pub fn pieces(&self, range: Range<usize>, mut each: impl FnMut(&[f32])) {
        let within = self.within(range);
        match &self.store {
            Store::Plain(buf) => each(&buf[within]),
            Store::Packed(packed) => packed.pieces(within, each),
        }
    }

    /// Sample `index`.
    pub fn at(&self, index: usize) -> f32 {
        let within = self.within(index..index + 1).start;
        match &self.store {
            Store::Plain(buf) => buf[within],
            Store::Packed(packed) => packed.get(within),
        }
    }

    /// The samples of `range`: shared when they are at least half of the
    /// buffer, else copied, so a short piece neither keeps a long buffer in
    /// memory nor makes the next append to it copy it.
    pub fn slice(&self, range: Range<usize>) -> Samples {
        let within = self.within(range.clone());
        if within.len() * 2 < self.store.len() {
            return self.read(range).into_owned().into();
        }
        Samples {
            store: self.store.clone(),
            from: within.start,
            to: within.end,
            open: OnceLock::new(),
        }
    }

    /// Packs the samples when that makes them smaller ([`Packed::new`]), and
    /// drops what was unpacked of them.
    pub fn pack(&mut self) {
        self.open = OnceLock::new();
        if let Store::Plain(buf) = &self.store
            && let Some(packed) = Packed::new(&buf[self.from..self.to])
        {
            (self.from, self.to) = (0, packed.len());
            self.store = Store::Packed(Arc::new(packed));
        }
    }

    pub fn is_packed(&self) -> bool {
        matches!(self.store, Store::Packed(_))
    }

    /// The samples as a vector of their own, `extra` more fitting in it:
    /// the buffer itself when nothing else holds it, else a copy.
    fn own(&mut self, extra: usize) -> &mut Vec<f32> {
        let whole = self.from == 0 && self.to == self.store.len();
        let alone = match &mut self.store {
            Store::Plain(buf) => whole && Arc::get_mut(buf).is_some(),
            Store::Packed(_) => false,
        };
        if !alone {
            let mut copy = Vec::with_capacity(self.len() + extra);
            match &self.store {
                Store::Plain(buf) => copy.extend_from_slice(&buf[self.from..self.to]),
                Store::Packed(packed) => packed.read(self.from..self.to, &mut copy),
            }
            *self = copy.into();
        }
        match &mut self.store {
            Store::Plain(buf) => {
                Arc::get_mut(buf).expect("the buffer was just made this one's own")
            }
            Store::Packed(_) => unreachable!("own samples are plain"),
        }
    }

    /// Runs `edit` on the samples as a vector of their own.
    fn edit<R>(&mut self, extra: usize, edit: impl FnOnce(&mut Vec<f32>) -> R) -> R {
        let vec = self.own(extra);
        let out = edit(vec);
        self.to = vec.len();
        out
    }

    /// Adds `more` at the end.
    pub fn extend_from_slice(&mut self, more: &[f32]) {
        self.edit(more.len(), |v| v.extend_from_slice(more));
    }

    /// Removes the first `n` samples.
    pub fn drop_front(&mut self, n: usize) {
        self.edit(0, |v| {
            v.drain(..n);
        });
    }

    /// Keeps the first `n` samples.
    pub fn truncate(&mut self, n: usize) {
        if n < self.len() {
            self.to = self.from + n;
            self.open = OnceLock::new();
        }
    }

    /// Memory the buffer takes, bytes, and how much of it is room for
    /// samples not there yet. A buffer that several traces share counts in
    /// each.
    pub fn buffer_bytes(&self) -> (usize, usize) {
        let size = std::mem::size_of::<f32>();
        match &self.store {
            Store::Plain(buf) => (buf.capacity() * size, (buf.capacity() - buf.len()) * size),
            Store::Packed(packed) => {
                let open = self.open.get().map_or(0, |open| open.len() * size);
                (packed.bytes() + open, 0)
            }
        }
    }

    /// Gives back the room for samples not there yet, when nothing else
    /// holds the buffer.
    pub fn shrink_to_fit(&mut self) {
        if let Store::Plain(buf) = &mut self.store
            && let Some(buf) = Arc::get_mut(buf)
        {
            buf.shrink_to_fit();
        }
    }
}

impl Deref for Samples {
    type Target = [f32];

    #[inline]
    fn deref(&self) -> &[f32] {
        match &self.store {
            Store::Plain(buf) => &buf[self.from..self.to],
            Store::Packed(_) => self
                .open
                .get_or_init(|| self.read(0..self.len()).into_owned().into()),
        }
    }
}

/// Copies samples that something else holds too.
impl DerefMut for Samples {
    fn deref_mut(&mut self) -> &mut [f32] {
        self.own(0)
    }
}

impl From<Vec<f32>> for Samples {
    fn from(vec: Vec<f32>) -> Self {
        Samples {
            from: 0,
            to: vec.len(),
            store: Store::Plain(Arc::new(vec)),
            open: OnceLock::new(),
        }
    }
}

impl FromIterator<f32> for Samples {
    fn from_iter<I: IntoIterator<Item = f32>>(iter: I) -> Self {
        iter.into_iter().collect::<Vec<f32>>().into()
    }
}

impl Extend<f32> for Samples {
    fn extend<I: IntoIterator<Item = f32>>(&mut self, iter: I) {
        self.edit(0, |v| v.extend(iter));
    }
}

impl<'a> IntoIterator for &'a Samples {
    type Item = &'a f32;
    type IntoIter = std::slice::Iter<'a, f32>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Samples {
    type Item = &'a mut f32;
    type IntoIter = std::slice::IterMut<'a, f32>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl std::fmt::Debug for Samples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl PartialEq for Samples {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: AsRef<[f32]>> PartialEq<T> for Samples {
    fn eq(&self, other: &T) -> bool {
        **self == *other.as_ref()
    }
}

/// As a sequence of numbers, like a vector.
impl Serialize for Samples {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (**self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Samples {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<f32>::deserialize(deserializer).map(Samples::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Samples {
        (0..n).map(|i| i as f32).collect()
    }

    fn shares(a: &Samples, b: &Samples) -> bool {
        match (&a.store, &b.store) {
            (Store::Plain(a), Store::Plain(b)) => Arc::ptr_eq(a, b),
            (Store::Packed(a), Store::Packed(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    #[test]
    fn clones_and_long_slices_share_and_short_ones_do_not() {
        let a = ramp(10);
        assert!(shares(&a, &a.clone()));
        let half = a.slice(5..10);
        assert!(shares(&a, &half));
        assert_eq!(half, vec![5.0, 6.0, 7.0, 8.0, 9.0]);
        let short = a.slice(3..7);
        assert!(!shares(&a, &short));
        assert_eq!(short, vec![3.0, 4.0, 5.0, 6.0]);
        // A slice of a slice counts from the slice, and is measured by the
        // buffer it would keep.
        assert_eq!(half.slice(1..3), vec![6.0, 7.0]);
        assert!(!shares(&a, &half.slice(1..5)));
        assert!(shares(&a, &half.slice(0..5)));
        assert!(a.slice(4..4).is_empty());
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn a_slice_past_its_end_panics_although_the_buffer_goes_on() {
        let _ = ramp(10).slice(0..6).slice(0..7);
    }

    #[test]
    fn writing_to_shared_samples_leaves_the_others_as_they_were() {
        let a = ramp(6);
        type Edit<'a> = &'a dyn Fn(&mut Samples);
        let edits: [(Edit, Vec<f32>); 6] = [
            (&|s| s[0] = 9.0, vec![9.0, 1.0, 2.0, 3.0, 4.0, 5.0]),
            (
                &|s| s.extend_from_slice(&[6.0]),
                vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            ),
            (
                &|s| s.extend([6.0]),
                vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            ),
            (&|s| s.drop_front(4), vec![4.0, 5.0]),
            (&|s| s.truncate(2), vec![0.0, 1.0]),
            (
                &|s| s.iter_mut().for_each(|v| *v += 1.0),
                vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            ),
        ];
        for (i, (edit, want)) in edits.into_iter().enumerate() {
            let mut b = a.clone();
            edit(&mut b);
            assert_eq!(b, want, "edit {i}");
            assert_eq!(a, ramp(6), "edit {i}");
        }
    }

    #[test]
    fn a_slice_is_edited_within_its_own_range() {
        let a = ramp(6);
        let mut b = a.slice(1..5);
        b.truncate(3);
        b.extend_from_slice(&[7.0]);
        assert_eq!(b, vec![1.0, 2.0, 3.0, 7.0]);
        let mut c = a.slice(2..6);
        drop(a);
        // Alone with the buffer now, but only a part of it.
        c.drop_front(1);
        c[0] = 8.0;
        assert_eq!(c, vec![8.0, 4.0, 5.0]);
        c.truncate(9);
        assert_eq!(c.len(), 3);
    }

    #[test]
    fn appending_alone_grows_in_place() {
        let mut a = ramp(1000);
        a.extend_from_slice(&[1.0]);
        let (bytes, room) = a.buffer_bytes();
        assert_eq!(bytes - room, 1001 * 4);
        let at = a.as_ptr();
        for _ in 0..room / 4 {
            a.extend_from_slice(&[2.0]);
        }
        assert_eq!(a.as_ptr(), at, "no copy while there is room");
        a.extend_from_slice(&[3.0]);
        a.shrink_to_fit();
        assert_eq!(a.buffer_bytes(), (a.len() * 4, 0));
    }

    #[test]
    fn json_is_a_plain_array() {
        let a = ramp(5).slice(1..4);
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(json, "[1.0,2.0,3.0]");
        assert_eq!(serde_json::from_str::<Samples>(&json).unwrap(), a);
        assert_eq!(format!("{a:?}"), "[1.0, 2.0, 3.0]");
    }

    fn packed(n: usize) -> Samples {
        let mut a: Samples = (0..n).map(|i| (i % 50) as f32).collect();
        a.pack();
        assert!(a.is_packed());
        a
    }

    #[test]
    fn packed_samples_are_read_a_part_at_a_time_and_stay_packed() {
        let a = packed(1000);
        let small = a.buffer_bytes();
        assert!(small.0 < 1200 && small.1 == 0, "{small:?}");
        assert_eq!(a.len(), 1000);
        assert_eq!(a.at(999), 49.0);
        assert_eq!(a.read(130..133), vec![30.0, 31.0, 32.0]);
        assert!(!a.slice(10..900).is_empty());
        assert_eq!(a.buffer_bytes(), small, "nothing was kept of it");
        // As a slice all of it is, until the samples are packed again.
        assert_eq!(a[130], 30.0);
        assert_eq!(a.buffer_bytes().0, small.0 + 4000);
        assert_eq!(a.clone().buffer_bytes(), small);
        let mut b = a;
        b.pack();
        assert_eq!(b.buffer_bytes(), small);
    }

    #[test]
    fn packed_samples_are_shared_and_edited_like_plain_ones() {
        let plain: Vec<f32> = (0..1000).map(|i| (i % 50) as f32).collect();
        let a = packed(1000);
        assert_eq!(a, plain);
        let long = a.slice(100..900);
        assert!(shares(&a, &a.clone()) && shares(&a, &long));
        assert_eq!(long, &plain[100..900]);
        assert_eq!(long.slice(50..750), &plain[150..850]);
        let short = a.slice(100..200);
        assert!(!short.is_packed());
        assert_eq!(short, &plain[100..200]);

        let mut cut = long.clone();
        assert_eq!(cut[799], plain[899]);
        cut.truncate(300);
        assert_eq!(cut, &plain[100..400]);
        cut.extend_from_slice(&[7.5]);
        assert!(!cut.is_packed());
        assert_eq!(cut[..300], plain[100..400]);
        assert_eq!(cut.at(300), 7.5);
        let mut edited = a.clone();
        edited[0] = 9.0;
        assert_eq!((edited.at(0), a.at(0)), (9.0, 0.0));
        let mut front = a.clone();
        front.drop_front(990);
        assert_eq!(front, &plain[990..]);
        // Not counts: they stay as they are.
        let mut odd: Samples = vec![0.5; 1000].into();
        odd.pack();
        assert!(!odd.is_packed());
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn a_packed_slice_past_its_end_panics() {
        let _ = packed(1000).slice(0..600).read(0..601);
    }
}
