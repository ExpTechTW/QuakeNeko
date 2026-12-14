//! Getting tile bytes: from the network (with an optional on-disk cache), or
//! from a directory of fixtures, on a few worker threads.
//!
//! Workers take the newest request first (a pan's latest view matters most),
//! the queue is bounded (the oldest requests are dropped and reported back so
//! they can be asked for again), transient failures retry with backoff, and
//! decoding runs on rayon's pool, off the I/O threads.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crossbeam_channel::Sender;
use parking_lot::{Condvar, Mutex};

use crate::tiles::{Source, TileId};

/// User agent sent with every request.
pub const USER_AGENT: &str = "QuakeNeko/0.1";
/// A cached tile younger than this is used without asking the server.
pub const CACHE_FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
/// Per-request timeout.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// The largest tile body accepted.
const MAX_BODY: u64 = 16 * 1024 * 1024;

/// Why a tile could not be had.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// The server answered with an error status.
    #[error("HTTP {0}")]
    Http(u16),
    /// The connection failed or timed out.
    #[error("transport: {0}")]
    Transport(String),
    /// Reading a file failed.
    #[error("I/O: {0}")]
    Io(String),
}

impl FetchError {
    /// Worth trying again soon (network trouble, 5xx, 429).
    pub fn transient(&self) -> bool {
        match self {
            FetchError::Http(code) => *code >= 500 || *code == 429 || *code == 408,
            FetchError::Transport(_) => true,
            FetchError::Io(_) => false,
        }
    }
}

/// Where tile bytes come from. `Ok(None)` means the source has no such tile.
pub trait TileLoader: Send + Sync + 'static {
    /// Loads one tile's bytes (blocking; called on a worker thread).
    fn load(&self, source: Source, id: TileId) -> Result<Option<Vec<u8>>, FetchError>;
}

/// Path of a tile under a cache or fixture root: `root/<source>/<z>/<x>/<y>.<ext>`.
pub fn tile_path(root: &Path, source: Source, id: TileId) -> PathBuf {
    root.join(source.dir())
        .join(id.z.to_string())
        .join(id.x.to_string())
        .join(format!("{}.{}", id.y, source.extension()))
}

/// Tiles from a directory laid out as [`tile_path`]; a missing or empty file is
/// an empty tile. For tests and offline use.
#[derive(Clone, Debug)]
pub struct DirLoader {
    root: PathBuf,
}

impl DirLoader {
    /// Reads tiles under `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl TileLoader for DirLoader {
    fn load(&self, source: Source, id: TileId) -> Result<Option<Vec<u8>>, FetchError> {
        match std::fs::read(tile_path(&self.root, source, id)) {
            Ok(bytes) if bytes.is_empty() => Ok(None),
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(FetchError::Io(e.to_string())),
        }
    }
}

/// Tiles over HTTP with an optional on-disk cache (fresh for [`CACHE_FRESH`];
/// a stale copy is used when the network fails). Empty answers (404/204) are
/// cached as empty files. Every request sends `Accept-Encoding: gzip` and
/// revalidates cached tiles with `If-None-Match` when an `ETag` is present.
pub struct HttpLoader {
    agent: ureq::Agent,
    cache_dir: Option<PathBuf>,
    mem_etags: Mutex<HashMap<String, (String, Vec<u8>)>>,
    attempts: u32,
}

enum TileResponse {
    Body {
        bytes: Option<Vec<u8>>,
        etag: Option<String>,
    },
    NotModified {
        etag: Option<String>,
    },
}

fn etag_sidecar(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".etag");
    PathBuf::from(os)
}

impl HttpLoader {
    /// A loader caching under `cache_dir` (none: memory only).
    pub fn new(cache_dir: Option<PathBuf>) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            agent,
            cache_dir,
            mem_etags: Mutex::new(HashMap::new()),
            attempts: 3,
        }
    }

    fn get(&self, url: &str, if_none_match: Option<&str>) -> Result<TileResponse, FetchError> {
        let mut req = self.agent.get(url).header("Accept-Encoding", "gzip");
        if let Some(tag) = if_none_match {
            req = req.header("If-None-Match", tag);
        }
        let mut resp = req
            .call()
            .map_err(|e| FetchError::Transport(e.to_string()))?;
        let status = resp.status().as_u16();
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match status {
            200 => resp
                .body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_to_vec()
                .map(|b| TileResponse::Body {
                    bytes: (!b.is_empty()).then_some(b),
                    etag,
                })
                .map_err(|e| FetchError::Transport(e.to_string())),
            304 => Ok(TileResponse::NotModified { etag }),
            204 | 404 => Ok(TileResponse::Body { bytes: None, etag }),
            code => Err(FetchError::Http(code)),
        }
    }

    fn get_with_retry(
        &self,
        url: &str,
        if_none_match: Option<&str>,
    ) -> Result<TileResponse, FetchError> {
        let mut delay = Duration::from_millis(400);
        let mut last = FetchError::Transport("no attempt".into());
        for attempt in 0..self.attempts.max(1) {
            if attempt > 0 {
                std::thread::sleep(delay);
                delay *= 2;
            }
            match self.get(url, if_none_match) {
                Ok(v) => return Ok(v),
                Err(e) if e.transient() => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let n = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

impl TileLoader for HttpLoader {
    fn load(&self, source: Source, id: TileId) -> Result<Option<Vec<u8>>, FetchError> {
        let url = source.url(id);
        let cached = self.cache_dir.as_ref().map(|d| tile_path(d, source, id));
        let mut stale = None;
        let mut saved_etag = None;
        if let Some(path) = &cached
            && let Ok(meta) = std::fs::metadata(path)
        {
            let age = meta
                .modified()
                .ok()
                .and_then(|m| SystemTime::now().duration_since(m).ok())
                .unwrap_or(Duration::MAX);
            if let Ok(bytes) = std::fs::read(path) {
                if age < CACHE_FRESH {
                    return Ok((!bytes.is_empty()).then_some(bytes));
                }
                stale = Some(bytes);
                saved_etag = std::fs::read_to_string(etag_sidecar(path))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
        } else if cached.is_none()
            && let Some((tag, bytes)) = self.mem_etags.lock().get(&url).cloned()
        {
            saved_etag = Some(tag);
            stale = Some(bytes);
        }
        match self.get_with_retry(&url, saved_etag.as_deref()) {
            Ok(TileResponse::NotModified { etag }) => {
                if let Some(path) = &cached {
                    if let Some(bytes) = &stale {
                        let _ = write_atomic(path, bytes);
                    }
                    if let Some(tag) = etag {
                        let _ = write_atomic(&etag_sidecar(path), tag.as_bytes());
                    }
                } else if let Some(tag) = etag
                    && let Some(bytes) = &stale
                {
                    self.mem_etags.lock().insert(url, (tag, bytes.clone()));
                }
                Ok(stale.and_then(|b| (!b.is_empty()).then_some(b)))
            }
            Ok(TileResponse::Body { bytes: body, etag }) => {
                if let Some(path) = &cached {
                    if let Err(e) = write_atomic(path, body.as_deref().unwrap_or(&[])) {
                        log::debug!("map cache write {} failed: {e}", path.display());
                    }
                    if let Some(tag) = etag {
                        let _ = write_atomic(&etag_sidecar(path), tag.as_bytes());
                    }
                } else if let Some(tag) = etag
                    && let Some(bytes) = &body
                {
                    self.mem_etags.lock().insert(url, (tag, bytes.clone()));
                }
                Ok(body)
            }
            Err(e) => match stale {
                Some(bytes) => {
                    log::debug!("map tile {source:?} {id:?}: {e}; using the stale cache");
                    Ok((!bytes.is_empty()).then_some(bytes))
                }
                None => Err(e),
            },
        }
    }
}

/// A finished request, decoded or not.
pub(crate) struct Fetched {
    pub source: Source,
    pub id: TileId,
    pub result: Result<Option<Vec<u8>>, FetchError>,
}

struct Queue {
    jobs: VecDeque<(Source, TileId)>,
    closed: bool,
}

/// A bounded LRU of raw tile bytes, so a tile the GPU gave back comes back
/// without disk or network.
/// Raw bytes of a tile and when they were last used.
type CachedBytes = (Arc<Vec<u8>>, u64);

pub(crate) struct BytesCache {
    map: HashMap<(Source, TileId), CachedBytes>,
    bytes: u64,
    budget: u64,
    tick: u64,
}

impl BytesCache {
    pub(crate) fn new(budget: u64) -> Self {
        Self {
            map: HashMap::new(),
            bytes: 0,
            budget,
            tick: 0,
        }
    }

    pub(crate) fn get(&mut self, key: (Source, TileId)) -> Option<Arc<Vec<u8>>> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(&key).map(|(b, used)| {
            *used = tick;
            Arc::clone(b)
        })
    }

    pub(crate) fn put(&mut self, key: (Source, TileId), bytes: Arc<Vec<u8>>) {
        self.tick += 1;
        let size = bytes.len() as u64;
        if size > self.budget {
            return;
        }
        if let Some((old, _)) = self.map.insert(key, (bytes, self.tick)) {
            self.bytes -= old.len() as u64;
        }
        self.bytes += size;
        if self.bytes > self.budget {
            let evicted = crate::tiles::evict_lru(
                self.map.iter().map(|(k, (b, u))| (*k, *u, b.len() as u64)),
                self.bytes,
                self.budget,
                self.tick,
            );
            for k in evicted {
                if let Some((b, _)) = self.map.remove(&k) {
                    self.bytes -= b.len() as u64;
                }
            }
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// What a worker does with a finished request (decode it, hand it over, wake the UI).
pub(crate) type OnFetched = Arc<dyn Fn(Fetched) + Send + Sync>;

/// Worker threads fetching tile bytes, newest request first.
pub(crate) struct Fetcher {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    max_queued: usize,
    dropped: Sender<(Source, TileId)>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl Fetcher {
    /// Starts `workers` threads loading through `loader`; every answer goes to `done`.
    pub(crate) fn new(
        loader: Arc<dyn TileLoader>,
        workers: usize,
        max_queued: usize,
        cache: Arc<Mutex<BytesCache>>,
        done: OnFetched,
        dropped: Sender<(Source, TileId)>,
    ) -> Self {
        let queue = Arc::new((
            Mutex::new(Queue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let handles = (0..workers.max(1))
            .filter_map(|i| {
                let queue = Arc::clone(&queue);
                let loader = Arc::clone(&loader);
                let cache = Arc::clone(&cache);
                let done = Arc::clone(&done);
                std::thread::Builder::new()
                    .name(format!("qn-map-fetch-{i}"))
                    .spawn(move || worker(&queue, &*loader, &cache, &*done))
                    .map_err(|e| log::error!("cannot start a map tile worker: {e}"))
                    .ok()
            })
            .collect();
        Self {
            queue,
            max_queued: max_queued.max(1),
            dropped,
            workers: handles,
        }
    }

    /// Queues a request. Past the bound, the oldest request is dropped and reported.
    pub(crate) fn request(&self, source: Source, id: TileId) {
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock();
        q.jobs.push_back((source, id));
        while q.jobs.len() > self.max_queued {
            if let Some(old) = q.jobs.pop_front() {
                let _ = self.dropped.send(old);
            }
        }
        cv.notify_one();
    }

    /// Requests waiting for a worker.
    pub(crate) fn queued(&self) -> usize {
        self.queue.0.lock().jobs.len()
    }
}

impl Drop for Fetcher {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.queue;
            let mut q = lock.lock();
            q.closed = true;
            q.jobs.clear();
            cv.notify_all();
        }
        // Workers may be in the middle of a request; they finish on their own.
        self.workers.clear();
    }
}

fn worker(
    queue: &(Mutex<Queue>, Condvar),
    loader: &dyn TileLoader,
    cache: &Mutex<BytesCache>,
    done: &(dyn Fn(Fetched) + Send + Sync),
) {
    loop {
        let job = {
            let (lock, cv) = queue;
            let mut q = lock.lock();
            loop {
                if q.closed {
                    return;
                }
                if let Some(job) = q.jobs.pop_back() {
                    break job;
                }
                cv.wait(&mut q);
            }
        };
        let (source, id) = job;
        let cached = cache.lock().get(job);
        let result = match cached {
            Some(bytes) => Ok(Some((*bytes).clone())),
            None => {
                let r = loader.load(source, id);
                if let Ok(Some(bytes)) = &r {
                    cache.lock().put(job, Arc::new(bytes.clone()));
                }
                r
            }
        };
        done(Fetched { source, id, result });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixtures() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))
    }

    #[test]
    fn the_dir_loader_reads_fixtures_and_treats_missing_as_empty() {
        let l = DirLoader::new(fixtures());
        let got = l.load(Source::Basemap, TileId::new(7, 107, 55)).unwrap();
        assert!(got.is_some_and(|b| b.len() > 1000));
        assert_eq!(
            l.load(Source::Basemap, TileId::new(6, 54, 28)).unwrap(),
            None
        );
        assert_eq!(l.load(Source::Streets, TileId::new(3, 0, 0)).unwrap(), None);
        assert!(
            tile_path(Path::new("/c"), Source::Terrain, TileId::new(7, 1, 2))
                .ends_with("terrain/7/1/2.png")
        );
    }

    #[test]
    fn transient_errors_are_retried_others_not() {
        assert!(FetchError::Http(503).transient());
        assert!(FetchError::Http(429).transient());
        assert!(!FetchError::Http(403).transient());
        assert!(FetchError::Transport("x".into()).transient());
        assert!(!FetchError::Io("x".into()).transient());
    }

    #[test]
    fn the_bytes_cache_keeps_its_budget() {
        let mut c = BytesCache::new(25);
        let k = |x| (Source::Basemap, TileId::new(1, x, 0));
        c.put(k(0), Arc::new(vec![0; 10]));
        c.put(k(1), Arc::new(vec![0; 10]));
        assert!(c.get(k(0)).is_some());
        c.put(k(2), Arc::new(vec![0; 10]));
        assert!(c.bytes() <= 25);
        assert!(c.get(k(1)).is_none(), "the least recently used goes first");
        assert!(c.get(k(0)).is_some() && c.get(k(2)).is_some());
        c.put(k(3), Arc::new(vec![0; 100]));
        assert!(c.get(k(3)).is_none(), "larger than the budget is not kept");
    }

    struct Counting(AtomicUsize);

    impl TileLoader for Counting {
        fn load(&self, _: Source, id: TileId) -> Result<Option<Vec<u8>>, FetchError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Some(vec![id.x as u8]))
        }
    }

    #[test]
    fn the_fetcher_answers_every_request_and_caches_bytes() {
        let loader = Arc::new(Counting(AtomicUsize::new(0)));
        let (tx, rx) = crossbeam_channel::unbounded();
        let (dtx, _drx) = crossbeam_channel::unbounded();
        let cache = Arc::new(Mutex::new(BytesCache::new(1 << 20)));
        let f = Fetcher::new(
            loader.clone(),
            2,
            64,
            cache,
            Arc::new(move |d| {
                let _ = tx.send(d);
            }),
            dtx,
        );
        for x in 0..5 {
            f.request(Source::Basemap, TileId::new(3, x, 0));
        }
        let mut got: Vec<u32> = (0..5)
            .map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap())
            .map(|d| {
                assert_eq!(
                    d.result.as_ref().unwrap().as_ref().unwrap()[0] as u32,
                    d.id.x
                );
                d.id.x
            })
            .collect();
        got.sort();
        assert_eq!(got, [0, 1, 2, 3, 4]);
        // Asking again is served from memory.
        f.request(Source::Basemap, TileId::new(3, 2, 0));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(loader.0.load(Ordering::SeqCst), 5);
        assert_eq!(f.queued(), 0);
    }

    #[test]
    fn a_full_queue_drops_its_oldest_requests() {
        struct Never;
        impl TileLoader for Never {
            fn load(&self, _: Source, _: TileId) -> Result<Option<Vec<u8>>, FetchError> {
                std::thread::sleep(Duration::from_millis(200));
                Ok(None)
            }
        }
        let (dtx, drx) = crossbeam_channel::unbounded();
        let cache = Arc::new(Mutex::new(BytesCache::new(0)));
        let f = Fetcher::new(Arc::new(Never), 1, 2, cache, Arc::new(|_| {}), dtx);
        for x in 0..6 {
            f.request(Source::Basemap, TileId::new(3, x, 0));
        }
        // At most one is being worked on, two wait; the rest were dropped oldest first.
        let dropped: Vec<u32> = drx.try_iter().map(|(_, id)| id.x).collect();
        assert!(dropped.len() >= 3, "{dropped:?}");
        assert!(dropped.windows(2).all(|w| w[0] < w[1]));
        assert!(f.queued() <= 2);
    }

    /// The real servers answer (network; run with `--ignored`).
    #[test]
    #[ignore = "needs the network"]
    fn the_exptech_servers_answer() {
        let l = HttpLoader::new(None);
        let t = l.load(Source::Basemap, TileId::new(7, 107, 55)).unwrap();
        assert!(t.is_some_and(|b| crate::mvt::decode(&b).is_some()));
        let d = l.load(Source::Terrain, TileId::new(7, 107, 55)).unwrap();
        assert!(d.is_some_and(|b| crate::terrain::bake_png(&b, 7, 55).is_some()));
        let s = l
            .load(Source::Streets, TileId::new(13, 6863, 3533))
            .unwrap();
        assert!(s.is_some_and(|b| crate::streets::tessellate(&b).is_some()));
    }

    /// The disk cache is written and then served fresh (network; `--ignored`).
    #[test]
    #[ignore = "needs the network"]
    fn the_disk_cache_serves_a_second_load() {
        let dir = std::env::temp_dir().join(format!("qn-map-cache-{}", std::process::id()));
        let l = HttpLoader::new(Some(dir.clone()));
        let id = TileId::new(7, 107, 55);
        let first = l.load(Source::Basemap, id).unwrap();
        assert!(tile_path(&dir, Source::Basemap, id).exists());
        let second = DirLoader::new(&dir).load(Source::Basemap, id).unwrap();
        assert_eq!(first, second);
        let _ = std::fs::remove_dir_all(dir);
    }
}
