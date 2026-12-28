//! One buffer and one coverage ledger per channel, plus the only fetch scheduler.
//!
//! Live packets and archive replies land in the same [`TraceBuffer`]. Held time is
//! derived from that buffer, joined across clock tears (seams under one sample).
//! The ledger records only what the buffer does not hold: a request in flight,
//! an empty archive answer, or a failure waiting to retry.
//! `coverage` is the partition the frontend draws, so a sample cannot be stored
//! and still look missing.

use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use qn_core::{Epoch, Nslc, Trace, TraceBuffer};

const EPS: f64 = 1e-6;
const SAMPLE_BYTES: usize = 4;

/// Where a visible window came from (a viewport or the helicorder).
pub type ViewerId = String;

/// One on-screen interval. `set_visible` replaces the whole set.
#[derive(Clone, Debug, PartialEq)]
pub struct VisibleWindow {
    pub viewer: ViewerId,
    pub nslc: Nslc,
    pub t0: Epoch,
    pub t1: Epoch,
}

/// What the frontend should draw for one piece of a coverage query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    /// Samples are in the channel buffer.
    Held,
    /// An archive request for this interval is in flight.
    Loading,
    /// The archive answered and had nothing here.
    Empty,
    /// The last request failed and is waiting out its backoff.
    Failed,
    /// Live subscription: the tail touching `now` is still inside the grace period.
    AwaitingLive,
    /// Not held and not yet classified by a request or a live tail.
    Unknown,
}

/// One piece of [`ChannelStore::coverage`]. Spans partition the query.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverageSpan {
    pub t0: Epoch,
    pub t1: Epoch,
    pub state: Coverage,
}

/// Scheduler knobs. [`FetchLimits::default`] is the product rule.
#[derive(Clone, Debug, PartialEq)]
pub struct FetchLimits {
    /// Archive requests are cut on this grid (10 minutes).
    pub chunk_secs: f64,
    /// How many archive requests may be outstanding.
    pub max_in_flight: usize,
    /// How many channels share one request.
    pub max_channels: usize,
    /// Holes shorter than this are left alone.
    pub min_hole_secs: f64,
    /// A live tail this close to `now` is latency, not a gap.
    pub live_grace_secs: f64,
    /// Empties whose end is within this of `now` expire.
    pub empty_near_secs: f64,
    /// How long a near-now empty answer is trusted.
    pub empty_ttl_secs: f64,
    /// First failure waits this long.
    pub backoff_initial_secs: f64,
    /// Backoff never grows past this.
    pub backoff_max_secs: f64,
}

impl Default for FetchLimits {
    fn default() -> Self {
        Self {
            chunk_secs: 600.0,
            max_in_flight: 4,
            max_channels: 8,
            min_hole_secs: 2.0,
            live_grace_secs: 180.0,
            empty_near_secs: 15.0 * 60.0,
            empty_ttl_secs: 60.0,
            backoff_initial_secs: 5.0,
            backoff_max_secs: 5.0 * 60.0,
        }
    }
}

/// One archive read the scheduler wants issued.
#[derive(Clone, Debug, PartialEq)]
pub struct FetchRequest {
    pub id: u64,
    pub nslcs: Vec<Nslc>,
    pub t0: Epoch,
    pub t1: Epoch,
}

/// A failed archive read. The range is marked and retried after backoff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchError;

/// Maximum held-data bridge between two short holes to coalesce them into one
/// archive request. Covers intermittent 1-2 s live packet drops that would
/// otherwise fall below `min_hole_secs` individually yet break spectrogram FFT
/// windows across an entire outage.
const CLUSTER_BRIDGE_SECS: f64 = 8.0;

#[derive(Clone, Copy, Debug)]
struct Iv {
    t0: f64,
    t1: f64,
}

impl Iv {
    fn new(t0: f64, t1: f64) -> Option<Self> {
        if t1 - t0 > EPS {
            Some(Self { t0, t1 })
        } else {
            None
        }
    }

    fn len(self) -> f64 {
        self.t1 - self.t0
    }

    fn contains(self, t: f64) -> bool {
        t >= self.t0 && t < self.t1
    }
}

fn subtract_one(src: Iv, cut: Iv) -> Vec<Iv> {
    if src.t1 <= cut.t0 + EPS || cut.t1 <= src.t0 + EPS {
        return vec![src];
    }
    let mut out = Vec::new();
    if let Some(left) = Iv::new(src.t0, src.t1.min(cut.t0)) {
        out.push(left);
    }
    if let Some(right) = Iv::new(src.t0.max(cut.t1), src.t1) {
        out.push(right);
    }
    out
}

fn subtract_all(srcs: Vec<Iv>, cuts: &[Iv]) -> Vec<Iv> {
    let mut cur = srcs;
    for cut in cuts {
        cur = cur
            .into_iter()
            .flat_map(|src| subtract_one(src, *cut))
            .collect();
    }
    cur
}

fn merge_touching(mut ivs: Vec<Iv>) -> Vec<Iv> {
    if ivs.is_empty() {
        return ivs;
    }
    ivs.sort_by(|a, b| a.t0.total_cmp(&b.t0));
    let mut out = vec![ivs[0]];
    for iv in ivs.into_iter().skip(1) {
        let last = out.last_mut().expect("out is non-empty");
        if iv.t0 <= last.t1 + EPS {
            last.t1 = last.t1.max(iv.t1);
        } else {
            out.push(iv);
        }
    }
    out
}

fn quantize(t: f64) -> i64 {
    (t * 1_000_000.0).round() as i64
}

#[derive(Clone, Debug)]
enum Kind {
    Requested { id: u64 },
    Empty { checked_at: Epoch },
    Failed { retry_at: Epoch, attempt: u32 },
}

impl Kind {
    fn merges_with(&self, other: &Kind) -> bool {
        match (self, other) {
            (Kind::Requested { id: a }, Kind::Requested { id: b }) => a == b,
            (Kind::Empty { checked_at: a }, Kind::Empty { checked_at: b }) => (a - b).abs() <= EPS,
            (
                Kind::Failed {
                    retry_at: a,
                    attempt: aa,
                },
                Kind::Failed {
                    retry_at: b,
                    attempt: bb,
                },
            ) => (a - b).abs() <= EPS && aa == bb,
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
struct LedgerEntry {
    t0: f64,
    t1: f64,
    kind: Kind,
}

impl LedgerEntry {
    fn iv(&self) -> Option<Iv> {
        Iv::new(self.t0, self.t1)
    }

    fn blocks(&self, now: Epoch, limits: &FetchLimits) -> bool {
        match self.kind {
            Kind::Requested { .. } => true,
            Kind::Empty { checked_at } => !empty_expired(self.t1, checked_at, now, limits),
            Kind::Failed { retry_at, .. } => now < retry_at,
        }
    }
}

fn empty_expired(t1: Epoch, checked_at: Epoch, now: Epoch, limits: &FetchLimits) -> bool {
    if now - t1 > limits.empty_near_secs {
        false
    } else {
        now - checked_at >= limits.empty_ttl_secs
    }
}

static NEXT_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
struct Channel {
    /// Never given twice in a process, see [`ChannelStore::buffer_id`].
    id: u64,
    buffer: TraceBuffer,
    /// See [`ChannelStore::shortened_at`].
    shortened_at: u64,
    ledger: Vec<LedgerEntry>,
    /// End of the latest time the archive answered with nothing. Kept apart
    /// from the ledger, which a recheck repaints as requested.
    last_empty_end: Epoch,
}

impl Channel {
    fn new() -> Self {
        Self {
            id: NEXT_BUFFER_ID.fetch_add(1, Ordering::Relaxed),
            buffer: TraceBuffer::new(None),
            shortened_at: 0,
            ledger: Vec::new(),
            last_empty_end: f64::NEG_INFINITY,
        }
    }

    /// Records an empty answer. A piece that touches an empty still inside its
    /// recheck TTL takes that empty's check time, so a run of empties expires
    /// and is asked again as one range instead of one sliver a second.
    fn paint_empty(&mut self, hole: Iv, now: Epoch, limits: &FetchLimits) {
        let mut checked_at = now;
        for entry in &self.ledger {
            if let Kind::Empty { checked_at: c } = entry.kind
                && now - c < limits.empty_ttl_secs
                && ((entry.t1 - hole.t0).abs() <= EPS || (entry.t0 - hole.t1).abs() <= EPS)
            {
                checked_at = checked_at.min(c);
            }
        }
        self.last_empty_end = self.last_empty_end.max(hole.t1);
        self.paint(hole, Kind::Empty { checked_at });
    }

    /// The archive said this channel had nothing in the last
    /// `empty_near_secs`, and nothing has arrived there since: the station is
    /// silent, not late.
    fn is_quiet(&self, held: &[Iv], now: Epoch, limits: &FetchLimits) -> bool {
        let near = now - limits.empty_near_secs;
        self.last_empty_end >= near && !held.iter().any(|iv| iv.t1 >= near)
    }

    fn clear_overlap(&mut self, cut: Iv) {
        let old = std::mem::take(&mut self.ledger);
        for entry in old {
            let Some(iv) = entry.iv() else {
                continue;
            };
            for piece in subtract_one(iv, cut) {
                self.ledger.push(LedgerEntry {
                    t0: piece.t0,
                    t1: piece.t1,
                    kind: entry.kind.clone(),
                });
            }
        }
    }

    fn paint(&mut self, iv: Iv, kind: Kind) {
        self.clear_overlap(iv);
        self.ledger.push(LedgerEntry {
            t0: iv.t0,
            t1: iv.t1,
            kind,
        });
        self.coalesce();
    }

    fn coalesce(&mut self) {
        if self.ledger.is_empty() {
            return;
        }
        self.ledger.sort_by(|a, b| a.t0.total_cmp(&b.t0));
        let mut out: Vec<LedgerEntry> = Vec::new();
        for entry in self.ledger.drain(..) {
            if let Some(last) = out.last_mut()
                && (entry.t0 - last.t1).abs() <= EPS
                && last.kind.merges_with(&entry.kind)
            {
                last.t1 = entry.t1.max(last.t1);
            } else if entry.t1 - entry.t0 > EPS {
                out.push(entry);
            }
        }
        self.ledger = out;
    }
}

#[derive(Debug)]
struct Inflight {
    t0: f64,
    t1: f64,
    nslcs: Vec<Nslc>,
}

/// Per-channel waveform store and the archive fetch scheduler.
///
/// There is no background thread and no clock. Every method takes `now`.
#[derive(Debug)]
pub struct ChannelStore {
    channels: BTreeMap<Nslc, Channel>,
    visible: Vec<VisibleWindow>,
    live: BTreeSet<Nslc>,
    inflight: BTreeMap<u64, Inflight>,
    /// Failures so far for a channel and a requested range, so backoff doubles.
    attempts: HashMap<(Nslc, i64, i64), u32>,
    next_id: u64,
    /// Rules for coverage, eviction, and the default scheduler.
    policy: FetchLimits,
    /// Extra live retention protected from eviction for the auto monitor's
    /// rolling window (e.g. 3660 s when the 1-hour monitor is active).
    monitor_keep_secs: f64,
    /// Offline file mode: never evict imported samples and never wait on archive fetches.
    offline: bool,
}

impl Default for ChannelStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelStore {
    pub fn new() -> Self {
        Self {
            channels: BTreeMap::new(),
            visible: Vec::new(),
            live: BTreeSet::new(),
            inflight: BTreeMap::new(),
            attempts: HashMap::new(),
            next_id: 1,
            policy: FetchLimits::default(),
            monitor_keep_secs: 0.0,
            offline: false,
        }
    }

    /// Enables or disables offline file mode (disables eviction and archive-pending waits).
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    /// Drops all stored waveforms, in-flight marks, and backoff state.
    pub fn clear(&mut self) {
        self.channels.clear();
        self.inflight.clear();
        self.attempts.clear();
    }

    /// Removes a single channel's buffered samples and retry state.
    pub fn remove(&mut self, nslc: &Nslc) {
        self.channels.remove(nslc);
        self.attempts.retain(|(n, _, _), _| n != nslc);
    }

    /// Clears archive fetch ledgers (`Requested`, `Empty`, `Failed`), in-flight
    /// tracking, and retry backoff counters while preserving buffered waveforms.
    /// Called when reconnecting or changing data sources so previously empty or
    /// failed ranges are retried against the new source configuration.
    pub fn reset_fetch_ledger(&mut self) {
        for ch in self.channels.values_mut() {
            ch.ledger.clear();
        }
        self.inflight.clear();
        self.attempts.clear();
    }

    /// Protects `[now - secs, now]` on live channels from [`Self::evict`],
    /// so the auto monitor's horizontal components are not evicted while
    /// out of every visible viewport.
    pub fn set_monitor_keep(&mut self, secs: f64) {
        self.monitor_keep_secs = if secs.is_finite() && secs > 0.0 {
            secs
        } else {
            0.0
        };
    }

    /// Scheduling, coverage, and eviction all read this.
    ///
    /// [`Self::next_requests`] replaces it with the limits for that call, so a
    /// later `coverage` or `evict` sees the same grace period and empty expiry.
    pub fn set_policy(&mut self, policy: FetchLimits) {
        self.policy = policy;
    }

    pub fn policy(&self) -> &FetchLimits {
        &self.policy
    }

    pub fn buffer(&self, nslc: &Nslc) -> Option<&TraceBuffer> {
        self.channels.get(nslc).map(|ch| &ch.buffer)
    }

    /// Which buffer holds `nslc`'s samples: another one after the channel was
    /// dropped ([`Self::clear`], [`Self::remove`]) and came back. Two reads of
    /// the same buffer at the same version saw the same samples; versions of
    /// different buffers say nothing about each other.
    pub fn buffer_id(&self, nslc: &Nslc) -> Option<u64> {
        self.channels.get(nslc).map(|ch| ch.id)
    }

    /// The version of `nslc`'s buffer when [`Self::evict`] last took samples
    /// out of it. Since then the buffer has only grown; before, other samples
    /// may have stood at the same times.
    pub fn shortened_at(&self, nslc: &Nslc) -> u64 {
        self.channels.get(nslc).map_or(0, |ch| ch.shortened_at)
    }

    /// Every channel's buffer, by the channel's name.
    pub(crate) fn buffers(&self) -> impl Iterator<Item = &TraceBuffer> {
        self.channels.values().map(|channel| &channel.buffer)
    }

    /// All channels that currently hold at least one sample in memory.
    pub fn buffered_channels(&self) -> Vec<Nslc> {
        self.channels
            .iter()
            .filter(|(_, ch)| !ch.buffer.is_empty())
            .map(|(nslc, _)| nslc.clone())
            .collect()
    }

    /// Earliest start and exclusive end currently buffered for `nslc`.
    pub fn buffer_span(&self, nslc: &Nslc) -> Option<(Epoch, Epoch)> {
        let buf = self.buffer(nslc)?;
        Some((buf.start()?, buf.end()?))
    }

    /// Extracts all buffered trace segments of `nslc` overlapping `[t0, t1]`.
    pub fn extract(&self, nslc: &Nslc, t0: Epoch, t1: Epoch) -> Vec<Trace> {
        self.buffer(nslc)
            .map(|buf| buf.extract(t0, t1))
            .unwrap_or_default()
    }

    /// `f32` samples currently held, across every channel.
    pub fn stored_bytes(&self) -> usize {
        self.channels
            .values()
            .map(|ch| ch.buffer.total_samples() * SAMPLE_BYTES)
            .sum()
    }

    /// Packs every channel's samples ([`qn_core::Samples::pack`]).
    pub fn pack(&mut self) {
        self.channels
            .par_iter_mut()
            .for_each(|(_, channel)| channel.buffer.pack());
    }

    pub fn in_flight(&self) -> usize {
        self.inflight.len()
    }

    /// Inserts a live trace with first-arrival-wins deduplication and returns
    /// only the newly-accepted uncovered trace pieces (empty if fully duplicate).
    pub fn insert_live(&mut self, trace: Trace, now: Epoch) -> Vec<Trace> {
        let _ = now;
        self.ingest_dedup(trace)
    }

    pub fn set_visible(&mut self, windows: Vec<VisibleWindow>) {
        self.visible = windows
            .into_iter()
            .filter(|w| w.t1 - w.t0 > EPS && w.t0.is_finite() && w.t1.is_finite())
            .collect();
    }

    pub fn set_live<I>(&mut self, nslcs: I)
    where
        I: IntoIterator<Item = Nslc>,
    {
        self.live = nslcs.into_iter().collect();
    }

    /// Partition of `[t0, min(t1, now)]`. Empty when that interval is empty.
    /// Held time runs on across a clock tear ([`Trace::joins_across_tear`]):
    /// only missing samples split it.
    pub fn coverage(&self, nslc: &Nslc, t0: Epoch, t1: Epoch, now: Epoch) -> Vec<CoverageSpan> {
        let Some(end) = query_end(t0, t1, now) else {
            return Vec::new();
        };
        let mut cuts = vec![t0, end];
        let mut held = Vec::new();
        let mut quiet = false;
        if let Some(ch) = self.channels.get(nslc) {
            held = held_intervals(&ch.buffer);
            quiet = ch.is_quiet(&held, now, &self.policy);
            if quiet {
                push_cut(&mut cuts, now - self.policy.empty_near_secs, t0, end);
            }
            for iv in &held {
                push_cut(&mut cuts, iv.t0, t0, end);
                push_cut(&mut cuts, iv.t1, t0, end);
            }
            for entry in &ch.ledger {
                push_cut(&mut cuts, entry.t0, t0, end);
                push_cut(&mut cuts, entry.t1, t0, end);
            }
        }
        if self.live.contains(nslc) {
            push_cut(&mut cuts, now - self.policy.live_grace_secs, t0, end);
        }
        dedup_cuts(&mut cuts);
        let mut spans: Vec<CoverageSpan> = Vec::new();
        for pair in cuts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b - a <= EPS {
                continue;
            }
            let state = self.state_at(nslc, &held, quiet, (a + b) * 0.5, end, now);
            if let Some(last) = spans.last_mut()
                && last.state == state
                && (last.t1 - a).abs() <= EPS
            {
                last.t1 = b;
            } else {
                spans.push(CoverageSpan {
                    t0: a,
                    t1: b,
                    state,
                });
            }
        }
        spans
    }

    pub fn next_requests(&mut self, now: Epoch, limits: &FetchLimits) -> Vec<FetchRequest> {
        if !now.is_finite() || limits.max_in_flight == 0 {
            return Vec::new();
        }
        self.policy = limits.clone();
        let slots = limits.max_in_flight.saturating_sub(self.inflight.len());
        if slots == 0 {
            return Vec::new();
        }
        let max_channels = limits.max_channels.max(1);
        let windows = self.visible.clone();
        let mut pieces = Vec::new();
        for window in &windows {
            for piece in self.wanted_pieces(window, now, limits) {
                pieces.push((piece.t0, piece.t1, window.nslc.clone()));
            }
        }
        pieces.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then(b.0.total_cmp(&a.0))
                .then(a.2.cmp(&b.2))
        });
        let mut chosen: Vec<(f64, f64, Nslc)> = Vec::new();
        for (t0, t1, nslc) in pieces {
            let overlaps = chosen
                .iter()
                .any(|(a0, a1, n)| n == &nslc && t0 < *a1 - EPS && *a0 < t1 - EPS);
            if !overlaps {
                chosen.push((t0, t1, nslc));
            }
        }
        let mut groups: BTreeMap<(i64, i64), (f64, f64, Vec<Nslc>)> = BTreeMap::new();
        for (t0, t1, nslc) in chosen {
            let key = (quantize(t0), quantize(t1));
            let entry = groups.entry(key).or_insert((t0, t1, Vec::new()));
            if !entry.2.iter().any(|n| n == &nslc) {
                entry.2.push(nslc);
            }
        }
        let mut ordered: Vec<(f64, f64, Vec<Nslc>)> = groups.into_values().collect();
        ordered.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.total_cmp(&a.0)));

        let mut issued = Vec::new();
        for (t0, t1, mut nslcs) in ordered {
            if issued.len() >= slots {
                break;
            }
            nslcs.sort();
            for batch in nslcs.chunks(max_channels) {
                if issued.len() >= slots {
                    break;
                }
                let Some(iv) = Iv::new(t0, t1) else {
                    continue;
                };
                let id = self.next_id;
                self.next_id += 1;
                let nslcs = batch.to_vec();
                for nslc in &nslcs {
                    self.channel_mut(nslc).paint(iv, Kind::Requested { id });
                }
                self.inflight.insert(
                    id,
                    Inflight {
                        t0,
                        t1,
                        nslcs: nslcs.clone(),
                    },
                );
                issued.push(FetchRequest { id, nslcs, t0, t1 });
            }
        }
        issued
    }

    /// Whether the archive still owes this channel part of `[t0, t1]`: a read
    /// for it is in flight, or a visible window has a hole there that
    /// [`Self::next_requests`] would ask for (the same chunks, minimum hole,
    /// live grace and ledger rules, with the current policy).
    ///
    /// Held time, settled empties (a near-now empty included until it
    /// expires), failures waiting out their backoff, a live tail inside the
    /// grace period, and time no visible window covers are not owed: nothing
    /// is going to fill them now. Jobs that wait on data poll this, so it
    /// becomes `false` exactly when the scheduler has nothing left to fetch.
    /// The visible windows must have been set at this same `now`: a window
    /// that follows now ends there, and only then is its tail live latency.
    pub fn archive_pending(&self, nslc: &Nslc, t0: Epoch, t1: Epoch, now: Epoch) -> bool {
        if self.offline {
            return false;
        }
        let Some(end) = query_end(t0, t1, now) else {
            return false;
        };
        let overlaps = |a: Epoch, b: Epoch| a < end - EPS && b > t0 + EPS;
        let in_flight = self
            .inflight
            .values()
            .any(|req| overlaps(req.t0, req.t1) && req.nslcs.iter().any(|n| n == nslc));
        if in_flight {
            return true;
        }
        if self.policy.max_in_flight == 0 {
            return false;
        }
        self.visible
            .iter()
            .filter(|window| &window.nslc == nslc)
            .any(|window| {
                self.wanted_pieces(window, now, &self.policy)
                    .iter()
                    .any(|piece| overlaps(piece.t0, piece.t1))
            })
    }

    /// Whether the archive would owe this channel part of `[t0, t1]` if a
    /// visible window covered exactly that span: a read for it is in
    /// flight, or [`Self::next_requests`] would ask for a piece of it (the
    /// rules of [`Self::archive_pending`]; a span ending after `now` is
    /// treated as a window that follows now). What a job about to load the
    /// span would wait for. Never offline.
    pub fn would_fetch(&self, nslc: &Nslc, t0: Epoch, t1: Epoch, now: Epoch) -> bool {
        if self.offline {
            return false;
        }
        let Some(end) = query_end(t0, t1, now) else {
            return false;
        };
        let in_flight = self.inflight.values().any(|req| {
            req.t0 < end - EPS && req.t1 > t0 + EPS && req.nslcs.iter().any(|n| n == nslc)
        });
        if in_flight {
            return true;
        }
        if self.policy.max_in_flight == 0 {
            return false;
        }
        let window = VisibleWindow {
            viewer: ViewerId::new(),
            nslc: nslc.clone(),
            t0,
            t1,
        };
        !self.wanted_pieces(&window, now, &self.policy).is_empty()
    }

    /// The chunks of `window` the scheduler would request, before the
    /// in-flight limit and the per-call de-duplication.
    fn wanted_pieces(&self, window: &VisibleWindow, now: Epoch, limits: &FetchLimits) -> Vec<Iv> {
        let mut pieces = Vec::new();
        for hole in self.requestable_holes(&window.nslc, window.t0, window.t1, now, limits) {
            for piece in chunk_hole(hole, limits.chunk_secs) {
                if piece.len() + EPS >= limits.min_hole_secs {
                    pieces.push(piece);
                }
            }
        }
        pieces
    }

    pub fn apply_fetch_reply(&mut self, request_id: u64, traces: Vec<Trace>, now: Epoch) {
        let Some(req) = self.inflight.remove(&request_id) else {
            for trace in traces {
                self.ingest(trace);
            }
            return;
        };
        let Some(asked) = Iv::new(req.t0, req.t1) else {
            for trace in traces {
                self.ingest(trace);
            }
            return;
        };
        let mut delivered: BTreeMap<Nslc, Vec<Iv>> = BTreeMap::new();
        for trace in traces {
            if let Some(clipped) = clip_trace(&trace, asked) {
                delivered.entry(clipped.nslc.clone()).or_default().push(Iv {
                    t0: clipped.start,
                    t1: clipped.end_exclusive(),
                });
            }
            self.ingest(trace);
        }
        let limits = self.policy.clone();
        for nslc in &req.nslcs {
            let got = delivered.get(nslc).cloned().unwrap_or_default();
            let mut uncovered = subtract_all(vec![asked], &got);
            if let Some(ch) = self.channels.get(nslc) {
                uncovered = subtract_all(uncovered, &held_intervals(&ch.buffer));
            }
            let ch = self.channel_mut(nslc);
            if let Some(iv) = Iv::new(req.t0, req.t1) {
                // Drop the in-flight mark even where the reply and the buffer
                // already account for the time.
                ch.clear_overlap(iv);
            }
            for hole in uncovered {
                ch.paint_empty(hole, now, &limits);
            }
            self.attempts
                .remove(&(nslc.clone(), quantize(req.t0), quantize(req.t1)));
        }
    }

    pub fn fetch_finished(&mut self, id: u64, result: Result<(), FetchError>, now: Epoch) {
        match result {
            Ok(()) => {
                if self.inflight.contains_key(&id) {
                    self.apply_fetch_reply(id, Vec::new(), now);
                }
            }
            Err(FetchError) => {
                let Some(req) = self.inflight.remove(&id) else {
                    return;
                };
                let limits = self.policy.clone();
                for nslc in req.nslcs {
                    let key = (nslc.clone(), quantize(req.t0), quantize(req.t1));
                    let prev = self.attempts.get(&key).copied().unwrap_or(0);
                    let delay = backoff_delay(prev, &limits);
                    self.attempts.insert(key, prev.saturating_add(1));
                    let held = self
                        .channels
                        .get(&nslc)
                        .map(|ch| held_intervals(&ch.buffer))
                        .unwrap_or_default();
                    let uncovered =
                        subtract_all(Iv::new(req.t0, req.t1).into_iter().collect(), &held);
                    let ch = self.channel_mut(&nslc);
                    if let Some(iv) = Iv::new(req.t0, req.t1) {
                        ch.clear_overlap(iv);
                    }
                    for hole in uncovered {
                        ch.paint(
                            hole,
                            Kind::Failed {
                                retry_at: now + delay,
                                attempt: prev.saturating_add(1),
                            },
                        );
                    }
                }
            }
        }
    }

    /// Drops the oldest samples that are outside every visible window and outside
    /// the live grace tail, until the store is within `byte_budget`. Visible
    /// samples and that live tail stay even when they already exceed the budget.
    pub fn evict(&mut self, byte_budget: usize, now: Epoch) {
        if self.offline || self.stored_bytes() <= byte_budget {
            return;
        }
        let mut pieces = Vec::new();
        let nslcs: Vec<Nslc> = self.channels.keys().cloned().collect();
        for nslc in nslcs {
            let protected = self.protected_intervals(&nslc, now);
            let Some(ch) = self.channels.get(&nslc) else {
                continue;
            };
            for seg in ch.buffer.segments() {
                let Some(seg_iv) = Iv::new(seg.start, seg.end_exclusive()) else {
                    continue;
                };
                for iv in subtract_all(vec![seg_iv], &protected) {
                    let (samples, first) = sample_run(seg, iv);
                    if samples > 0 {
                        pieces.push((first, nslc.clone(), iv, samples, seg.rate));
                    }
                }
            }
        }
        pieces.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut over = self.stored_bytes().saturating_sub(byte_budget);
        let mut drops: BTreeMap<Nslc, Vec<Iv>> = BTreeMap::new();
        for (first, nslc, iv, samples, rate) in pieces {
            if over == 0 {
                break;
            }
            let bytes = samples * SAMPLE_BYTES;
            if bytes <= over {
                drops.entry(nslc).or_default().push(iv);
                over -= bytes;
            } else {
                let drop_samples = over.div_ceil(SAMPLE_BYTES).min(samples);
                let prefix_end = first + drop_samples as f64 / rate;
                if let Some(prefix) = Iv::new(iv.t0, prefix_end.min(iv.t1)) {
                    drops.entry(nslc).or_default().push(prefix);
                }
                over = 0;
            }
        }
        for (nslc, ivs) in drops {
            self.drop_ranges(&nslc, &ivs);
        }
    }

    fn ingest(&mut self, trace: Trace) {
        let _ = self.ingest_dedup(trace);
    }

    fn ingest_dedup(&mut self, trace: Trace) -> Vec<Trace> {
        if trace.data.is_empty()
            || !trace.rate.is_finite()
            || trace.rate <= 0.0
            || !trace.start.is_finite()
        {
            return Vec::new();
        }
        let nslc = trace.nslc.clone();
        let Some(iv) = Iv::new(trace.start, trace.end_exclusive()) else {
            return Vec::new();
        };
        let ch = self.channel_mut(&nslc);
        let accepted = ch.buffer.insert_dedup(trace);
        if !accepted.is_empty() {
            ch.clear_overlap(iv);
        }
        accepted
    }

    fn channel_mut(&mut self, nslc: &Nslc) -> &mut Channel {
        self.channels
            .entry(nslc.clone())
            .or_insert_with(Channel::new)
    }

    /// The state at `t`; `held` is [`held_intervals`] of the channel's buffer,
    /// `quiet` is [`Channel::is_quiet`].
    fn state_at(
        &self,
        nslc: &Nslc,
        held: &[Iv],
        quiet: bool,
        t: Epoch,
        end: Epoch,
        now: Epoch,
    ) -> Coverage {
        let Some(ch) = self.channels.get(nslc) else {
            return self.tail_or_unknown(nslc, t, end, now, false);
        };
        if held.iter().any(|iv| iv.contains(t)) {
            return Coverage::Held;
        }
        // A silent station's recent minutes are no data, whatever is in
        // flight: a recheck, the next slice of the edge, or the live grace
        // period. Drawing those as loading made the row blink each poll.
        // A failed read still shows.
        let quiet_here = quiet && t >= now - self.policy.empty_near_secs;
        for entry in &ch.ledger {
            let Some(iv) = entry.iv() else {
                continue;
            };
            if !iv.contains(t) {
                continue;
            }
            match entry.kind {
                Kind::Requested { .. } if quiet_here => return Coverage::Empty,
                Kind::Requested { .. } => return Coverage::Loading,
                Kind::Failed { .. } => return Coverage::Failed,
                Kind::Empty { .. } => {
                    // A near-now empty is the archive lag, not a confirmed gap,
                    // but only on a channel that has had samples in that same
                    // window. A station that went quiet earlier (nothing held
                    // since) has no data, and drawing it as loading would hatch
                    // the recent minutes of a dead station for ever.
                    // `empty_expired` still rechecks the window either way.
                    let near = now - self.policy.empty_near_secs;
                    if entry.t1 >= near && held.iter().any(|iv| iv.t1 >= near) {
                        return Coverage::Loading;
                    }
                    return Coverage::Empty;
                }
            }
        }
        let held_between = ch
            .buffer
            .segments()
            .iter()
            .any(|seg| seg.start < end - EPS && seg.end_exclusive() > t + EPS);
        if quiet_here {
            return Coverage::Empty;
        }
        self.tail_or_unknown(nslc, t, end, now, held_between)
    }

    fn tail_or_unknown(
        &self,
        nslc: &Nslc,
        t: Epoch,
        end: Epoch,
        now: Epoch,
        held_between: bool,
    ) -> Coverage {
        // `end` is `min(query end, now)`, so it equals `now` when the query reaches now.
        let query_reaches_now = (end - now).abs() <= 1e-3;
        if self.live.contains(nslc)
            && query_reaches_now
            && !held_between
            && t >= now - self.policy.live_grace_secs
            && t < end
        {
            return Coverage::AwaitingLive;
        }
        Coverage::Unknown
    }

    fn requestable_holes(
        &self,
        nslc: &Nslc,
        t0: Epoch,
        t1: Epoch,
        now: Epoch,
        limits: &FetchLimits,
    ) -> Vec<Iv> {
        let Some(end) = query_end(t0, t1, now) else {
            return Vec::new();
        };
        let Some(span) = Iv::new(t0, end) else {
            return Vec::new();
        };
        let mut blocked = Vec::new();
        let mut non_held_blocked = Vec::new();
        let mut quiet = false;
        if let Some(ch) = self.channels.get(nslc) {
            let held = held_intervals(&ch.buffer);
            quiet = ch.is_quiet(&held, now, limits);
            blocked.extend(held);
            for entry in &ch.ledger {
                if entry.blocks(now, limits)
                    && let Some(iv) = entry.iv()
                {
                    blocked.push(iv);
                    non_held_blocked.push(iv);
                }
            }
        }
        for req in self.inflight.values() {
            if req.nslcs.iter().any(|n| n == nslc)
                && let Some(iv) = Iv::new(req.t0, req.t1)
            {
                blocked.push(iv);
                non_held_blocked.push(iv);
            }
        }
        let mut holes = subtract_all(vec![span], &blocked);
        let live_tail = self.live.contains(nslc) && t1 >= now - 1e-3;
        if live_tail {
            let grace = Iv {
                t0: now - limits.live_grace_secs,
                t1: now,
            };
            non_held_blocked.push(grace);
            holes = holes
                .into_iter()
                .flat_map(|hole| {
                    if (hole.t1 - end).abs() <= 1e-3 {
                        subtract_one(hole, grace)
                    } else {
                        vec![hole]
                    }
                })
                .collect();
        }
        let mut holes = coalesce_hole_clusters(holes, &non_held_blocked, limits.min_hole_secs);
        if quiet {
            // A silent station's edge grows a second at a time. Ask for it
            // with the next recheck of the run behind it (one TTL), not in
            // two-second slices.
            let edge = if live_tail {
                now - limits.live_grace_secs
            } else {
                end
            };
            holes.retain(|h| h.t1 < edge - 1e-3 || h.len() + EPS >= limits.empty_ttl_secs);
        }
        holes
    }

    fn protected_intervals(&self, nslc: &Nslc, now: Epoch) -> Vec<Iv> {
        let mut ivs = Vec::new();
        for window in &self.visible {
            if &window.nslc == nslc
                && let Some(iv) = Iv::new(window.t0, window.t1)
            {
                ivs.push(iv);
            }
        }
        let keep = self.policy.live_grace_secs.max(self.monitor_keep_secs);
        if self.live.contains(nslc)
            && let Some(iv) = Iv::new(now - keep, now)
        {
            ivs.push(iv);
        }
        merge_touching(ivs)
    }

    fn drop_ranges(&mut self, nslc: &Nslc, drops: &[Iv]) {
        let Some(ch) = self.channels.get_mut(nslc) else {
            return;
        };
        let mut pieces = Vec::new();
        for seg in ch.buffer.segments() {
            let Some(seg_iv) = Iv::new(seg.start, seg.end_exclusive()) else {
                continue;
            };
            for kept in subtract_all(vec![seg_iv], drops) {
                if let Some(piece) = slice_half_open(seg, kept) {
                    pieces.push(piece);
                }
            }
        }
        // The buffer stays, so its version goes on and never comes back to
        // one that a view has drawn.
        ch.buffer.clear();
        for piece in pieces {
            ch.buffer.insert(piece);
        }
        ch.shortened_at = ch.buffer.version();
    }
}

fn coalesce_hole_clusters(holes: Vec<Iv>, non_held_blocked: &[Iv], min_hole_secs: f64) -> Vec<Iv> {
    if holes.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cluster_start = holes[0].t0;
    let mut cluster_end = holes[0].t1;
    let mut cluster_missing = holes[0].len();
    for hole in holes.into_iter().skip(1) {
        let gap = hole.t0 - cluster_end;
        let bridge_blocked = non_held_blocked
            .iter()
            .any(|b| b.t0 < hole.t0 - EPS && b.t1 > cluster_end + EPS);
        if gap <= CLUSTER_BRIDGE_SECS + EPS && !bridge_blocked {
            cluster_end = hole.t1;
            cluster_missing += hole.len();
        } else {
            if cluster_missing + EPS >= min_hole_secs {
                out.push(Iv {
                    t0: cluster_start,
                    t1: cluster_end,
                });
            }
            cluster_start = hole.t0;
            cluster_end = hole.t1;
            cluster_missing = hole.len();
        }
    }
    if cluster_missing + EPS >= min_hole_secs {
        out.push(Iv {
            t0: cluster_start,
            t1: cluster_end,
        });
    }
    out
}

fn query_end(t0: Epoch, t1: Epoch, now: Epoch) -> Option<f64> {
    if !t0.is_finite() || !t1.is_finite() || !now.is_finite() {
        return None;
    }
    let end = t1.min(now);
    if end - t0 > EPS { Some(end) } else { None }
}

fn push_cut(cuts: &mut Vec<f64>, t: f64, t0: f64, end: f64) {
    if t.is_finite() && t > t0 && t < end {
        cuts.push(t);
    }
}

fn dedup_cuts(cuts: &mut Vec<f64>) {
    cuts.sort_by(f64::total_cmp);
    let mut out = Vec::new();
    for t in cuts.drain(..) {
        if out.last().is_none_or(|prev: &f64| t - *prev > 1e-7) {
            out.push(t);
        }
    }
    *cuts = out;
}

/// The time `buffer` holds, in order: each segment's `[start, end_exclusive)`,
/// joined with the next one across a clock tear ([`Trace::joins_across_tear`]).
/// Only missing samples (a seam of one sample interval or more) split it, so
/// the scheduler never asks for a tear and coverage never shows one as a gap.
fn held_intervals(buffer: &TraceBuffer) -> Vec<Iv> {
    let mut out: Vec<Iv> = Vec::new();
    let mut prev: Option<&Trace> = None;
    for seg in buffer.segments() {
        let Some(iv) = Iv::new(seg.start, seg.end_exclusive()) else {
            continue;
        };
        match out.last_mut() {
            Some(last) if prev.is_some_and(|p| p.joins_across_tear(seg)) => {
                last.t1 = last.t1.max(iv.t1);
            }
            _ => out.push(iv),
        }
        prev = Some(seg);
    }
    out
}

fn clip_trace(trace: &Trace, window: Iv) -> Option<Trace> {
    slice_half_open(trace, window)
}

fn slice_half_open(trace: &Trace, iv: Iv) -> Option<Trace> {
    let within = |&i: &usize| {
        let ts = trace.time_at(i);
        ts >= iv.t0 - EPS && ts < iv.t1 - EPS
    };
    // The times only grow, so the samples within are one run.
    let first = (0..trace.len()).find(within)?;
    let last = (first..trace.len()).rfind(within)?;
    let data = trace.data.read(first..last + 1).into_owned();
    let start = trace.time_at(first);
    Some(Trace::new(trace.nslc.clone(), start, trace.rate, data))
}

fn sample_run(seg: &Trace, iv: Iv) -> (usize, f64) {
    let mut count = 0usize;
    let mut first = iv.t0;
    for i in 0..seg.len() {
        let ts = seg.time_at(i);
        if ts >= iv.t0 - EPS && ts < iv.t1 - EPS {
            if count == 0 {
                first = ts;
            }
            count += 1;
        }
    }
    (count, first)
}

fn chunk_hole(hole: Iv, chunk: f64) -> Vec<Iv> {
    if !chunk.is_finite() || chunk <= EPS {
        return vec![hole];
    }
    let first = (hole.t0 / chunk).floor() as i64;
    let mut out = Vec::new();
    for k in first..first.saturating_add(100_000) {
        let a = k as f64 * chunk;
        if a >= hole.t1 - EPS {
            break;
        }
        let b = a + chunk;
        if let Some(iv) = Iv::new(a.max(hole.t0), b.min(hole.t1)) {
            out.push(iv);
        }
    }
    out
}

fn backoff_delay(previous_failures: u32, limits: &FetchLimits) -> f64 {
    let shift = previous_failures.min(16);
    let raw = limits.backoff_initial_secs * 2f64.powi(shift as i32);
    if raw.is_finite() {
        raw.min(limits.backoff_max_secs)
    } else {
        limits.backoff_max_secs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(name: &str) -> Nslc {
        Nslc::new("TW", "TEST", "", name)
    }

    fn ones(nslc: Nslc, t0: f64, t1: f64) -> Trace {
        let n = (t1 - t0).round().max(0.0) as usize;
        Trace::new(nslc, t0, 1.0, vec![1.0; n])
    }

    fn window(viewer: &str, nslc: Nslc, t0: f64, t1: f64) -> VisibleWindow {
        VisibleWindow {
            viewer: viewer.to_string(),
            nslc,
            t0,
            t1,
        }
    }

    fn limits_cap(in_flight: usize, channels: usize) -> FetchLimits {
        FetchLimits {
            max_in_flight: in_flight,
            max_channels: channels,
            ..FetchLimits::default()
        }
    }

    fn assert_partition(spans: &[CoverageSpan], t0: f64, end: f64) {
        assert!(!spans.is_empty(), "expected a partition of [{t0}, {end}]");
        assert!((spans[0].t0 - t0).abs() < 1e-4, "start {:?}", spans.first());
        assert!(
            (spans.last().unwrap().t1 - end).abs() < 1e-4,
            "end {:?}",
            spans.last()
        );
        for pair in spans.windows(2) {
            assert!(
                (pair[0].t1 - pair[1].t0).abs() < 1e-4,
                "gap or overlap between {pair:?}"
            );
            assert!(pair[0].t1 > pair[0].t0 + 1e-9);
        }
        assert!(spans.last().unwrap().t1 > spans.last().unwrap().t0);
    }

    fn assert_held_matches_buffer(store: &ChannelStore, nslc: &Nslc, t0: f64, t1: f64, now: f64) {
        let end = t1.min(now);
        let spans = store.coverage(nslc, t0, t1, now);
        if end - t0 <= EPS {
            assert!(spans.is_empty());
            return;
        }
        assert_partition(&spans, t0, end);
        let Some(buffer) = store.buffer(nslc) else {
            assert!(spans.iter().all(|s| s.state != Coverage::Held));
            return;
        };
        for seg in buffer.segments() {
            for i in 0..seg.len() {
                let ts = seg.time_at(i);
                if ts < t0 || ts >= end {
                    continue;
                }
                let span = spans
                    .iter()
                    .find(|s| ts >= s.t0 - 1e-6 && ts < s.t1 - 1e-6)
                    .unwrap_or_else(|| panic!("sample {ts} not in {spans:?}"));
                assert_eq!(
                    span.state,
                    Coverage::Held,
                    "sample at {ts} lies in {:?}",
                    span.state
                );
            }
        }
        for span in spans.iter().filter(|s| s.state == Coverage::Held) {
            let overlaps = buffer.segments().iter().any(|seg| {
                !seg.is_empty()
                    && seg.start < span.t1 - 1e-6
                    && seg.end_exclusive() > span.t0 + 1e-9
            });
            assert!(
                overlaps,
                "held span [{}, {}] has no samples",
                span.t0, span.t1
            );
        }
    }

    fn fill_reply(req: &FetchRequest) -> Vec<Trace> {
        req.nslcs
            .iter()
            .map(|nslc| ones(nslc.clone(), req.t0, req.t1))
            .collect()
    }

    #[test]
    fn live_history_across_one_window_is_entirely_held() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 2_000.0;
        store.set_live([z.clone()]);
        store.insert_live(ones(z.clone(), 1_000.0, 1_060.0), now);
        store.set_visible(vec![window("wave", z.clone(), 800.0, 1_060.0)]);
        let limits = FetchLimits::default();
        let reqs = store.next_requests(now, &limits);
        assert!(!reqs.is_empty(), "the older hole must be fetched");
        for req in reqs.iter().filter(|r| r.t1 <= 1_000.0 + EPS) {
            store.apply_fetch_reply(req.id, fill_reply(req), now);
        }
        // Anything left of the live trace still open gets one more pass.
        let more = store.next_requests(now, &limits);
        for req in &more {
            store.apply_fetch_reply(req.id, fill_reply(req), now);
        }
        assert!(store.next_requests(now, &limits).is_empty());
        let spans = store.coverage(&z, 800.0, 1_060.0, now);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].state, Coverage::Held);
        assert_eq!(store.buffer(&z).unwrap().segments().len(), 1);
        assert_held_matches_buffer(&store, &z, 800.0, 1_060.0, now);
    }

    #[test]
    fn coverage_matches_buffer_under_random_operations() {
        let mut rng = Lcg(0x51E1_5EED);
        let mut store = ChannelStore::new();
        let channels: Vec<Nslc> = (0..3).map(|i| ch(&format!("C{i}"))).collect();
        let limits = FetchLimits {
            max_in_flight: 4,
            max_channels: 3,
            ..FetchLimits::default()
        };
        let mut now = 5_000.0;
        let mut open: Vec<FetchRequest> = Vec::new();
        for step in 0..4_000 {
            match rng.pick(10) {
                0 | 1 => {
                    let nslc = channels[rng.pick(channels.len())].clone();
                    let t0 = rng.pick(4_000) as f64;
                    let len = 1 + rng.pick(40);
                    store.insert_live(ones(nslc, t0, t0 + len as f64), now);
                }
                2 => {
                    let n = 1 + rng.pick(4);
                    let mut windows = Vec::new();
                    for i in 0..n {
                        let nslc = channels[rng.pick(channels.len())].clone();
                        let t0 = rng.pick(4_500) as f64;
                        let len = 30 + rng.pick(800);
                        windows.push(window(&format!("v{i}"), nslc, t0, t0 + len as f64));
                    }
                    store.set_visible(windows);
                }
                3 => {
                    let n = rng.pick(channels.len() + 1);
                    let mut live = Vec::new();
                    for _ in 0..n {
                        live.push(channels[rng.pick(channels.len())].clone());
                    }
                    store.set_live(live);
                }
                4 | 5 => {
                    open.extend(store.next_requests(now, &limits));
                }
                6 if !open.is_empty() => {
                    let req = open.remove(rng.pick(open.len()));
                    match rng.pick(4) {
                        0 => store.apply_fetch_reply(req.id, fill_reply(&req), now),
                        1 => {
                            let mut traces = fill_reply(&req);
                            if let Some(tr) = traces.first_mut() {
                                let mid = (req.t0 + req.t1) * 0.5;
                                *tr = ones(tr.nslc.clone(), req.t0, mid);
                            }
                            if traces.len() > 1 {
                                traces.pop();
                            }
                            store.apply_fetch_reply(req.id, traces, now);
                        }
                        2 => store.apply_fetch_reply(req.id, Vec::new(), now),
                        _ => store.fetch_finished(req.id, Err(FetchError), now),
                    }
                }
                7 => {
                    let budget = rng.pick(2_000) * SAMPLE_BYTES;
                    store.evict(budget, now);
                }
                _ => {
                    now += 1.0 + rng.pick(30) as f64;
                }
            }
            let t0 = rng.pick(3_000) as f64;
            let t1 = t0 + 100.0 + rng.pick(1_000) as f64;
            for nslc in &channels {
                assert_held_matches_buffer(&store, nslc, t0, t1, now);
            }
            let _ = step;
        }
    }

    #[test]
    fn long_span_is_chunked_newest_first_and_fills() {
        let mut store = ChannelStore::new();
        let channels: Vec<Nslc> = (0..8).map(|i| ch(&format!("C{i}"))).collect();
        let now = 20_000.0;
        let start = now - (2.0 * 3600.0 + 52.0 * 60.0);
        let tail = now - 40.0;
        store.set_live(channels.clone());
        for nslc in &channels {
            store.insert_live(ones(nslc.clone(), tail, now), now);
        }
        store.set_visible(
            channels
                .iter()
                .map(|nslc| window("wave", nslc.clone(), start, now))
                .collect(),
        );
        let limits = limits_cap(4, 3);
        let first = store.next_requests(now, &limits);
        assert_eq!(first.len(), 4, "{first:?}");
        assert!(first.iter().all(|r| r.nslcs.len() <= 3));
        let newest = first.iter().map(|r| r.t1).fold(f64::MIN, f64::max);
        assert!(
            (newest - tail).abs() < 1e-6,
            "newest edge {newest} vs {tail}"
        );
        let covered: BTreeSet<_> = first
            .iter()
            .filter(|r| (r.t1 - newest).abs() < 1e-6)
            .flat_map(|r| r.nslcs.clone())
            .collect();
        assert_eq!(covered.len(), 8, "newest chunk must include every channel");
        assert!(store.next_requests(now, &limits).is_empty());
        for req in &first {
            assert!(req.t1 <= now + EPS);
            assert!(req.t1 <= tail + EPS);
        }
        let mut batch = first;
        for _ in 0..40 {
            for req in &batch {
                store.apply_fetch_reply(req.id, fill_reply(req), now);
            }
            batch = store.next_requests(now, &limits);
            if batch.is_empty() {
                break;
            }
            assert!(batch.len() <= 4);
        }
        assert!(batch.is_empty());
        for nslc in &channels {
            let spans = store.coverage(nslc, start, now, now);
            assert!(
                spans.iter().all(|s| s.state == Coverage::Held),
                "{nslc} {spans:?}"
            );
            assert_held_matches_buffer(&store, nslc, start, now, now);
        }
    }

    #[test]
    fn zoom_out_requests_only_the_new_span() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 4_000.0;
        store.set_visible(vec![window("wave", z.clone(), 2_000.0, now)]);
        let limits = limits_cap(20, 8);
        let first = store.next_requests(now, &limits);
        assert!(!first.is_empty());
        store.set_visible(vec![window("wave", z.clone(), 0.0, now)]);
        let more = store.next_requests(now, &limits);
        assert!(!more.is_empty());
        for req in &more {
            assert!(
                req.t1 <= 2_000.0 + EPS,
                "new request {req:?} re-enters the old window"
            );
            for prev in &first {
                let overlap = req.t0 < prev.t1 - EPS && prev.t0 < req.t1 - EPS;
                assert!(!overlap, "duplicate {req:?} vs {prev:?}");
            }
        }
    }

    #[test]
    fn pan_away_and_back_does_not_duplicate_inflight() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 3_000.0;
        let limits = limits_cap(4, 8);
        store.set_visible(vec![window("wave", z.clone(), 1_800.0, now)]);
        let first = store.next_requests(now, &limits);
        assert_eq!(first.len(), 2, "{first:?}");
        store.set_visible(vec![window("wave", z.clone(), 0.0, 600.0)]);
        store.set_visible(vec![window("wave", z, 1_800.0, now)]);
        let again = store.next_requests(now, &limits);
        for req in &again {
            for prev in &first {
                let overlap = req.t0 < prev.t1 - EPS && prev.t0 < req.t1 - EPS;
                assert!(!overlap, "duplicate {req:?} vs {prev:?}");
            }
        }
    }

    #[test]
    fn partial_reply_marks_the_other_half_empty() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 10_000.0;
        store.set_visible(vec![window("wave", z.clone(), 0.0, 600.0)]);
        let req = single(&mut store, now);
        assert!((req.t1 - req.t0 - 600.0).abs() < 1e-6);
        let mid = req.t0 + 300.0;
        store.apply_fetch_reply(req.id, vec![ones(z.clone(), req.t0, mid)], now);
        let spans = store.coverage(&z, req.t0, req.t1, now);
        assert!(
            spans
                .iter()
                .any(|s| s.state == Coverage::Held && s.t0 <= req.t0 + EPS && s.t1 >= mid - EPS)
        );
        assert!(spans.iter().any(|s| s.state == Coverage::Empty
            && s.t0 <= mid + EPS
            && (s.t1 - req.t1).abs() < 1e-3));
        assert!(
            spans
                .iter()
                .filter(|s| s.state == Coverage::Held)
                .all(|s| s.t1 <= mid + EPS)
        );
    }

    #[test]
    fn channel_missing_from_reply_is_empty() {
        let mut store = ChannelStore::new();
        let a = ch("BHZ");
        let b = ch("BHN");
        let now = 10_000.0;
        store.set_visible(vec![
            window("wave", a.clone(), 0.0, 600.0),
            window("wave", b.clone(), 0.0, 600.0),
        ]);
        let reqs = store.next_requests(now, &FetchLimits::default());
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].nslcs.len(), 2);
        store.apply_fetch_reply(reqs[0].id, vec![ones(a.clone(), 0.0, 600.0)], now);
        assert!(
            store
                .coverage(&a, 0.0, 600.0, now)
                .iter()
                .all(|s| s.state == Coverage::Held)
        );
        assert!(
            store
                .coverage(&b, 0.0, 600.0, now)
                .iter()
                .all(|s| s.state == Coverage::Empty)
        );
    }

    #[test]
    fn recent_empty_is_rerequested_after_one_minute() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 10_000.0;
        // A live channel: samples arrived after the hole.
        store.insert_live(ones(z.clone(), 9_600.0, 9_700.0), now);
        // One absolute 10-minute chunk whose end is still inside the 15-minute lag window.
        store.set_visible(vec![window("wave", z.clone(), 9_000.0, 9_600.0)]);
        let req = single(&mut store, now);
        store.apply_fetch_reply(req.id, Vec::new(), now);
        assert!(
            store
                .coverage(&z, req.t0, req.t1, now)
                .iter()
                .all(|s| s.state == Coverage::Loading),
            "a near-now empty is the archive lag, drawn as loading"
        );
        let limits = FetchLimits::default();
        assert!(store.next_requests(now + 59.0, &limits).is_empty());
        let again = store.next_requests(now + 60.0, &limits);
        assert!(!again.is_empty(), "near-now empty must be rechecked");
        assert!((again[0].t0 - req.t0).abs() < 1e-3);
    }

    #[test]
    fn near_now_empty_is_loading_and_older_empty_stays() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 20_000.0;
        let limits = FetchLimits::default();
        // The channel is alive: samples arrived after the hole, inside the window.
        store.insert_live(ones(z.clone(), 19_200.0, 19_500.0), now);
        // One absolute chunk whose end is still inside the 15-minute recheck window.
        store.set_visible(vec![window("wave", z.clone(), 18_600.0, 19_200.0)]);
        let near = single(&mut store, now);
        store.apply_fetch_reply(near.id, Vec::new(), now);
        assert!(now - near.t1 <= limits.empty_near_secs);
        assert!(
            store
                .coverage(&z, near.t0, near.t1, now)
                .iter()
                .all(|s| s.state == Coverage::Loading)
        );

        store.set_visible(vec![window("wave", z.clone(), 0.0, 600.0)]);
        let old = single(&mut store, now);
        store.apply_fetch_reply(old.id, Vec::new(), now);
        assert!(now - old.t1 > limits.empty_near_secs);
        assert!(
            store
                .coverage(&z, old.t0, old.t1, now)
                .iter()
                .all(|s| s.state == Coverage::Empty)
        );
        assert_held_matches_buffer(&store, &z, 0.0, 19_200.0, now);
    }

    #[test]
    fn near_now_empty_on_a_quiet_channel_is_empty_and_still_rechecked() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 20_000.0;
        let limits = FetchLimits::default();
        // The station went quiet long before the window: the last samples end
        // more than 15 minutes ago.
        store.insert_live(ones(z.clone(), 17_000.0, 18_000.0), now);
        store.set_visible(vec![window("wave", z.clone(), 18_600.0, 19_200.0)]);
        let near = single(&mut store, now);
        store.apply_fetch_reply(near.id, Vec::new(), now);
        assert!(now - near.t1 <= limits.empty_near_secs);
        assert!(
            store
                .coverage(&z, near.t0, near.t1, now)
                .iter()
                .all(|s| s.state == Coverage::Empty),
            "a dead station's recent minutes are no data, not loading"
        );

        // The window is still rechecked after the TTL, and data that turns up
        // fills it.
        let later = now + limits.empty_ttl_secs;
        let again = single(&mut store, later);
        assert_eq!((again.t0, again.t1), (near.t0, near.t1));
        store.apply_fetch_reply(again.id, vec![ones(z.clone(), near.t0, near.t1)], later);
        assert!(
            store
                .coverage(&z, near.t0, near.t1, later)
                .iter()
                .all(|s| s.state == Coverage::Held)
        );

        // A channel with nothing held at all is quiet too.
        let n = ch("BHN");
        store.set_visible(vec![window("wave", n.clone(), 18_600.0, 19_200.0)]);
        let none = single(&mut store, later);
        store.apply_fetch_reply(none.id, Vec::new(), later);
        assert!(
            store
                .coverage(&n, none.t0, none.t1, later)
                .iter()
                .all(|s| s.state == Coverage::Empty)
        );
    }

    /// Runs a live wall window over a channel that never sends: every poll
    /// re-requests what the scheduler wants and the archive answers "nothing"
    /// one second later. Returns the coverage of each second and how many
    /// requests went out.
    fn run_silent_wall(
        store: &mut ChannelStore,
        z: &Nslc,
        start: f64,
        secs: u32,
    ) -> (Vec<Vec<CoverageSpan>>, usize) {
        let limits = FetchLimits::default();
        let mut pending: Vec<(f64, u64)> = Vec::new();
        let mut frames = Vec::new();
        let mut asked = 0;
        for tick in 0..secs {
            let now = start + f64::from(tick);
            store.set_visible(vec![window("wall", z.clone(), now - 600.0, now)]);
            let (due, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|(at, _)| *at <= now);
            pending = rest;
            for (_, id) in due {
                store.apply_fetch_reply(id, Vec::new(), now);
            }
            for req in store.next_requests(now, &limits) {
                asked += 1;
                pending.push((now + 1.0, req.id));
            }
            frames.push(store.coverage(z, now - 600.0, now, now));
        }
        (frames, asked)
    }

    #[test]
    fn a_silent_live_station_is_one_steady_empty_span() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        store.set_live([z.clone()]);
        let start = 1_000_137.0;
        let (frames, asked) = run_silent_wall(&mut store, &z, start, 400);
        // Before the first answer the window is honestly loading.
        assert!(frames[0].iter().any(|s| s.state == Coverage::Loading));
        // From the first empty answer on, the whole window, live grace
        // period included, is one empty span every second: no loading
        // sliver at the edge, no recheck flashing, no awaiting-live tail.
        for (tick, spans) in frames.iter().enumerate().skip(1) {
            let now = start + tick as f64;
            assert_eq!(spans.len(), 1, "t+{tick}: {spans:?}");
            assert_eq!(spans[0].state, Coverage::Empty, "t+{tick}: {spans:?}");
            assert!((spans[0].t0 - (now - 600.0)).abs() < 1e-6 && (spans[0].t1 - now).abs() < 1e-6);
        }
        // The empties are rechecked as one run per TTL, and the edge joins
        // them: a few requests a minute, not one a second.
        assert!(asked <= 20, "{asked} requests in 400 s");
        assert!(asked >= 12, "{asked}: the window must still be rechecked");
    }

    #[test]
    fn a_failed_recheck_of_a_silent_station_still_shows() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let limits = FetchLimits::default();
        let now = 50_000.0;
        store.set_visible(vec![window("wall", z.clone(), now - 600.0, now)]);
        for req in store.next_requests(now, &limits) {
            store.apply_fetch_reply(req.id, Vec::new(), now);
        }
        let later = now + limits.empty_ttl_secs;
        store.set_visible(vec![window("wall", z.clone(), later - 600.0, later)]);
        let reqs = store.next_requests(later, &limits);
        assert!(!reqs.is_empty(), "the near-now empty is rechecked");
        assert!(
            store
                .coverage(&z, later - 600.0, later, later)
                .iter()
                .all(|s| s.state == Coverage::Empty),
            "a recheck in flight keeps the silent station's answer on screen"
        );
        for req in reqs {
            store.fetch_finished(req.id, Err(FetchError), later);
        }
        assert!(
            store
                .coverage(&z, later - 600.0, later, later)
                .iter()
                .any(|s| s.state == Coverage::Failed)
        );
    }

    #[test]
    fn a_silent_station_that_sends_again_is_live_again() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        store.set_live([z.clone()]);
        let start = 2_000_000.0;
        run_silent_wall(&mut store, &z, start, 120);
        let now = start + 120.0;
        store.insert_live(ones(z.clone(), now - 10.0, now - 2.0), now);
        let spans = store.coverage(&z, now - 600.0, now, now);
        assert!(
            spans
                .iter()
                .any(|s| s.state == Coverage::Held && (s.t1 - (now - 2.0)).abs() < 1e-6),
            "{spans:?}"
        );
        // Alive again: the empties just behind the new samples may be the
        // archive lag, and the newest seconds wait for live packets.
        assert!(
            spans.iter().any(|s| s.state == Coverage::Loading),
            "{spans:?}"
        );
        assert_eq!(
            spans.last().map(|s| s.state),
            Some(Coverage::AwaitingLive),
            "{spans:?}"
        );
    }

    #[test]
    fn old_empty_lasts_the_session() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 100_000.0;
        store.set_visible(vec![window("wave", z.clone(), 0.0, 600.0)]);
        let req = single(&mut store, now);
        store.apply_fetch_reply(req.id, Vec::new(), now);
        let limits = FetchLimits::default();
        assert!(store.next_requests(now + 86_400.0, &limits).is_empty());
        assert!(
            store
                .coverage(&z, 0.0, 600.0, now + 86_400.0)
                .iter()
                .all(|s| s.state == Coverage::Empty)
        );
    }

    #[test]
    fn failure_backs_off_then_retries_and_fills() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 50_000.0;
        store.set_visible(vec![window("wave", z.clone(), 0.0, 600.0)]);
        let limits = FetchLimits::default();
        let req = single(&mut store, now);
        store.fetch_finished(req.id, Err(FetchError), now);
        assert!(store.next_requests(now + 4.9, &limits).is_empty());
        assert!(
            store
                .coverage(&z, 0.0, 600.0, now + 4.0)
                .iter()
                .all(|s| s.state == Coverage::Failed)
        );
        let retry = store.next_requests(now + 5.0, &limits);
        assert_eq!(retry.len(), 1);
        store.fetch_finished(retry[0].id, Err(FetchError), now + 5.0);
        assert!(store.next_requests(now + 5.0 + 9.9, &limits).is_empty());
        let third = store.next_requests(now + 5.0 + 10.0, &limits);
        assert_eq!(third.len(), 1);
        store.apply_fetch_reply(third[0].id, fill_reply(&third[0]), now + 15.0);
        assert!(
            store
                .coverage(&z, 0.0, 600.0, now + 15.0)
                .iter()
                .all(|s| s.state == Coverage::Held)
        );
    }

    #[test]
    fn live_tail_within_grace_is_awaiting_live() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 10_000.0;
        store.set_live([z.clone()]);
        store.insert_live(ones(z.clone(), now - 60.0, now - 30.0), now);
        store.set_visible(vec![window("wave", z.clone(), now - 500.0, now + 50.0)]);
        let spans = store.coverage(&z, now - 500.0, now + 50.0, now);
        assert!(spans.last().unwrap().t1 <= now + EPS);
        let tail = spans
            .iter()
            .find(|s| s.t0 <= now - 30.0 + EPS && s.t1 >= now - EPS)
            .unwrap();
        assert_eq!(tail.state, Coverage::AwaitingLive);
        let limits = FetchLimits::default();
        for req in store.next_requests(now, &limits) {
            assert!(
                req.t1 <= now - 30.0 + EPS,
                "requested the latency tail {req:?}"
            );
            assert!(req.t1 <= now + EPS);
        }
    }

    /// A window that straddles a chunk boundary is owed until both chunks
    /// have answered: one answered chunk is not the whole window.
    #[test]
    fn archive_pending_lasts_until_every_chunk_has_answered() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 100_000.0;
        let (t0, t1) = (5_970.0, 6_120.0);
        store.set_visible(vec![window("analyze", z.clone(), t0, t1)]);
        assert!(
            store.archive_pending(&z, t0, t1, now),
            "nothing requested yet"
        );
        let reqs = store.next_requests(now, &FetchLimits::default());
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        assert!(store.archive_pending(&z, t0, t1, now));
        let newer = reqs.iter().find(|req| req.t0 >= 6_000.0 - EPS).unwrap();
        let older = reqs.iter().find(|req| req.t1 <= 6_000.0 + EPS).unwrap();
        store.apply_fetch_reply(newer.id, vec![ones(z.clone(), 6_000.0, t1)], now);
        let spans = store.coverage(&z, t0, t1, now);
        assert!(spans.iter().any(|span| span.state == Coverage::Held));
        assert!(spans.iter().any(|span| span.state == Coverage::Loading));
        assert!(
            store.archive_pending(&z, t0, t1, now),
            "the older chunk is still in flight"
        );
        assert!(
            !store.archive_pending(&z, 6_000.0, t1, now),
            "the answered part alone is not owed"
        );
        store.apply_fetch_reply(older.id, vec![ones(z.clone(), t0, 6_000.0)], now);
        assert!(!store.archive_pending(&z, t0, t1, now));
    }

    /// Settled empties, failures in backoff, a live tail inside the grace
    /// period, holes below the minimum, and time no window covers are not
    /// owed, so a job never waits on them.
    #[test]
    fn would_fetch_is_what_a_window_over_the_span_would_wait_for() {
        let limits = FetchLimits::default();
        let now = 100_000.0;
        let z = ch("BHZ");
        let mut store = ChannelStore::new();
        // Nothing held: a window over it would ask, though none does yet.
        assert!(store.would_fetch(&z, 1_000.0, 2_000.0, now));
        assert!(!store.archive_pending(&z, 1_000.0, 2_000.0, now));
        store.ingest(ones(z.clone(), 1_000.0, 2_000.0));
        assert!(!store.would_fetch(&z, 1_000.0, 2_000.0, now), "held");
        // A read in flight over part of it, then an empty answer.
        store.set_visible(vec![window("wave", z.clone(), 2_000.0, 2_600.0)]);
        let requests = store.next_requests(now, &limits);
        assert!(store.would_fetch(&z, 2_100.0, 2_200.0, now));
        for req in requests {
            store.apply_fetch_reply(req.id, Vec::new(), now);
        }
        assert!(
            !store.would_fetch(&z, 2_000.0, 2_600.0, now),
            "settled empty"
        );
        // What has not happened yet is not owed.
        assert!(!store.would_fetch(&z, now + 10.0, now + 100.0, now));
        // A live channel's tail inside the grace period is the stream's.
        let mut live = ChannelStore::new();
        live.set_live([z.clone()]);
        assert!(!live.would_fetch(&z, now - 100.0, now + 600.0, now));
        assert!(live.would_fetch(&z, now - 600.0, now + 600.0, now));
        let mut offline = ChannelStore::new();
        offline.set_offline(true);
        assert!(!offline.would_fetch(&z, 1_000.0, 2_000.0, now));
    }

    #[test]
    fn archive_pending_ignores_what_nothing_will_fetch() {
        let limits = FetchLimits::default();
        let now = 100_000.0;
        let z = ch("BHZ");

        let mut empty = ChannelStore::new();
        empty.set_visible(vec![window("analyze", z.clone(), 1_000.0, 1_100.0)]);
        let req = empty.next_requests(now, &limits).remove(0);
        empty.apply_fetch_reply(req.id, Vec::new(), now);
        assert!(!empty.archive_pending(&z, 1_000.0, 1_100.0, now));

        let mut lag = ChannelStore::new();
        // A live channel: samples arrived after the hole.
        lag.insert_live(ones(z.clone(), now - 300.0, now - 200.0), now);
        lag.set_visible(vec![window("analyze", z.clone(), now - 600.0, now - 300.0)]);
        for req in lag.next_requests(now, &limits) {
            lag.apply_fetch_reply(req.id, Vec::new(), now);
        }
        let spans = lag.coverage(&z, now - 600.0, now - 300.0, now);
        assert!(
            spans.iter().all(|span| span.state == Coverage::Loading),
            "a near-now empty draws as loading: {spans:?}"
        );
        assert!(
            !lag.archive_pending(&z, now - 600.0, now - 300.0, now),
            "but nothing is owed until it expires"
        );
        assert!(
            lag.archive_pending(&z, now - 600.0, now - 300.0, now + limits.empty_ttl_secs),
            "an expired near-now empty is asked again"
        );

        let mut failed = ChannelStore::new();
        failed.set_visible(vec![window("analyze", z.clone(), 1_000.0, 1_100.0)]);
        let req = failed.next_requests(now, &limits).remove(0);
        failed.fetch_finished(req.id, Err(FetchError), now);
        assert!(!failed.archive_pending(&z, 1_000.0, 1_100.0, now));
        assert!(failed.archive_pending(&z, 1_000.0, 1_100.0, now + limits.backoff_max_secs));

        let mut live = ChannelStore::new();
        live.set_live([z.clone()]);
        live.set_visible(vec![window("analyze", z.clone(), now - 150.0, now)]);
        assert!(!live.archive_pending(&z, now - 150.0, now, now));
        assert!(!live.archive_pending(&z, now - 150.0, now - 1.0, now));

        let mut tiny = ChannelStore::new();
        tiny.ingest(ones(z.clone(), 1_000.0, 1_099.0));
        tiny.set_visible(vec![window("analyze", z.clone(), 1_000.0, 1_100.0)]);
        assert!(!tiny.archive_pending(&z, 1_000.0, 1_100.0, now));

        let hidden = ChannelStore::new();
        assert!(!hidden.archive_pending(&z, 1_000.0, 1_100.0, now));
    }

    #[test]
    fn stalled_live_channel_is_fetched_beyond_grace() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 10_000.0;
        store.set_live([z.clone()]);
        store.set_visible(vec![window("wave", z.clone(), now - 400.0, now)]);
        let limits = FetchLimits::default();
        let reqs = store.next_requests(now, &limits);
        assert!(!reqs.is_empty());
        for req in &reqs {
            assert!(req.t1 <= now - 180.0 + EPS, "{req:?}");
            assert!(req.t0 >= now - 400.0 - EPS);
        }
        let spans = store.coverage(&z, now - 400.0, now, now);
        assert!(
            spans
                .iter()
                .any(|s| s.state == Coverage::AwaitingLive && s.t0 >= now - 180.0 - EPS)
        );
        assert!(spans.iter().any(|s| s.state == Coverage::Loading));
    }

    #[test]
    fn requests_never_pass_now() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 8_000.0;
        store.set_visible(vec![window("wave", z.clone(), now - 100.0, now + 5_000.0)]);
        for req in store.next_requests(now, &FetchLimits::default()) {
            assert!(req.t1 <= now + EPS, "{req:?}");
            assert!(req.t0 >= now - 100.0 - EPS);
        }
        let spans = store.coverage(&z, now - 100.0, now + 5_000.0, now);
        assert!((spans.last().unwrap().t1 - now).abs() < 1e-6);
    }

    #[test]
    fn short_hole_is_not_requested() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 1_000.0;
        store.insert_live(ones(z.clone(), 0.0, 10.0), now);
        store.insert_live(ones(z.clone(), 11.0, 20.0), now);
        store.set_visible(vec![window("wave", z.clone(), 0.0, 20.0)]);
        assert!(store.next_requests(now, &FetchLimits::default()).is_empty());
        let spans = store.coverage(&z, 0.0, 20.0, now);
        assert!(
            spans
                .iter()
                .any(|s| s.state == Coverage::Unknown && s.t1 - s.t0 < 2.0)
        );
    }

    /// 50 Hz: 1 000–1 010 s, then 10 s more stamped `extra` s after the
    /// count-based end.
    fn torn_store(z: &Nslc, extra: f64, now: f64) -> ChannelStore {
        let mut store = ChannelStore::new();
        store.insert_live(Trace::new(z.clone(), 1_000.0, 50.0, vec![1.0; 500]), now);
        let late = Trace::new(z.clone(), 1_010.0 + extra, 50.0, vec![2.0; 500]);
        store.insert_live(late, now);
        assert_eq!(store.buffer(z).unwrap().segments().len(), 2);
        store
    }

    #[test]
    fn a_clock_tear_is_held_and_a_missing_sample_is_a_gap() {
        let (z, now) = (ch("SHZ"), 2_000.0);
        // 0.55 sample late (the ET.TNN1 tear): one held span.
        let store = torn_store(&z, 0.011, now);
        let spans = store.coverage(&z, 1_000.0, 1_019.0, now);
        assert_eq!(
            spans,
            vec![CoverageSpan {
                t0: 1_000.0,
                t1: 1_019.0,
                state: Coverage::Held
            }]
        );
        assert_held_matches_buffer(&store, &z, 990.0, 1_030.0, now);

        // One sample missing, alone or with a 1 ms tear: held, gap, held.
        for extra in [0.02, 0.021] {
            let store = torn_store(&z, extra, now);
            let spans = store.coverage(&z, 1_000.0, 1_019.0, now);
            let states: Vec<Coverage> = spans.iter().map(|s| s.state).collect();
            assert_eq!(
                states,
                [Coverage::Held, Coverage::Unknown, Coverage::Held],
                "{extra}"
            );
            assert!((spans[1].t0 - 1_010.0).abs() < 1e-9);
            assert!((spans[1].t1 - (1_010.0 + extra)).abs() < 1e-9);
            assert_held_matches_buffer(&store, &z, 990.0, 1_030.0, now);
        }
    }

    #[test]
    fn a_clock_tear_does_not_add_to_a_short_hole() {
        // A 10 ms tear, 2 s of data, then a 1.995 s hole: together they would
        // pass the 2 s minimum, but the tear is not missing data.
        let mut store = ChannelStore::new();
        let z = ch("SHZ");
        let now = 3_000.0;
        store.insert_live(Trace::new(z.clone(), 1_000.0, 50.0, vec![1.0; 500]), now);
        store.insert_live(Trace::new(z.clone(), 1_010.011, 50.0, vec![1.0; 100]), now);
        store.insert_live(Trace::new(z.clone(), 1_014.006, 50.0, vec![1.0; 300]), now);
        assert_eq!(store.buffer(&z).unwrap().gaps().len(), 1);
        store.set_visible(vec![window("wave", z.clone(), 1_000.0, 1_020.0)]);
        assert!(store.next_requests(now, &FetchLimits::default()).is_empty());
        assert!(!store.archive_pending(&z, 1_000.0, 1_020.0, now));
    }

    #[test]
    fn clustered_short_holes_are_coalesced_and_requested() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 1_000.0;
        // Simulate intermittent 1s packets with 1s gaps over 20s (each hole < 2s
        // min_hole_secs individually, but 10s missing in aggregate).
        for i in 0..10 {
            let t0 = (i * 2) as f64;
            store.insert_live(ones(z.clone(), t0, t0 + 1.0), now);
        }
        store.insert_live(ones(z.clone(), 20.0, 30.0), now);
        store.set_visible(vec![window("wave", z.clone(), 0.0, 30.0)]);
        let reqs = store.next_requests(now, &FetchLimits::default());
        assert_eq!(reqs.len(), 1);
        assert!((reqs[0].t0 - 1.0).abs() < 1e-6);
        assert!((reqs[0].t1 - 20.0).abs() < 1e-6);

        // If the archive returns empty, each missing hole is marked Empty and
        // not re-requested on the next scheduler tick.
        store.apply_fetch_reply(reqs[0].id, Vec::new(), now);
        assert!(store.next_requests(now, &FetchLimits::default()).is_empty());
    }

    #[test]
    fn eviction_keeps_visible_and_live_tail_and_refetches() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 10_000.0;
        store.insert_live(ones(z.clone(), 0.0, 100.0), now);
        store.insert_live(ones(z.clone(), 1_000.0, 1_010.0), now);
        store.set_live([z.clone()]);
        store.insert_live(ones(z.clone(), now - 50.0, now), now);
        store.set_visible(vec![window("wave", z.clone(), 1_000.0, 1_010.0)]);
        let before = store.stored_bytes();
        assert!(before > 40);
        store.evict(40, now);
        let buf = store.buffer(&z).unwrap();
        assert!(buf.extract(1_000.0, 1_009.0).iter().any(|t| t.len() == 10));
        assert!(
            buf.extract(now - 50.0, now - 1.0)
                .iter()
                .any(|t| !t.is_empty())
        );
        assert!(buf.extract(0.0, 99.0).is_empty());
        store.set_visible(vec![window("wave", z.clone(), 0.0, 100.0)]);
        let reqs = store.next_requests(now, &FetchLimits::default());
        assert!(reqs.iter().any(|r| r.t0 < 100.0 && r.t1 > 0.0));
        for req in &reqs {
            store.apply_fetch_reply(req.id, fill_reply(req), now);
        }
        let rest = store.next_requests(now, &FetchLimits::default());
        for req in &rest {
            store.apply_fetch_reply(req.id, fill_reply(req), now);
        }
        assert!(
            store
                .coverage(&z, 0.0, 100.0, now)
                .iter()
                .all(|s| s.state == Coverage::Held)
        );
    }

    #[test]
    fn unknown_id_and_out_of_range_samples_do_not_invent_gaps() {
        let mut store = ChannelStore::new();
        let z = ch("BHZ");
        let now = 5_000.0;
        store.set_visible(vec![window("wave", z.clone(), 0.0, 600.0)]);
        let req = single(&mut store, now);
        let mut wide = ones(z.clone(), 0.0, 600.0);
        wide.data.extend(std::iter::repeat_n(1.0, 50));
        // The trace still starts at 0; extra samples extend it to 650.
        store.apply_fetch_reply(req.id, vec![wide], now);
        assert!(store.buffer(&z).unwrap().end().unwrap() > 600.0);
        let outside = store.coverage(&z, 600.0, 650.0, now);
        assert!(outside.iter().all(|s| s.state == Coverage::Held));
        store.apply_fetch_reply(req.id, vec![ones(z.clone(), 700.0, 710.0)], now);
        assert!(
            store
                .buffer(&z)
                .unwrap()
                .extract(700.0, 709.0)
                .iter()
                .any(|t| !t.is_empty())
        );
        assert!(
            store
                .coverage(&z, 710.0, 800.0, now)
                .iter()
                .all(|s| s.state != Coverage::Empty)
        );
        store.fetch_finished(999_999, Err(FetchError), now);
        assert_eq!(store.in_flight(), 0);
    }

    /// A view tells samples apart by buffer and version: an eviction moves
    /// the version on, and a dropped channel comes back as another buffer.
    #[test]
    fn a_buffer_and_its_version_stand_for_one_set_of_samples() {
        let mut store = ChannelStore::new();
        let (bhz, bhn) = (ch("BHZ"), ch("BHN"));
        let now = 20_000.0;
        assert_eq!(store.buffer_id(&bhz), None);
        for nslc in [&bhz, &bhn] {
            store.insert_live(ones(nslc.clone(), 0.0, 100.0), now);
        }
        let (z, n) = (store.buffer_id(&bhz), store.buffer_id(&bhn));
        assert!(z.is_some() && n.is_some() && z != n);

        // One insert before, one piece kept: as many inserts as a new buffer.
        let before = store.buffer(&bhn).unwrap().version();
        store.evict(150 * SAMPLE_BYTES, now);
        let buf = store.buffer(&bhn).unwrap();
        assert_eq!(buf.total_samples(), 50);
        assert!(buf.version() > before);
        assert_eq!(store.shortened_at(&bhn), buf.version());
        assert_eq!(store.shortened_at(&bhz), 0);
        assert_eq!(store.buffer_id(&bhn), n, "the same buffer, shorter");

        store.remove(&bhz);
        assert_eq!(store.buffer_id(&bhz), None);
        store.insert_live(ones(bhz.clone(), 0.0, 100.0), now);
        let back = store.buffer_id(&bhz);
        assert!(back.is_some() && back != z);
        store.clear();
        store.insert_live(ones(bhz.clone(), 0.0, 100.0), now);
        store.insert_live(ones(bhn.clone(), 0.0, 100.0), now);
        assert!(![z, n, back].contains(&store.buffer_id(&bhz)));
        assert!(![z, n, back].contains(&store.buffer_id(&bhn)));
    }

    #[test]
    fn monitor_keep_protects_live_horizontal_channels_from_eviction() {
        let mut store = ChannelStore::new();
        let bhn = ch("BHN");
        let now = 20_000.0;
        store.set_live([bhn.clone()]);
        store.set_monitor_keep(3_660.0);
        // Samples outside the 1-hour monitor window (old) and inside it (kept).
        store.insert_live(ones(bhn.clone(), now - 7_200.0, now - 7_100.0), now);
        store.insert_live(ones(bhn.clone(), now - 3_500.0, now - 3_400.0), now);
        store.insert_live(ones(bhn.clone(), now - 50.0, now), now);
        // No visible viewport includes BHN, yet evict must keep the 1-hour window.
        store.evict(40, now);
        let buf = store.buffer(&bhn).unwrap();
        assert!(
            buf.extract(now - 7_200.0, now - 7_101.0).is_empty(),
            "older than monitor_keep_secs is evicted"
        );
        assert!(
            buf.extract(now - 3_500.0, now - 3_401.0)
                .iter()
                .any(|t| !t.is_empty()),
            "inside monitor_keep_secs stays protected even off-viewport"
        );
        // Once the monitor stops, samples older than live_grace_secs can be evicted.
        store.set_monitor_keep(0.0);
        store.evict(40, now);
        let buf = store.buffer(&bhn).unwrap();
        assert!(
            buf.extract(now - 3_500.0, now - 3_401.0).is_empty(),
            "after monitor stops, off-viewport horizontal data can be evicted"
        );
    }

    #[test]
    fn reset_fetch_ledger_clears_failed_and_empty_but_keeps_waveforms() {
        let mut store = ChannelStore::new();
        let ch = Nslc::new("ET", "TAO1", "00", "EHZ");
        let now = 1_000.0;
        store.set_visible(vec![VisibleWindow {
            viewer: "wave".into(),
            nslc: ch.clone(),
            t0: 800.0,
            t1: 900.0,
        }]);
        store.insert_live(ones(ch.clone(), 860.0, 900.0), now);
        let req = single(&mut store, now);
        store.fetch_finished(req.id, Err(FetchError), now);
        // Backoff blocks immediate retry.
        assert!(
            store
                .next_requests(now + 1.0, &FetchLimits::default())
                .is_empty()
        );
        // Resetting the fetch ledger (e.g. on reconnect) unblocks the gap immediately
        // while keeping buffered live waveforms.
        store.reset_fetch_ledger();
        let retry = store.next_requests(now + 1.0, &FetchLimits::default());
        assert_eq!(retry.len(), 1);
        assert!(!store.buffer(&ch).unwrap().extract(860.0, 900.0).is_empty());
    }

    fn single(store: &mut ChannelStore, now: f64) -> FetchRequest {
        let reqs = store.next_requests(now, &FetchLimits::default());
        assert_eq!(reqs.len(), 1, "{reqs:?}");
        reqs.into_iter().next().unwrap()
    }

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
            self.0
        }

        fn pick(&mut self, n: usize) -> usize {
            debug_assert!(n > 0);
            (self.next() >> 33) as usize % n
        }
    }
}
