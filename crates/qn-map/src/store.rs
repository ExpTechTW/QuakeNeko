//! The CPU side of the tile caches: which tiles are loading, loaded, empty or
//! failed; asking for what the camera needs; choosing what to draw.
//!
//! A loaded tile is an [`Arc<TileData>`]: its geometry waits in `payload` until
//! the GPU renderer takes it (then only names stay on the CPU). When the GPU
//! gives a tile back under its budget it reports the tile's serial through
//! [`Feedback`], and the slot is dropped so the tile is asked for again (from
//! the in-memory bytes cache, the disk cache, then the network).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;

use crate::basemap::{self, BaseMesh};
use crate::camera::Camera;
use crate::fetch::{BytesCache, Fetched, Fetcher, TileLoader};
use crate::streets::{self, StreetMesh, StreetSymbol};
use crate::terrain::{self, Baked};
use crate::tiles::{self, Readiness, Source, TileId};

/// Seconds before a failed tile is asked for again (doubling per failure, capped).
const RETRY_BASE: f64 = 5.0;
const RETRY_MAX: f64 = 300.0;
/// A request with no answer for this long is forgotten and asked again.
const LOADING_TIMEOUT: f64 = 90.0;
/// Empty/failed slots kept before pruning the ones not in view.
const MAX_IDLE_SLOTS: usize = 4096;

static SERIAL: AtomicU64 = AtomicU64::new(1);

/// The geometry the GPU uploads.
#[derive(Debug)]
pub(crate) enum Payload {
    Base(BaseMesh),
    Streets(StreetMesh),
    Dem(Baked),
}

impl Payload {
    fn gpu_bytes(&self) -> u64 {
        match self {
            Payload::Base(m) => m.gpu_bytes(),
            Payload::Streets(m) => m.gpu_bytes(),
            Payload::Dem(b) => b.pixels.len() as u64,
        }
    }
}

/// One decoded tile.
#[derive(Debug)]
pub struct TileData {
    /// Its source.
    pub source: Source,
    /// Its address.
    pub id: TileId,
    /// Unique per decode: the GPU cache key.
    pub serial: u64,
    /// Tile extent (vector tiles), or the image size (DEM).
    pub extent: u32,
    /// Bytes its geometry takes on the GPU.
    pub gpu_bytes: u64,
    /// Street names (streets only).
    pub symbols: Vec<StreetSymbol>,
    pub(crate) payload: Mutex<Option<Payload>>,
    pub(crate) uploaded: AtomicBool,
}

impl TileData {
    fn new(
        source: Source,
        id: TileId,
        extent: u32,
        payload: Payload,
        symbols: Vec<StreetSymbol>,
    ) -> Self {
        Self {
            source,
            id,
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            extent,
            gpu_bytes: payload.gpu_bytes(),
            symbols,
            payload: Mutex::new(Some(payload)),
            uploaded: AtomicBool::new(false),
        }
    }

    /// Takes the geometry for upload (once).
    pub(crate) fn take_payload(&self) -> Option<Payload> {
        let p = self.payload.lock().take();
        if p.is_some() {
            self.uploaded.store(true, Ordering::Release);
        }
        p
    }

    /// Decodes tile bytes for `source` (CPU work: call off the UI thread).
    pub fn decode(source: Source, id: TileId, bytes: &[u8]) -> Option<Self> {
        match source {
            Source::Basemap => {
                let mesh = basemap::tessellate(bytes)?;
                Some(Self::new(
                    source,
                    id,
                    mesh.extent,
                    Payload::Base(mesh),
                    Vec::new(),
                ))
            }
            Source::Streets => {
                let mut mesh = streets::tessellate(bytes)?;
                let symbols = std::mem::take(&mut mesh.symbols);
                Some(Self::new(
                    source,
                    id,
                    mesh.extent,
                    Payload::Streets(mesh),
                    symbols,
                ))
            }
            Source::Terrain => {
                let baked = terrain::bake_png(bytes, u32::from(id.z), id.y)?;
                Some(Self::new(
                    source,
                    id,
                    baked.size,
                    Payload::Dem(baked),
                    Vec::new(),
                ))
            }
        }
    }
}

/// What the GPU tells the store: tiles it no longer holds.
#[derive(Default, Debug)]
pub(crate) struct Feedback {
    pub lost: Mutex<Vec<u64>>,
}

enum Slot {
    /// Asked for at `since`, after `attempts` failures.
    Loading {
        since: f64,
        attempts: u32,
    },
    Empty,
    Failed {
        at: f64,
        attempts: u32,
    },
    Ready {
        data: Arc<TileData>,
        used: u64,
    },
}

impl Readiness for Slot {
    fn ready(&self) -> bool {
        matches!(self, Slot::Ready { .. })
    }
    fn empty(&self) -> bool {
        matches!(self, Slot::Empty)
    }
}

struct Decoded {
    source: Source,
    id: TileId,
    result: Result<Option<TileData>, String>,
}

/// Which sources a frame wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wanted {
    /// Terrain relief.
    pub terrain: bool,
    /// The street map.
    pub streets: bool,
}

impl Wanted {
    fn has(self, source: Source) -> bool {
        match source {
            Source::Basemap => true,
            Source::Terrain => self.terrain,
            Source::Streets => self.streets,
        }
    }
}

/// The tiles a frame draws, parents first.
#[derive(Default, Debug)]
pub struct FrameTiles {
    /// Basemap tiles.
    pub base: Vec<Arc<TileData>>,
    /// Street tiles.
    pub streets: Vec<Arc<TileData>>,
    /// Terrain tiles.
    pub dem: Vec<Arc<TileData>>,
}

impl FrameTiles {
    fn list(&mut self, source: Source) -> &mut Vec<Arc<TileData>> {
        match source {
            Source::Basemap => &mut self.base,
            Source::Streets => &mut self.streets,
            Source::Terrain => &mut self.dem,
        }
    }
}

/// Counters for the status line and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreStats {
    /// Slots loading.
    pub loading: usize,
    /// Slots loaded.
    pub ready: usize,
    /// Slots failed.
    pub failed: usize,
    /// Bytes of decoded geometry not yet on the GPU.
    pub pending_bytes: u64,
    /// Bytes in the raw-bytes cache.
    pub raw_bytes: u64,
    /// Requests waiting for an I/O worker.
    pub queued: usize,
}

/// The tile caches and their fetcher.
pub struct TileStore {
    fetcher: Fetcher,
    decoded_rx: Receiver<Decoded>,
    dropped_rx: Receiver<(Source, TileId)>,
    slots: [HashMap<TileId, Slot>; 3],
    raw: Arc<Mutex<BytesCache>>,
    pub(crate) feedback: Arc<Feedback>,
    wake: Arc<Mutex<Option<egui::Context>>>,
    tick: u64,
    cpu_budget: u64,
    wanted: Vec<TileId>,
    scratch: HashSet<TileId>,
    chosen: Vec<TileId>,
    next_retry: Option<f64>,
}

fn index(source: Source) -> usize {
    match source {
        Source::Basemap => 0,
        Source::Terrain => 1,
        Source::Streets => 2,
    }
}

impl TileStore {
    /// A store loading through `loader` with `workers` I/O threads; decoded
    /// geometry not yet on the GPU is kept within `cpu_budget` bytes and raw
    /// tile bytes within `raw_budget`.
    pub fn new(
        loader: Arc<dyn TileLoader>,
        workers: usize,
        cpu_budget: u64,
        raw_budget: u64,
    ) -> Self {
        let (decoded_tx, decoded_rx) = crossbeam_channel::unbounded::<Decoded>();
        let (dropped_tx, dropped_rx) = crossbeam_channel::unbounded();
        let wake: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
        let raw = Arc::new(Mutex::new(BytesCache::new(raw_budget)));
        let on_done = {
            let wake = Arc::clone(&wake);
            Arc::new(move |fetched: Fetched| {
                let tx: Sender<Decoded> = decoded_tx.clone();
                let wake = Arc::clone(&wake);
                // Decoding is CPU work: on rayon's pool, off the I/O threads.
                rayon::spawn(move || {
                    let Fetched { source, id, result } = fetched;
                    let result = match result {
                        Ok(Some(bytes)) => match TileData::decode(source, id, &bytes) {
                            Some(data) => Ok(Some(data)),
                            None => Err("undecodable tile".to_string()),
                        },
                        Ok(None) => Ok(None),
                        Err(e) => Err(e.to_string()),
                    };
                    let _ = tx.send(Decoded { source, id, result });
                    if let Some(ctx) = wake.lock().as_ref() {
                        ctx.request_repaint();
                    }
                });
            })
        };
        Self {
            fetcher: Fetcher::new(loader, workers, 256, Arc::clone(&raw), on_done, dropped_tx),
            decoded_rx,
            dropped_rx,
            slots: [HashMap::new(), HashMap::new(), HashMap::new()],
            raw,
            feedback: Arc::new(Feedback::default()),
            wake,
            tick: 0,
            cpu_budget,
            wanted: Vec::new(),
            scratch: HashSet::new(),
            chosen: Vec::new(),
            next_retry: None,
        }
    }

    /// The egui context to wake when a tile arrives.
    pub fn set_context(&self, ctx: &egui::Context) {
        let mut w = self.wake.lock();
        if w.is_none() {
            *w = Some(ctx.clone());
        }
    }

    /// When the next failed tile may be retried (seconds of the `now` clock).
    pub fn next_retry(&self) -> Option<f64> {
        self.next_retry
    }

    /// Takes in what arrived since the last frame. True when anything did.
    pub fn poll(&mut self, now: f64) -> bool {
        let mut any = false;
        let lost: Vec<u64> = std::mem::take(&mut *self.feedback.lost.lock());
        if !lost.is_empty() {
            for map in &mut self.slots {
                map.retain(|_, slot| match slot {
                    Slot::Ready { data, .. } => !lost.contains(&data.serial),
                    _ => true,
                });
            }
            any = true;
        }
        while let Ok((source, id)) = self.dropped_rx.try_recv() {
            let map = &mut self.slots[index(source)];
            if matches!(map.get(&id), Some(Slot::Loading { .. })) {
                map.remove(&id);
            }
        }
        while let Ok(d) = self.decoded_rx.try_recv() {
            any = true;
            let map = &mut self.slots[index(d.source)];
            let slot = match d.result {
                Ok(Some(data)) => Slot::Ready {
                    data: Arc::new(data),
                    used: self.tick,
                },
                Ok(None) => Slot::Empty,
                Err(e) => {
                    let attempts = match map.get(&d.id) {
                        Some(Slot::Loading { attempts, .. } | Slot::Failed { attempts, .. }) => {
                            attempts + 1
                        }
                        _ => 1,
                    };
                    log::debug!("map tile {:?} {:?} failed: {e}", d.source, d.id);
                    Slot::Failed { at: now, attempts }
                }
            };
            map.insert(d.id, slot);
        }
        any
    }

    /// Asks for what `camera` needs and fills `frame` with what to draw.
    pub fn update(&mut self, camera: &Camera, wanted: Wanted, now: f64, frame: &mut FrameTiles) {
        self.tick += 1;
        let tick = self.tick;
        self.next_retry = None;
        for source in Source::ALL {
            frame.list(source).clear();
            if !wanted.has(source) {
                continue;
            }
            let level = source.level(camera.zoom);
            tiles::covering(camera, level, &mut self.wanted);
            self.wanted.retain(|id| source.covers(*id));
            let map = &mut self.slots[index(source)];
            for &id in &self.wanted {
                let ask = match map.get(&id) {
                    None => true,
                    Some(Slot::Failed { at, attempts }) => {
                        let wait = (RETRY_BASE * 2f64.powi(*attempts as i32 - 1)).min(RETRY_MAX);
                        let due = at + wait;
                        if now < due {
                            self.next_retry =
                                Some(self.next_retry.map_or(due, |r: f64| r.min(due)));
                        }
                        now >= due
                    }
                    Some(Slot::Loading { since, .. }) => now - since > LOADING_TIMEOUT,
                    _ => false,
                };
                if ask {
                    // Keep the failure count across the retry.
                    let attempts = match map.get(&id) {
                        Some(Slot::Failed { attempts, .. } | Slot::Loading { attempts, .. }) => {
                            *attempts
                        }
                        _ => 0,
                    };
                    map.insert(
                        id,
                        Slot::Loading {
                            since: now,
                            attempts,
                        },
                    );
                    self.fetcher.request(source, id);
                }
            }
            tiles::choose(&self.wanted, map, &mut self.scratch, &mut self.chosen);
            let list = frame.list(source);
            for id in self.wanted.iter().chain(self.chosen.iter()) {
                if let Some(Slot::Ready { used, .. }) = map.get_mut(id) {
                    *used = tick;
                }
            }
            for id in &self.chosen {
                if let Some(Slot::Ready { data, .. }) = map.get(id) {
                    list.push(Arc::clone(data));
                }
            }
        }
        self.evict(tick);
    }

    /// Gives back decoded geometry the GPU has not taken, past the CPU budget,
    /// and forgets idle slots out of view.
    fn evict(&mut self, tick: u64) {
        let pending: u64 = self
            .slots
            .iter()
            .flat_map(|m| m.values())
            .map(|s| match s {
                Slot::Ready { data, .. } if !data.uploaded.load(Ordering::Acquire) => {
                    data.gpu_bytes
                }
                _ => 0,
            })
            .sum();
        if pending > self.cpu_budget {
            for map in &mut self.slots {
                let victims = tiles::evict_lru(
                    map.iter().filter_map(|(id, s)| match s {
                        Slot::Ready { data, used } if !data.uploaded.load(Ordering::Acquire) => {
                            Some((*id, *used, data.gpu_bytes))
                        }
                        _ => None,
                    }),
                    pending,
                    self.cpu_budget,
                    tick,
                );
                for id in victims {
                    map.remove(&id);
                }
            }
        }
        for map in &mut self.slots {
            if map.len() > MAX_IDLE_SLOTS {
                map.retain(|_, s| matches!(s, Slot::Ready { .. } | Slot::Loading { .. }));
            }
        }
    }

    /// Whether every tile the camera wants at its own level has answered.
    pub fn settled(&mut self, camera: &Camera, wanted: Wanted) -> bool {
        for source in Source::ALL {
            if !wanted.has(source) {
                continue;
            }
            tiles::covering(camera, source.level(camera.zoom), &mut self.wanted);
            let map = &self.slots[index(source)];
            let pending = self
                .wanted
                .iter()
                .filter(|id| source.covers(**id))
                .any(|id| matches!(map.get(id), None | Some(Slot::Loading { .. })));
            if pending {
                return false;
            }
        }
        true
    }

    /// Counters.
    pub fn stats(&self) -> StoreStats {
        let mut s = StoreStats {
            raw_bytes: self.raw.lock().bytes(),
            queued: self.fetcher.queued(),
            ..StoreStats::default()
        };
        for slot in self.slots.iter().flat_map(|m| m.values()) {
            match slot {
                Slot::Loading { .. } => s.loading += 1,
                Slot::Failed { .. } => s.failed += 1,
                Slot::Empty => {}
                Slot::Ready { data, .. } => {
                    s.ready += 1;
                    if !data.uploaded.load(Ordering::Acquire) {
                        s.pending_bytes += data.gpu_bytes;
                    }
                }
            }
        }
        s
    }

    /// Forgets every decoded tile (the GPU was lost, or the map is hidden for long).
    pub fn clear(&mut self) {
        for map in &mut self.slots {
            map.retain(|_, s| matches!(s, Slot::Loading { .. }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::DirLoader;
    use std::time::{Duration, Instant};

    fn store() -> TileStore {
        let loader = Arc::new(DirLoader::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures"
        )));
        TileStore::new(loader, 2, 64 << 20, 16 << 20)
    }

    fn settle(store: &mut TileStore, cam: &Camera, wanted: Wanted, frame: &mut FrameTiles) {
        let t0 = Instant::now();
        loop {
            store.poll(0.0);
            store.update(cam, wanted, 0.0, frame);
            if store.settled(cam, wanted) {
                store.poll(0.0);
                store.update(cam, wanted, 0.0, frame);
                return;
            }
            assert!(
                t0.elapsed() < Duration::from_secs(30),
                "tiles never settled"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn taiwan_at_z7_loads_from_fixtures_with_terrain() {
        let mut s = store();
        let cam = Camera::new(121.0, 23.7, 7.0, 640.0, 800.0);
        let mut frame = FrameTiles::default();
        let wanted = Wanted {
            terrain: true,
            streets: false,
        };
        settle(&mut s, &cam, wanted, &mut frame);
        assert_eq!(frame.base.len(), 6);
        assert!(frame.base.iter().all(|t| t.id.z == 7));
        assert_eq!(frame.dem.len(), 6);
        assert!(frame.streets.is_empty());
        let stats = s.stats();
        assert_eq!(stats.loading, 0);
        assert_eq!(stats.ready, 12);
        assert!(stats.pending_bytes > 0);
        // The GPU takes a payload once.
        let t = &frame.base[0];
        assert!(t.take_payload().is_some());
        assert!(t.take_payload().is_none());
        assert!(s.stats().pending_bytes < stats.pending_bytes);
    }

    #[test]
    fn a_lost_tile_is_asked_for_again_and_a_parent_stands_in_meanwhile() {
        let mut s = store();
        let mut frame = FrameTiles::default();
        let wanted = Wanted {
            terrain: false,
            streets: false,
        };
        // Load z6 first, then zoom to z7: the z6 parents stand in until z7 arrives.
        let cam6 = Camera::new(121.0, 23.7, 6.0, 300.0, 300.0);
        settle(&mut s, &cam6, wanted, &mut frame);
        assert!(frame.base.iter().all(|t| t.id.z == 6));
        let cam7 = Camera::new(121.0, 23.7, 7.0, 300.0, 300.0);
        s.update(&cam7, wanted, 0.0, &mut frame);
        assert!(!frame.base.is_empty());
        assert!(
            frame.base.iter().all(|t| t.id.z == 6),
            "parents while z7 loads"
        );
        settle(&mut s, &cam7, wanted, &mut frame);
        assert!(frame.base.iter().all(|t| t.id.z == 7));
        let serial = frame.base[0].serial;
        let id = frame.base[0].id;
        s.feedback.lost.lock().push(serial);
        s.poll(0.0);
        s.update(&cam7, wanted, 0.0, &mut frame);
        assert!(frame.base.iter().all(|t| t.id != id || t.serial != serial));
        settle(&mut s, &cam7, wanted, &mut frame);
        assert!(frame.base.iter().any(|t| t.id == id && t.serial != serial));
    }

    #[test]
    fn streets_load_only_inside_their_bounds() {
        let mut s = store();
        let mut frame = FrameTiles::default();
        let wanted = Wanted {
            terrain: false,
            streets: true,
        };
        let mut cam = Camera::new(0.0, 0.0, 13.0, 512.0, 512.0);
        cam.x = 6863.5 / 8192.0;
        cam.y = 3533.5 / 8192.0;
        settle(&mut s, &cam, wanted, &mut frame);
        assert_eq!(frame.streets.len(), 1);
        assert!(!frame.streets[0].symbols.is_empty());
        assert_eq!(frame.base.len(), 1);
        assert_eq!(frame.base[0].id, TileId::new(9, 428, 220));
        // Far from Taiwan, nothing is even asked for.
        let away = Camera::new(-70.0, 40.0, 13.0, 512.0, 512.0);
        s.update(&away, wanted, 0.0, &mut frame);
        assert!(frame.streets.is_empty());
        assert!(
            s.settled(
                &away,
                Wanted {
                    terrain: false,
                    streets: false
                }
            ) || s.stats().loading > 0
        );
    }
}
