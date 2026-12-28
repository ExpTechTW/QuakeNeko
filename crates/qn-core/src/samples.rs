//! The samples of a [`crate::Trace`]: copies share one buffer.

use std::ops::{Deref, DerefMut, Range};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A trace's samples, read as `&[f32]`: a range of a buffer that its clones
/// and long slices share, so handing a day of waveforms to a job copies no
/// samples. Writing to samples someone else holds too copies them first;
/// what the others read never changes.
#[derive(Clone, Default)]
pub struct Samples {
    buf: Arc<Vec<f32>>,
    /// The range of `buf` these samples are; within it.
    from: usize,
    to: usize,
}

impl Samples {
    /// The samples of `range`: shared when they are at least half of the
    /// buffer, else copied, so a short piece neither keeps a long buffer in
    /// memory nor makes the next append to it copy it.
    pub fn slice(&self, range: Range<usize>) -> Samples {
        let part = &self[range.clone()];
        if part.len() * 2 < self.buf.len() {
            return part.to_vec().into();
        }
        Samples {
            buf: Arc::clone(&self.buf),
            from: self.from + range.start,
            to: self.from + range.end,
        }
    }

    /// The samples as a vector of their own, `extra` more fitting in it:
    /// the buffer itself when nothing else holds it, else a copy.
    fn own(&mut self, extra: usize) -> &mut Vec<f32> {
        let whole = self.from == 0 && self.to == self.buf.len();
        if !whole || Arc::get_mut(&mut self.buf).is_none() {
            let mut copy = Vec::with_capacity(self.len() + extra);
            copy.extend_from_slice(self);
            *self = copy.into();
        }
        Arc::get_mut(&mut self.buf).expect("the buffer was just made this one's own")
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
        self.to = self.to.min(self.from.saturating_add(n));
    }

    /// Memory the buffer takes, bytes, and how much of it is room for
    /// samples not there yet. A buffer that several traces share counts in
    /// each.
    pub fn buffer_bytes(&self) -> (usize, usize) {
        let size = std::mem::size_of::<f32>();
        let room = self.buf.capacity() - self.buf.len();
        (self.buf.capacity() * size, room * size)
    }

    /// Gives back the room for samples not there yet, when nothing else
    /// holds the buffer.
    pub fn shrink_to_fit(&mut self) {
        if let Some(buf) = Arc::get_mut(&mut self.buf) {
            buf.shrink_to_fit();
        }
    }
}

impl Deref for Samples {
    type Target = [f32];

    #[inline]
    fn deref(&self) -> &[f32] {
        &self.buf[self.from..self.to]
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
            buf: Arc::new(vec),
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
        Arc::ptr_eq(&a.buf, &b.buf)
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
}
