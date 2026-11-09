//! Waveform storage: live ring buffers plus archived (fetched) data per channel,
//! with packet-rate and latency statistics.

use std::collections::{HashMap, VecDeque};

use qn_core::{Epoch, Nslc, Trace, TraceBuffer};

/// Window over which packets per second are averaged, s.
pub const RATE_WINDOW_S: f64 = 5.0;
/// A hole shorter than this is left to the live stream.
pub const ARCHIVE_MIN_GAP_S: f64 = 2.0;
/// Long visible spans are requested in pieces of this length.
pub const ARCHIVE_CHUNK_S: f64 = 600.0;
/// How many archive requests may be in flight at once.
pub const ARCHIVE_CONCURRENCY: usize = 4;
/// Minimum time between scans of the visible wave windows.
pub const ARCHIVE_DEBOUNCE_S: f64 = 0.3;

/// Latency summary over live channels, seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatencyStats {
    /// Freshest channel.
    pub min: f64,
    /// Median channel.
    pub median: f64,
    /// Stalest channel.
    pub max: f64,
}

/// All waveform data the UI holds.
///
/// Live packets go to a per-channel [`TraceBuffer`] trimmed to the retention time;
/// fetched (archived) data go to a separate unlimited buffer so that loading an old
/// event never fights with the live retention.
#[derive(Clone, Debug)]
pub struct StreamStore {
    live: HashMap<Nslc, TraceBuffer>,
    archive: HashMap<Nslc, TraceBuffer>,
    retention_s: f64,
    /// Wall-clock arrival times of recent live packets.
    packet_times: VecDeque<Epoch>,
    /// Wall-clock arrival time of the last live packet per channel.
    last_arrival: HashMap<Nslc, Epoch>,
    version: u64,
}

impl Default for StreamStore {
    fn default() -> Self {
        Self::new(3600.0)
    }
}

impl StreamStore {
    /// An empty store keeping `retention_s` seconds of live data per channel.
    pub fn new(retention_s: f64) -> Self {
        Self {
            live: HashMap::new(),
            archive: HashMap::new(),
            retention_s,
            packet_times: VecDeque::new(),
            last_arrival: HashMap::new(),
            version: 0,
        }
    }

    /// Live retention, s.
    pub fn retention_s(&self) -> f64 {
        self.retention_s
    }

    /// Changes the live retention (applied on the next insert into each buffer).
    pub fn set_retention(&mut self, retention_s: f64) {
        self.retention_s = retention_s;
        for b in self.live.values_mut() {
            b.max_duration = Some(retention_s);
        }
    }

    /// Stores a trace. `live` packets update the rate/latency statistics; `now` is the wall clock.
    pub fn insert(&mut self, trace: Trace, live: bool, now: Epoch) {
        if trace.is_empty() {
            return;
        }
        let nslc = trace.nslc.clone();
        if live {
            self.packet_times.push_back(now);
            self.last_arrival.insert(nslc.clone(), now);
            let retention = self.retention_s;
            self.live
                .entry(nslc)
                .or_insert_with(|| TraceBuffer::new(Some(retention)))
                .insert(trace);
        } else {
            self.archive
                .entry(nslc)
                .or_insert_with(|| TraceBuffer::new(None))
                .insert(trace);
        }
        while self
            .packet_times
            .front()
            .is_some_and(|&t| t < now - RATE_WINDOW_S)
        {
            self.packet_times.pop_front();
        }
        self.version += 1;
    }

    /// Stores history fetched for a live channel (a backfill) in its live buffer, so the
    /// view shows one continuous record as live packets continue. Does not count as live
    /// packets for the rate and latency statistics.
    pub fn insert_backfill(&mut self, trace: Trace) {
        if trace.is_empty() {
            return;
        }
        let retention = self.retention_s;
        self.live
            .entry(trace.nslc.clone())
            .or_insert_with(|| TraceBuffer::new(Some(retention)))
            .insert(trace);
        self.version += 1;
    }

    /// Copies archive samples into the live buffer wherever the live buffer has a
    /// hole in `[t0, t1]`; returns whether anything was copied.
    ///
    /// A view draws one buffer per channel ([`Self::display_buffer`]), while "what is
    /// missing" counts both. Samples fetched while a window lay entirely in the past
    /// sit in the archive buffer, so once that window also reaches the live data they
    /// would count as held and never be drawn.
    pub fn absorb_archive(&mut self, nslc: &Nslc, t0: Epoch, t1: Epoch) -> bool {
        let Some(archive) = self.archive.get(nslc) else {
            return false;
        };
        let holes = Self::union_missing(&[self.live.get(nslc)], t0, t1, ARCHIVE_MIN_GAP_S);
        let traces: Vec<Trace> = holes
            .into_iter()
            .flat_map(|(a, b)| archive.extract(a, b))
            .collect();
        if traces.is_empty() {
            return false;
        }
        for t in traces {
            self.insert_backfill(t);
        }
        true
    }

    /// How much more of the window the archive must cover, in seconds, before it
    /// is drawn instead of a live buffer that also overlaps the window.
    const DISPLAY_SWITCH_S: f64 = 1.0;

    /// The buffer to draw a channel from over `[t0, t1]`: the live or the archive buffer,
    /// whichever covers more of the window (live unless the archive covers at least
    /// [`DISPLAY_SWITCH_S`] more, or when neither does).
    pub fn display_buffer(&self, nslc: &Nslc, t0: Epoch, t1: Epoch) -> Option<&TraceBuffer> {
        let cover = |b: &TraceBuffer| match (b.start(), b.end()) {
            (Some(s), Some(e)) => (e.min(t1) - s.max(t0)).max(0.0),
            _ => 0.0,
        };
        match (self.live.get(nslc), self.archive.get(nslc)) {
            // The archive has to cover a full extra second before it replaces a
            // live buffer. Near-equal coverage used to flip every frame, and
            // the pyramid (which may only be synced with one buffer) rebuilt.
            (Some(l), Some(a)) => Some(if cover(a) > cover(l) + Self::DISPLAY_SWITCH_S {
                a
            } else {
                l
            }),
            (l, a) => l.or(a),
        }
    }

    /// Incremented on every change.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The live buffer of a channel.
    pub fn live(&self, nslc: &Nslc) -> Option<&TraceBuffer> {
        self.live.get(nslc)
    }

    /// The archive buffer of a channel.
    pub fn archive(&self, nslc: &Nslc) -> Option<&TraceBuffer> {
        self.archive.get(nslc)
    }

    /// Both buffers of a channel (archive first, then live, so live wins when drawn on top).
    pub fn buffers(&self, nslc: &Nslc) -> impl Iterator<Item = &TraceBuffer> {
        self.archive
            .get(nslc)
            .into_iter()
            .chain(self.live.get(nslc))
    }

    /// Every segment of a channel overlapping `[t0, t1]` (no copies).
    pub fn segments(&self, nslc: &Nslc, t0: Epoch, t1: Epoch) -> Vec<&Trace> {
        self.buffers(nslc)
            .flat_map(|b| b.segments().iter())
            .filter(|s| s.start <= t1 && s.end_exclusive() >= t0)
            .collect()
    }

    /// A contiguous copy of a channel over `[t0, t1]` from whichever buffer covers it best.
    pub fn extract(&self, nslc: &Nslc, t0: Epoch, t1: Epoch) -> Vec<Trace> {
        let mut best: Vec<Trace> = Vec::new();
        for b in self.buffers(nslc) {
            let v = b.extract(t0, t1);
            if v.iter().map(Trace::len).sum::<usize>() > best.iter().map(Trace::len).sum::<usize>()
            {
                best = v;
            }
        }
        best
    }

    /// Whether any data is held for the channel.
    pub fn has_data(&self, nslc: &Nslc) -> bool {
        self.buffers(nslc).any(|b| !b.is_empty())
    }

    /// The newest sample time held for the channel.
    pub fn end(&self, nslc: &Nslc) -> Option<Epoch> {
        self.buffers(nslc)
            .filter_map(TraceBuffer::end)
            .reduce(f64::max)
    }

    /// The newest live sample over all channels.
    pub fn live_end(&self) -> Option<Epoch> {
        self.live
            .values()
            .filter_map(TraceBuffer::end)
            .reduce(f64::max)
    }

    /// Every channel with data, sorted.
    pub fn channels(&self) -> Vec<Nslc> {
        let mut v: Vec<Nslc> = self
            .live
            .keys()
            .chain(self.archive.keys())
            .cloned()
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// Live packets per second over the last [`RATE_WINDOW_S`].
    pub fn packets_per_second(&self, now: Epoch) -> f64 {
        self.packet_times
            .iter()
            .filter(|&&t| t >= now - RATE_WINDOW_S && t <= now)
            .count() as f64
            / RATE_WINDOW_S
    }

    /// Whether live packets arrived within the last [`RATE_WINDOW_S`].
    pub fn is_streaming(&self, now: Epoch) -> bool {
        self.packet_times
            .back()
            .is_some_and(|&t| now - t <= RATE_WINDOW_S)
    }

    /// Whether the channel received a live packet recently.
    pub fn is_live(&self, nslc: &Nslc, now: Epoch) -> bool {
        self.last_arrival
            .get(nslc)
            .is_some_and(|&t| now - t <= 2.0 * RATE_WINDOW_S)
    }

    /// Data latency of a live channel: `now − newest sample`.
    pub fn latency(&self, nslc: &Nslc, now: Epoch) -> Option<f64> {
        self.live
            .get(nslc)
            .and_then(TraceBuffer::end)
            .map(|e| now - e)
    }

    /// Latency over the recently live channels.
    pub fn latency_stats(&self, now: Epoch) -> Option<LatencyStats> {
        let mut v: Vec<f64> = self
            .live
            .iter()
            .filter(|(n, _)| self.is_live(n, now))
            .filter_map(|(_, b)| b.end().map(|e| now - e))
            .collect();
        if v.is_empty() {
            return None;
        }
        v.sort_by(f64::total_cmp);
        Some(LatencyStats {
            min: v[0],
            median: v[v.len() / 2],
            max: v[v.len() - 1],
        })
    }

    /// Drops all data of a channel.
    pub fn remove(&mut self, nslc: &Nslc) {
        self.live.remove(nslc);
        self.archive.remove(nslc);
        self.last_arrival.remove(nslc);
        self.version += 1;
    }

    /// Drops all archived (fetched) data.
    pub fn clear_archive(&mut self) {
        self.archive.clear();
        self.version += 1;
    }

    /// Pieces of `[start, end]` that `buf` does not cover: the leading hole,
    /// each internal gap, and the trailing hole. Pieces shorter than `min_s`
    /// are dropped. An empty or missing buffer is the whole window.
    pub fn missing_intervals(
        buf: Option<&TraceBuffer>,
        start: Epoch,
        end: Epoch,
        min_s: f64,
    ) -> Vec<(Epoch, Epoch)> {
        if !(end.is_finite() && start.is_finite()) || end - start <= min_s {
            return Vec::new();
        }
        let Some(buf) = buf.filter(|b| !b.is_empty()) else {
            return vec![(start, end)];
        };
        let (Some(bs), Some(be)) = (buf.start(), buf.end()) else {
            return vec![(start, end)];
        };
        if be <= start || bs >= end {
            return vec![(start, end)];
        }
        let mut out = Vec::new();
        let mut push = |a: Epoch, b: Epoch| {
            if b - a > min_s {
                out.push((a, b));
            }
        };
        push(start, bs.min(end));
        for g in buf.gaps() {
            push(g.from.max(start), g.to.min(end));
        }
        push(be.max(start), end);
        out
    }

    /// Pieces of `[start, end]` covered by none of `bufs` (live and archive together).
    /// An internal gap in one buffer is not a hole when the other buffer holds it.
    pub fn union_missing(
        bufs: &[Option<&TraceBuffer>],
        start: Epoch,
        end: Epoch,
        min_s: f64,
    ) -> Vec<(Epoch, Epoch)> {
        if !(start.is_finite() && end.is_finite()) || end - start <= min_s {
            return Vec::new();
        }
        let mut covered = Vec::new();
        for buf in bufs.iter().flatten() {
            for seg in buf.segments() {
                let a = seg.start.max(start);
                let b = seg.end_exclusive().min(end);
                if b > a {
                    covered.push((a, b));
                }
            }
        }
        covered.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(Epoch, Epoch)> = Vec::new();
        for (a, b) in covered {
            if let Some(last) = merged.last_mut()
                && a <= last.1 + 1e-3
            {
                last.1 = last.1.max(b);
            } else {
                merged.push((a, b));
            }
        }
        let mut out = Vec::new();
        let mut cursor = start;
        for (a, b) in merged {
            if a - cursor > min_s {
                out.push((cursor, a));
            }
            cursor = cursor.max(b);
        }
        if end - cursor > min_s {
            out.push((cursor, end));
        }
        out
    }

    /// Drops everything.
    pub fn clear(&mut self) {
        self.live.clear();
        self.archive.clear();
        self.packet_times.clear();
        self.last_arrival.clear();
        self.version += 1;
    }

    /// Total samples held (memory indicator).
    pub fn total_samples(&self) -> usize {
        self.live
            .values()
            .chain(self.archive.values())
            .map(TraceBuffer::total_samples)
            .sum()
    }
}

/// One archive request: every channel that shares this hole.
#[derive(Clone, Debug, PartialEq)]
pub struct ArchiveFetch {
    /// Channels missing this interval.
    pub nslcs: Vec<Nslc>,
    /// Inclusive start, seconds.
    pub start: Epoch,
    /// Exclusive end, seconds. Never later than the clock passed to the planner.
    pub end: Epoch,
}

/// The archive requests still worth sending.
///
/// `missing` is the holes (channel, start, end). `skip` is data already in flight
/// or known to be absent from the archive. Each hole is clamped to `now`, cut where
/// `skip` covers it, then split into pieces of `chunk_s`. At most `limit` pieces
/// are returned, oldest first. Channels that share a piece travel together.
pub fn plan_archive_fetches(
    missing: &[(Nslc, Epoch, Epoch)],
    skip: &[(Nslc, Epoch, Epoch)],
    now: Epoch,
    chunk_s: f64,
    limit: usize,
) -> Vec<ArchiveFetch> {
    if limit == 0 || !now.is_finite() || chunk_s <= 0.0 {
        return Vec::new();
    }
    let mut pieces: Vec<(Nslc, Epoch, Epoch)> = Vec::new();
    for (nslc, start, end) in missing {
        let end = end.min(now);
        if end - start <= ARCHIVE_MIN_GAP_S {
            continue;
        }
        let cuts: Vec<(Epoch, Epoch)> = skip
            .iter()
            .filter(|(n, _, _)| n == nslc)
            .map(|(_, a, b)| (*a, *b))
            .collect();
        for (a, b) in subtract_interval((*start, end), &cuts) {
            let mut t = a;
            while b - t > ARCHIVE_MIN_GAP_S {
                let u = (t + chunk_s).min(b);
                if u - t > ARCHIVE_MIN_GAP_S {
                    pieces.push((nslc.clone(), t, u));
                }
                t = u;
            }
        }
    }
    pieces.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let mut groups: Vec<ArchiveFetch> = Vec::new();
    for (nslc, start, end) in pieces {
        if let Some(g) = groups
            .iter_mut()
            .find(|g| (g.start - start).abs() < 1e-3 && (g.end - end).abs() < 1e-3)
        {
            if !g.nslcs.contains(&nslc) {
                g.nslcs.push(nslc);
            }
        } else if groups.len() < limit {
            groups.push(ArchiveFetch {
                nslcs: vec![nslc],
                start,
                end,
            });
        }
    }
    groups
}

/// `hole` with every `cut` removed.
fn subtract_interval(hole: (Epoch, Epoch), cuts: &[(Epoch, Epoch)]) -> Vec<(Epoch, Epoch)> {
    let mut parts = vec![hole];
    for (c0, c1) in cuts {
        let mut next = Vec::new();
        for (a, b) in parts {
            if *c1 <= a || *c0 >= b {
                next.push((a, b));
            } else {
                if *c0 - a > 1e-6 {
                    next.push((a, c0.min(b)));
                }
                if b - *c1 > 1e-6 {
                    next.push((c1.max(a), b));
                }
            }
        }
        parts = next;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(n: &Nslc, start: f64, len: usize) -> Trace {
        Trace::new(n.clone(), start, 100.0, vec![1.0; len])
    }

    #[test]
    fn live_and_archive_are_separate() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut s = StreamStore::new(60.0);
        s.insert(tr(&z, 1000.0, 50), true, 1001.0);
        s.insert(tr(&z, 100.0, 1000), false, 1001.0);
        assert_eq!(s.live(&z).unwrap().total_samples(), 50);
        assert_eq!(s.archive(&z).unwrap().total_samples(), 1000);
        assert_eq!(s.buffers(&z).count(), 2);
        assert_eq!(s.segments(&z, 100.0, 105.0).len(), 1);
        assert_eq!(s.segments(&z, 0.0, 2000.0).len(), 2);
        assert_eq!(
            s.extract(&z, 100.0, 105.0)
                .iter()
                .map(Trace::len)
                .sum::<usize>(),
            501
        );
        assert_eq!(s.channels(), vec![z.clone()]);
        assert!(s.has_data(&z));
        assert_eq!(s.end(&z), Some(1000.5));
        assert_eq!(s.total_samples(), 1050);
    }

    #[test]
    fn missing_intervals_are_only_the_holes() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        assert_eq!(
            StreamStore::missing_intervals(None, 0.0, 100.0, 2.0),
            vec![(0.0, 100.0)]
        );
        let mut buf = TraceBuffer::new(None);
        buf.insert(tr(&z, 10.0, 1000)); // 10 s at 100 Hz → [10, 20)
        buf.insert(tr(&z, 40.0, 1000)); // [40, 50)
        let holes = StreamStore::missing_intervals(Some(&buf), 0.0, 80.0, 2.0);
        assert_eq!(holes, vec![(0.0, 10.0), (20.0, 40.0), (50.0, 80.0)]);
        let held = StreamStore::missing_intervals(Some(&buf), 10.0, 20.0, 2.0);
        assert!(held.is_empty(), "held data is not requested: {held:?}");
        let tiny = StreamStore::missing_intervals(Some(&buf), 8.5, 10.5, 2.0);
        assert!(tiny.is_empty(), "a 1.5 s lip is not a gap: {tiny:?}");
    }

    #[test]
    fn absorb_archive_fills_only_the_live_holes() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut s = StreamStore::new(1000.0);
        s.insert_backfill(tr(&z, 50.0, 1000)); // live [50, 60)
        s.insert(tr(&z, 0.0, 5000), false, 0.0); // archive [0, 50)
        assert!(s.absorb_archive(&z, 0.0, 60.0));
        let live = s.live(&z).unwrap();
        assert_eq!(live.segments().len(), 1, "one continuous record");
        assert_eq!(live.total_samples(), 6000);
        assert_eq!(live.start(), Some(0.0));
        // The whole window is now drawn from one buffer.
        assert_eq!(
            s.display_buffer(&z, 0.0, 60.0).unwrap().total_samples(),
            6000
        );
        // Nothing left to copy, and no archive means nothing to do.
        assert!(!s.absorb_archive(&z, 0.0, 60.0));
        assert!(!s.absorb_archive(&Nslc::new("XX", "NONE", "", "BHZ"), 0.0, 60.0));
    }

    #[test]
    fn union_missing_ignores_a_hole_the_other_buffer_holds() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut live = TraceBuffer::new(None);
        live.insert(tr(&z, 50.0, 1000)); // [50, 60)
        let mut archive = TraceBuffer::new(None);
        archive.insert(tr(&z, 0.0, 2000)); // [0, 20)
        let holes = StreamStore::union_missing(
            &[Some(&live), Some(&archive)],
            0.0,
            80.0,
            ARCHIVE_MIN_GAP_S,
        );
        assert_eq!(holes, vec![(20.0, 50.0), (60.0, 80.0)]);
    }

    #[test]
    fn archive_plan_chunks_a_long_span_and_skips_what_is_known() {
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        let n = Nslc::new("TW", "NACB", "", "BHZ");
        let now = 10_000.0;
        // 1 h 21 min, the span that used to stay empty before the live edge.
        let long = plan_archive_fetches(
            &[(z.clone(), now - 4860.0, now)],
            &[],
            now,
            ARCHIVE_CHUNK_S,
            ARCHIVE_CONCURRENCY,
        );
        assert_eq!(long.len(), ARCHIVE_CONCURRENCY);
        assert!(
            long.iter()
                .all(|f| f.end - f.start <= ARCHIVE_CHUNK_S + 1e-6)
        );
        assert!((long[0].start - (now - 4860.0)).abs() < 1e-6);
        assert!(long.windows(2).all(|w| w[0].end <= w[1].start + 1e-6));
        assert!(long.iter().all(|f| f.end <= now + 1e-9));

        let future =
            plan_archive_fetches(&[(z.clone(), now - 30.0, now + 90.0)], &[], now, 600.0, 4);
        assert_eq!(future.len(), 1);
        assert!(
            (future[0].end - now).abs() < 1e-6,
            "nothing past now: {future:?}"
        );

        let held = plan_archive_fetches(
            &[(z.clone(), 0.0, 300.0)],
            &[(z.clone(), 100.0, 200.0)],
            1_000.0,
            600.0,
            4,
        );
        assert_eq!(held.len(), 2);
        assert!(
            held.iter()
                .all(|f| f.end <= 100.0 + 1e-6 || f.start >= 200.0 - 1e-6)
        );

        let empty = plan_archive_fetches(
            &[(z.clone(), 0.0, 100.0), (n.clone(), 0.0, 100.0)],
            &[(z.clone(), 0.0, 100.0)],
            1_000.0,
            600.0,
            4,
        );
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].nslcs, vec![n]);
    }

    #[test]
    fn retention_trims_live_data_only() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut s = StreamStore::new(10.0);
        for i in 0..40 {
            s.insert(
                tr(&z, 1000.0 + i as f64 * 0.5, 50),
                true,
                1000.0 + i as f64 * 0.5,
            );
        }
        let b = s.live(&z).unwrap();
        assert!(b.end().unwrap() - b.start().unwrap() <= 10.0 + 1e-9);
        s.set_retention(5.0);
        s.insert(tr(&z, 1020.0, 50), true, 1020.0);
        let b = s.live(&z).unwrap();
        assert!(b.end().unwrap() - b.start().unwrap() <= 5.0 + 1e-9);
        assert_eq!(s.retention_s(), 5.0);
    }

    #[test]
    fn packet_rate_and_latency() {
        let a = Nslc::new("TW", "A", "", "HHZ");
        let b = Nslc::new("TW", "B", "", "HHZ");
        let mut s = StreamStore::new(600.0);
        assert!(!s.is_streaming(100.0));
        assert_eq!(s.latency_stats(100.0), None);
        for i in 0..10 {
            let t = 90.0 + i as f64 * 0.5;
            s.insert(tr(&a, t - 2.0, 50), true, t);
            s.insert(tr(&b, t - 3.0, 50), true, t);
        }
        // 20 packets in the last 5 s.
        let now = 95.0;
        assert!((s.packets_per_second(now) - 20.0 / 5.0).abs() < 1e-9);
        assert!(s.is_streaming(now));
        assert!(s.is_live(&a, now));
        let l = s.latency_stats(now).unwrap();
        assert!(
            (l.min - 2.0).abs() < 1e-9 && (l.max - 3.0).abs() < 1e-9,
            "{l:?}"
        );
        assert!((s.latency(&a, now).unwrap() - 2.0).abs() < 1e-9);
        assert!(!s.is_streaming(200.0));
        assert_eq!(s.packets_per_second(200.0), 0.0);
        assert_eq!(s.live_end(), Some(94.5 - 2.0 + 0.5));
    }

    #[test]
    fn backfill_joins_the_live_buffer_without_counting_as_packets() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut s = StreamStore::new(600.0);
        s.insert(tr(&z, 1000.0, 100), true, 1001.0);
        let pps = s.packets_per_second(1001.0);
        s.insert_backfill(tr(&z, 900.0, 10_000));
        assert_eq!(s.packets_per_second(1001.0), pps);
        let b = s.live(&z).unwrap();
        assert_eq!(b.segments().len(), 1, "history and live data merge");
        assert_eq!(b.start(), Some(900.0));
        assert!(s.archive(&z).is_none());
        s.insert_backfill(Trace::new(z.clone(), 0.0, 100.0, vec![]));
        // A backfill for a channel not yet streaming creates its live buffer.
        let n = Nslc::new("TW", "NEW", "", "HHZ");
        s.insert_backfill(tr(&n, 0.0, 10));
        assert!(s.live(&n).is_some());
    }

    #[test]
    fn display_buffer_prefers_the_one_covering_the_window() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut s = StreamStore::new(600.0);
        assert!(s.display_buffer(&z, 0.0, 10.0).is_none());
        s.insert(tr(&z, 1000.0, 1000), true, 1010.0); // live 1000–1010
        s.insert(tr(&z, 100.0, 3000), false, 1010.0); // archive 100–130
        let live = s.live(&z).unwrap() as *const TraceBuffer;
        let arch = s.archive(&z).unwrap() as *const TraceBuffer;
        assert_eq!(
            s.display_buffer(&z, 995.0, 1012.0).unwrap() as *const _,
            live
        );
        assert_eq!(s.display_buffer(&z, 90.0, 140.0).unwrap() as *const _, arch);
        assert_eq!(s.display_buffer(&z, 0.0, 10.0).unwrap() as *const _, live);
    }

    #[test]
    fn display_buffer_keeps_live_until_the_archive_leads_by_a_second() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut s = StreamStore::new(600.0);
        s.insert(tr(&z, 0.0, 1000), true, 10.0); // live [0, 10]
        s.insert(tr(&z, 0.0, 1200), false, 10.0); // archive [0, 12]
        let live = s.live(&z).unwrap() as *const TraceBuffer;
        let arch = s.archive(&z).unwrap() as *const TraceBuffer;
        // Archive covers 11 s, live 10 s: the extra second is not enough to flip.
        assert_eq!(s.display_buffer(&z, 0.0, 11.0).unwrap() as *const _, live);
        // Two extra seconds of archive does flip.
        assert_eq!(s.display_buffer(&z, 0.0, 20.0).unwrap() as *const _, arch);
    }

    #[test]
    fn removal_and_versions() {
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let mut s = StreamStore::default();
        let v0 = s.version();
        s.insert(tr(&z, 0.0, 10), false, 0.0);
        assert!(s.version() > v0);
        s.insert(Trace::new(z.clone(), 0.0, 100.0, vec![]), true, 0.0);
        s.clear_archive();
        assert!(!s.has_data(&z));
        s.insert(tr(&z, 0.0, 10), true, 0.0);
        s.remove(&z);
        assert!(s.channels().is_empty());
        s.insert(tr(&z, 0.0, 10), true, 0.0);
        s.clear();
        assert!(s.channels().is_empty());
    }
}
