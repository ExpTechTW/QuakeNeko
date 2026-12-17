//! Global FDSN station catalog (`data/stations-global.tsv.gz`).
//!
//! Includes both active and historically retired stations from global FDSN hubs
//! (EarthScope + GEOFON). Downloaded once from GitHub into the local cache
//! directory on first launch and reused from disk thereafter without auto-update.
//! Configured FDSN sources always override entries from this baseline catalog.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use flate2::read::GzDecoder;
use qn_core::{Station, StationId};
use serde::Serialize;

/// Default raw GitHub URL for the one-time global station catalog download.
const GLOBAL_STATIONS_URL: &str =
    "https://raw.githubusercontent.com/ExpTechTW/QuakeNeko/main/data/stations-global.tsv.gz";

/// File name inside the application's cache directory.
pub const GLOBAL_STATIONS_FILENAME: &str = "stations-global.tsv.gz";

/// Maximum accepted compressed payload (16 MiB guard against malformed responses).
const MAX_COMPRESSED_BYTES: usize = 16 * 1024 * 1024;

/// One deduplicated station entry (latest epoch) in the global catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GlobalStationEntry {
    pub net: String,
    pub sta: String,
    pub lat: f64,
    pub lon: f64,
    pub elev_m: f64,
    pub name: String,
    pub active: bool,
    pub end_year: Option<u16>,
}

impl GlobalStationEntry {
    pub fn station_id(&self) -> StationId {
        StationId::new(&self.net, &self.sta)
    }

    pub fn to_station(&self) -> Station {
        Station {
            id: self.station_id(),
            lat: self.lat,
            lon: self.lon,
            elev_m: self.elev_m,
            name: self.name.clone(),
            channels: Vec::new(),
        }
    }
}

/// In-memory index of the global station catalog.
#[derive(Debug, Default)]
pub struct GlobalStationCatalog {
    entries: Vec<GlobalStationEntry>,
    by_id: HashMap<StationId, usize>,
}

impl GlobalStationCatalog {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &StationId) -> Option<&GlobalStationEntry> {
        self.by_id.get(id).and_then(|&idx| self.entries.get(idx))
    }

    pub fn parse_tsv(text: &str) -> Self {
        let mut entries = Vec::new();
        let mut by_id = HashMap::new();
        for line in text.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cols = line.split('\t');
            let Some(net) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(sta) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Ok(lat) = cols.next().unwrap_or("").trim().parse::<f64>() else {
                continue;
            };
            let Ok(lon) = cols.next().unwrap_or("").trim().parse::<f64>() else {
                continue;
            };
            if !lat.is_finite()
                || !lon.is_finite()
                || !(-90.0..=90.0).contains(&lat)
                || !(-180.0..=180.0).contains(&lon)
            {
                continue;
            }
            let elev_m = cols
                .next()
                .unwrap_or("")
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let name = cols.next().unwrap_or("").trim().to_string();
            let active = cols.next().unwrap_or("1").trim() != "0";
            let end_year = cols
                .next()
                .unwrap_or("")
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|&y| y > 1800);
            let id = StationId::new(net, sta);
            let idx = entries.len();
            entries.push(GlobalStationEntry {
                net: net.to_string(),
                sta: sta.to_string(),
                lat,
                lon,
                elev_m,
                name,
                active,
                end_year,
            });
            by_id.insert(id, idx);
        }
        Self { entries, by_id }
    }

    pub fn parse_gzip(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = GzDecoder::new(bytes);
        let mut text = String::new();
        decoder
            .read_to_string(&mut text)
            .map_err(|err| format!("gzip decode failed: {err}"))?;
        let cat = Self::parse_tsv(&text);
        if cat.is_empty() {
            return Err("global station catalog is empty".into());
        }
        Ok(cat)
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let bytes =
            std::fs::read(path).map_err(|err| format!("read {} failed: {err}", path.display()))?;
        Self::parse_gzip(&bytes)
    }

    /// Loads the catalog from `cache_path` when already cached; otherwise fetches
    /// once from `url` (or copies `local_seed` if present in a dev checkout) and
    /// persists atomically to `cache_path`. Never auto-updates once cached.
    pub fn ensure_cached(
        cache_path: &Path,
        url: &str,
        local_seed: Option<&Path>,
        timeout: Duration,
    ) -> Result<Self, String> {
        if cache_path.is_file() {
            match Self::load_from_file(cache_path) {
                Ok(cat) => return Ok(cat),
                Err(err) => {
                    log::warn!(
                        "global_stations: cached file {} unreadable ({err}); re-fetching",
                        cache_path.display()
                    );
                }
            }
        }
        if let Some(seed) = local_seed
            && seed.is_file()
            && let Ok(bytes) = std::fs::read(seed)
            && let Ok(cat) = Self::parse_gzip(&bytes)
        {
            write_atomic(cache_path, &bytes);
            return Ok(cat);
        }
        let cfg = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build();
        let agent = ureq::Agent::new_with_config(cfg);
        let resp = agent
            .get(url)
            .header("User-Agent", "QuakeNeko")
            .call()
            .map_err(|err| format!("download {url} failed: {err}"))?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(format!("download {url} returned HTTP {status}"));
        }
        let mut bytes = Vec::new();
        resp.into_body()
            .into_reader()
            .take((MAX_COMPRESSED_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|err| format!("read body from {url} failed: {err}"))?;
        if bytes.len() > MAX_COMPRESSED_BYTES {
            return Err(format!("catalog exceeds {MAX_COMPRESSED_BYTES} byte limit"));
        }
        let cat = Self::parse_gzip(&bytes)?;
        write_atomic(cache_path, &bytes);
        Ok(cat)
    }

    /// Searches active and historical stations by code (`NET.STA`, `STA`, `NET`)
    /// or site name substring. Exact/prefix matches and active stations rank first.
    pub fn search(&self, query: &str, limit: usize) -> Vec<GlobalStationEntry> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut ranked: Vec<(u8, usize)> = Vec::new();
        // `net.sta`, ASCII-lowercased, reused for every entry.
        let mut code_lc = String::new();
        for (idx, e) in self.entries.iter().enumerate() {
            code_lc.clear();
            code_lc.push_str(&e.net);
            code_lc.push('.');
            code_lc.push_str(&e.sta);
            code_lc.make_ascii_lowercase();
            let net_lc = &code_lc[..e.net.len()];
            let sta_lc = &code_lc[e.net.len() + 1..];
            let rank = if code_lc == q || sta_lc == q {
                if e.active { 0 } else { 1 }
            } else if sta_lc.starts_with(&q) || code_lc.starts_with(&q) {
                if e.active { 2 } else { 3 }
            } else if net_lc == q {
                if e.active { 4 } else { 5 }
            } else if code_lc.contains(&q) || contains_ignore_ascii_case(&e.name, &q) {
                if e.active { 6 } else { 7 }
            } else {
                continue;
            };
            ranked.push((rank, idx));
        }
        ranked.sort_by(|&(ra, ia), &(rb, ib)| {
            ra.cmp(&rb)
                .then_with(|| self.entries[ia].net.cmp(&self.entries[ib].net))
                .then_with(|| self.entries[ia].sta.cmp(&self.entries[ib].sta))
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|(_, idx)| self.entries[idx].clone())
            .collect()
    }
}

/// `haystack.to_ascii_lowercase().contains(needle_lc)` without the copy;
/// `needle_lc` must already be ASCII-lowercased and non-empty.
fn contains_ignore_ascii_case(haystack: &str, needle_lc: &str) -> bool {
    haystack
        .as_bytes()
        .windows(needle_lc.len())
        .any(|w| w.eq_ignore_ascii_case(needle_lc.as_bytes()))
}

fn write_atomic(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("gz.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

static GLOBAL_CATALOG: OnceLock<RwLock<Option<Arc<GlobalStationCatalog>>>> = OnceLock::new();

fn slot() -> &'static RwLock<Option<Arc<GlobalStationCatalog>>> {
    GLOBAL_CATALOG.get_or_init(|| RwLock::new(None))
}

/// Installs a loaded catalog into the process-wide baseline slot.
pub fn set_global_catalog(catalog: Arc<GlobalStationCatalog>) {
    if let Ok(mut guard) = slot().write() {
        *guard = Some(catalog);
    }
}

/// Returns the loaded global catalog if ready.
pub fn global_catalog() -> Option<Arc<GlobalStationCatalog>> {
    slot().read().ok().and_then(|g| g.clone())
}

/// Looks up one station from the process-wide global baseline catalog.
pub fn lookup_global_station(id: &StationId) -> Option<GlobalStationEntry> {
    global_catalog().and_then(|cat| cat.get(id).cloned())
}

/// Searches the process-wide global catalog (returns empty if not yet loaded).
pub fn search_global_stations(query: &str, limit: usize) -> Vec<GlobalStationEntry> {
    global_catalog()
        .map(|cat| cat.search(query, limit))
        .unwrap_or_default()
}

/// Ensures the global catalog is loaded on a background thread (one-time GitHub
/// download into `cache_dir/stations-global.tsv.gz`, never auto-updated once
/// present). Invokes `on_ready` when newly loaded so callers can enrich stations.
pub fn spawn_global_catalog_loader(
    cache_dir: PathBuf,
    local_seed: Option<PathBuf>,
    on_ready: impl FnOnce(usize) + Send + 'static,
) {
    let cache_path = cache_dir.join(GLOBAL_STATIONS_FILENAME);
    let _ = std::thread::Builder::new()
        .name("qn-global-stations".into())
        .spawn(move || {
            match GlobalStationCatalog::ensure_cached(
                &cache_path,
                GLOBAL_STATIONS_URL,
                local_seed.as_deref(),
                Duration::from_secs(30),
            ) {
                Ok(cat) => {
                    let count = cat.len();
                    set_global_catalog(Arc::new(cat));
                    log::info!(
                        "global_stations: ready ({count} stations, cache={})",
                        cache_path.display()
                    );
                    on_ready(count);
                }
                Err(err) => {
                    log::warn!("global_stations: unavailable ({err})");
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    const SAMPLE_TSV: &str = "\
#net\tsta\tlat\tlon\telev\tname\tactive\tend
IU\tTATO\t24.9735\t121.4971\t160\tTaipei, Taiwan\t1\t
JP\tJMJ\t24.8183\t125.2925\t43\tMiyakojima Island\t0\t2013
JP\tJMJ2\t24.7408\t125.3277\t46\tMiyakojima Island\t1\t
JP\tYOJ\t24.4672\t123.0113\t32\tYonagunijima Island\t1\t
PS\tISG\t24.3793\t124.2347\t27\tIshigaki, Ryukyu Islands, Japan\t1\t
";

    fn gzip_bytes(text: &str) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(text.as_bytes()).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn parses_active_and_retired_stations_and_ranks_search() {
        let cat = GlobalStationCatalog::parse_gzip(&gzip_bytes(SAMPLE_TSV)).unwrap();
        assert_eq!(cat.len(), 5);

        let jmj2 = cat.get(&StationId::new("JP", "JMJ2")).unwrap();
        assert!(jmj2.active);
        assert_eq!(jmj2.end_year, None);
        assert!((jmj2.lat - 24.7408).abs() < 1e-6);

        let jmj = cat.get(&StationId::new("JP", "JMJ")).unwrap();
        assert!(!jmj.active);
        assert_eq!(jmj.end_year, Some(2013));

        // Searching "Miyako" returns both active JMJ2 and retired JMJ, active first.
        let hits = cat.search("Miyako", 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].sta, "JMJ2");
        assert_eq!(hits[1].sta, "JMJ");

        // Exact code search finds retired station cleanly too.
        let exact = cat.search("JP.JMJ", 10);
        assert_eq!(exact[0].sta, "JMJ");
    }

    const RANKING_TSV: &str = "\
IU\tTATO\t24.97\t121.49\t160\tTaipei, Taiwan\t1\t
TW\tTAT\t25.18\t121.52\t800\tTatun\t1\t
TW\tTATO\t25.17\t121.51\t790\tTatun Old\t0\t2001
JP\tJMJ\t24.81\t125.29\t43\tMiyakojima Island\t0\t2013
JP\tJMJ2\t24.74\t125.32\t46\tMiyakojima Island\t1\t
TA\tA01\t35.00\t-100.00\t500\tTA test\t1\t
CH\tSAEN\t47.25\t9.34\t2500\tS\u{e4}ntis\t1\t
C\tNUNO\t-33.45\t-70.60\t600\t\u{d1}u\u{f1}oa, Santiago\t1\t
JP\tTKY\t35.71\t139.76\t20\t\u{6771}\u{4eac}\u{5927}\u{5b66}\t1\t
iu\tlowr\t10.00\t10.00\t0\tlowercase codes\t1\t
XX\tDUP\t1.00\t1.00\t0\tfirst\t1\t
XX\tDUP\t1.00\t1.00\t0\tsecond\t1\t
";

    fn codes(hits: &[GlobalStationEntry]) -> Vec<String> {
        hits.iter()
            .map(|e| format!("{}.{} {}", e.net, e.sta, e.name))
            .collect()
    }

    /// Pins the rank order (exact, prefix, network, substring; active
    /// before retired; then net and station, byte order) and the ASCII-only
    /// case folding (non-ASCII letters must match exactly).
    #[test]
    fn search_ranking_snapshot() {
        let cat = GlobalStationCatalog::parse_tsv(RANKING_TSV);
        assert_eq!(cat.len(), 12);
        let q = |query: &str, limit: usize| codes(&cat.search(query, limit));
        assert_eq!(
            q("tato", 10),
            ["IU.TATO Taipei, Taiwan", "TW.TATO Tatun Old"]
        );
        assert_eq!(
            q("TAT", 10),
            [
                "TW.TAT Tatun",
                "IU.TATO Taipei, Taiwan",
                "TW.TATO Tatun Old"
            ]
        );
        assert_eq!(
            q("ta", 10),
            [
                "IU.TATO Taipei, Taiwan",
                "TA.A01 TA test",
                "TW.TAT Tatun",
                "TW.TATO Tatun Old",
            ]
        );
        assert_eq!(q("tiago", 10), ["C.NUNO \u{d1}u\u{f1}oa, Santiago"]);
        assert_eq!(q("ta", 2), ["IU.TATO Taipei, Taiwan", "TA.A01 TA test"]);
        assert_eq!(
            q("jp", 10),
            [
                "JP.JMJ2 Miyakojima Island",
                "JP.TKY \u{6771}\u{4eac}\u{5927}\u{5b66}",
                "JP.JMJ Miyakojima Island",
            ]
        );
        assert_eq!(
            q("JP.JMJ", 10),
            ["JP.JMJ Miyakojima Island", "JP.JMJ2 Miyakojima Island"]
        );
        assert_eq!(
            q("miyako", 10),
            ["JP.JMJ2 Miyakojima Island", "JP.JMJ Miyakojima Island"]
        );
        assert_eq!(q("  Tatun  ", 10), ["TW.TAT Tatun", "TW.TATO Tatun Old"]);
        assert_eq!(q("u.t", 10), ["IU.TATO Taipei, Taiwan"]);
        // Codes fold ASCII case; ties sort by the stored bytes ("IU" < "iu").
        assert_eq!(q("LOWR", 10), ["iu.lowr lowercase codes"]);
        assert_eq!(
            q("IU", 10),
            ["IU.TATO Taipei, Taiwan", "iu.lowr lowercase codes"]
        );
        // Duplicate ids keep file order (stable sort).
        assert_eq!(q("dup", 10), ["XX.DUP first", "XX.DUP second"]);
        assert_eq!(
            cat.get(&StationId::new("XX", "DUP")).unwrap().name,
            "second"
        );
        // Every code contains '.', so this lists the whole catalog.
        assert_eq!(
            q(".", 20),
            [
                "C.NUNO \u{d1}u\u{f1}oa, Santiago",
                "CH.SAEN S\u{e4}ntis",
                "IU.TATO Taipei, Taiwan",
                "JP.JMJ2 Miyakojima Island",
                "JP.TKY \u{6771}\u{4eac}\u{5927}\u{5b66}",
                "TA.A01 TA test",
                "TW.TAT Tatun",
                "XX.DUP first",
                "XX.DUP second",
                "iu.lowr lowercase codes",
                "JP.JMJ Miyakojima Island",
                "TW.TATO Tatun Old",
            ]
        );
        assert!(q("", 10).is_empty());
        assert!(q("   ", 10).is_empty());
        assert!(q("tato", 0).is_empty());
        assert!(q("nothing-like-this", 10).is_empty());
    }

    #[test]
    fn search_folds_only_ascii_case_in_non_ascii_queries() {
        let cat = GlobalStationCatalog::parse_tsv(RANKING_TSV);
        let q = |query: &str| codes(&cat.search(query, 10));
        // ASCII letters fold, the non-ASCII ones must match exactly.
        assert_eq!(q("s\u{e4}ntis"), ["CH.SAEN S\u{e4}ntis"]);
        assert_eq!(q("S\u{e4}NTIS"), ["CH.SAEN S\u{e4}ntis"]);
        assert!(q("S\u{c4}NTIS").is_empty());
        assert_eq!(q("u\u{f1}oa"), ["C.NUNO \u{d1}u\u{f1}oa, Santiago"]);
        assert!(q("U\u{d1}OA").is_empty());
        assert!(q("\u{f1}u\u{f1}oa").is_empty());
        assert_eq!(
            q("\u{6771}\u{4eac}"),
            ["JP.TKY \u{6771}\u{4eac}\u{5927}\u{5b66}"]
        );
        assert_eq!(q("\u{5b66}"), ["JP.TKY \u{6771}\u{4eac}\u{5927}\u{5b66}"]);
        // A query longer than any name or code.
        assert!(q(&"\u{6771}".repeat(40)).is_empty());
    }

    #[test]
    fn ensure_cached_reuses_existing_disk_file_without_network() {
        let dir = std::env::temp_dir().join(format!("qn-global-cat-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cache = dir.join(GLOBAL_STATIONS_FILENAME);
        std::fs::write(&cache, gzip_bytes(SAMPLE_TSV)).unwrap();

        // Unreachable URL proves no network call is made once cached.
        let cat = GlobalStationCatalog::ensure_cached(
            &cache,
            "http://127.0.0.1:1/never-fetched",
            None,
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(cat.len(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
