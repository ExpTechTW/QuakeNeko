//! Which tiles the camera needs, and what stands in for a tile still loading.
//!
//! Tile choice follows MapLibre (as TREM-Lite native does): vector sources use
//! z = floor(zoom), the DEM z = round(zoom), all 512 px tiles, overscaled past
//! each source's max zoom. While a tile loads, a loaded ancestor (up to six
//! levels) or its loaded children stand in, so a pan or zoom leaves no hole.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::camera::Camera;
use crate::{basemap, streets, terrain};

/// A tile address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TileId {
    /// Zoom level.
    pub z: u8,
    /// Column.
    pub x: u32,
    /// Row (north at 0).
    pub y: u32,
}

impl TileId {
    /// A tile address.
    pub const fn new(z: u8, x: u32, y: u32) -> Self {
        Self { z, x, y }
    }

    /// The tile one level up, `None` at z0.
    pub fn parent(self) -> Option<Self> {
        (self.z > 0).then(|| Self {
            z: self.z - 1,
            x: self.x / 2,
            y: self.y / 2,
        })
    }

    /// The four tiles one level down.
    pub fn children(self) -> [Self; 4] {
        let (z, x, y) = (self.z + 1, self.x * 2, self.y * 2);
        [
            Self { z, x, y },
            Self { z, x: x + 1, y },
            Self { z, x, y: y + 1 },
            Self {
                z,
                x: x + 1,
                y: y + 1,
            },
        ]
    }

    /// The tile's north-west corner in Mercator 0..1, and its size.
    pub fn merc_rect(self) -> (f64, f64, f64) {
        let n = f64::from(1u32 << self.z);
        (f64::from(self.x) / n, f64::from(self.y) / n, 1.0 / n)
    }
}

/// A tile source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Source {
    /// The ExpTech basemap (MVT, global, z ≤ 9).
    Basemap,
    /// ExpTech terrain-RGB (PNG, around Taiwan, z ≤ 11).
    Terrain,
    /// DPIP's OSM street map (MVT, Taiwan, z ≤ 14).
    Streets,
}

impl Source {
    /// Every source.
    pub const ALL: [Source; 3] = [Source::Basemap, Source::Terrain, Source::Streets];

    /// Highest zoom with tiles.
    pub fn max_zoom(self) -> u8 {
        match self {
            Source::Basemap => basemap::MAX_ZOOM,
            Source::Terrain => terrain::MAX_ZOOM,
            Source::Streets => streets::MAX_ZOOM,
        }
    }

    /// URL template with `{z}`, `{x}`, `{y}`.
    pub fn url_template(self) -> &'static str {
        match self {
            Source::Basemap => basemap::URL,
            Source::Terrain => terrain::URL,
            Source::Streets => streets::URL,
        }
    }

    /// The URL of one tile.
    pub fn url(self, id: TileId) -> String {
        self.url_template()
            .replace("{z}", &id.z.to_string())
            .replace("{x}", &id.x.to_string())
            .replace("{y}", &id.y.to_string())
    }

    /// File extension of its tiles.
    pub fn extension(self) -> &'static str {
        match self {
            Source::Terrain => "png",
            _ => "pbf",
        }
    }

    /// Directory name in caches and fixtures.
    pub fn dir(self) -> &'static str {
        match self {
            Source::Basemap => "basemap",
            Source::Terrain => "terrain",
            Source::Streets => "streets",
        }
    }

    /// The tile level for a camera zoom: floor for vectors, round for the DEM,
    /// capped at the source's max (overzoom).
    pub fn level(self, zoom: f64) -> u8 {
        let z = match self {
            Source::Terrain => zoom.round(),
            _ => zoom.floor(),
        };
        (z.max(0.0) as u8).min(self.max_zoom())
    }

    /// Whether the source can have this tile.
    pub fn covers(self, id: TileId) -> bool {
        match self {
            Source::Basemap => true,
            Source::Terrain => terrain::in_bounds(id.z, id.x, id.y),
            Source::Streets => streets::in_bounds(id.z, id.x, id.y),
        }
    }
}

/// The tiles at level `z` the camera sees, row by row. No wrap: columns are
/// clamped to the world, and an edge exactly on a tile border takes no extra tile.
pub fn covering(camera: &Camera, z: u8, out: &mut Vec<TileId>) {
    out.clear();
    let n = 1i64 << z;
    let (left, top) = camera.screen_to_merc(0.0, 0.0);
    let (right, bottom) = camera.screen_to_merc(camera.width, camera.height);
    let span = n as f64;
    let last = |v: f64| (v * span).ceil() as i64 - 1;
    let x0 = ((left * span).floor() as i64).clamp(0, n - 1);
    let x1 = last(right).clamp(0, n - 1);
    let y0 = ((top * span).floor() as i64).clamp(0, n - 1);
    let y1 = last(bottom).clamp(0, n - 1);
    if right <= 0.0 || left >= 1.0 || bottom <= 0.0 || top >= 1.0 {
        return;
    }
    for y in y0..=y1 {
        for x in x0..=x1 {
            out.push(TileId {
                z,
                x: x as u32,
                y: y as u32,
            });
        }
    }
}

/// A tile's state in a cache, for [`choose`].
pub trait Readiness {
    /// Loaded and drawable.
    fn ready(&self) -> bool;
    /// Known to have nothing.
    fn empty(&self) -> bool;
}

/// What to draw for `wanted`: each tile if ready, else its nearest ready ancestor
/// (up to six levels), else its ready children. `mark` is called on everything
/// drawn and wanted; `out` is sorted parents first so children overdraw them.
pub fn choose<S: Readiness>(
    wanted: &[TileId],
    slots: &HashMap<TileId, S>,
    scratch: &mut HashSet<TileId>,
    out: &mut Vec<TileId>,
) {
    scratch.clear();
    out.clear();
    let ready = |id: &TileId| slots.get(id).is_some_and(Readiness::ready);
    for &id in wanted {
        if ready(&id) {
            scratch.insert(id);
            continue;
        }
        if slots.get(&id).is_some_and(Readiness::empty) {
            continue;
        }
        let mut found = false;
        let mut up = id.parent();
        let mut steps = 0;
        while let Some(parent) = up {
            if ready(&parent) {
                scratch.insert(parent);
                found = true;
                break;
            }
            steps += 1;
            if steps >= 6 {
                break;
            }
            up = parent.parent();
        }
        if !found && id.z < 22 {
            for child in id.children() {
                if ready(&child) {
                    scratch.insert(child);
                }
            }
        }
    }
    out.extend(scratch.iter().copied());
    out.sort();
}

/// Evicts least-recently-used entries not used at `tick` until `bytes ≤ budget`.
/// Returns what was evicted. `entries` yields `(key, last_used, size)`.
pub fn evict_lru<K: Copy + Ord>(
    entries: impl Iterator<Item = (K, u64, u64)>,
    bytes: u64,
    budget: u64,
    tick: u64,
) -> Vec<K> {
    if bytes <= budget {
        return Vec::new();
    }
    let mut candidates: Vec<(u64, K, u64)> = entries
        .filter(|(_, used, _)| *used != tick)
        .map(|(k, used, size)| (used, k, size))
        .collect();
    candidates.sort();
    let mut left = bytes;
    let mut out = Vec::new();
    for (_, key, size) in candidates {
        if left <= budget {
            break;
        }
        left = left.saturating_sub(size);
        out.push(key);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    enum S {
        Loading,
        Empty,
        Ready,
    }

    impl Readiness for S {
        fn ready(&self) -> bool {
            matches!(self, S::Ready)
        }
        fn empty(&self) -> bool {
            matches!(self, S::Empty)
        }
    }

    #[test]
    fn zoom_levels_follow_maplibre_and_overzoom() {
        assert_eq!(Source::Basemap.level(6.8), 6);
        assert_eq!(Source::Basemap.level(11.5), 9);
        assert_eq!(Source::Terrain.level(6.8), 7);
        assert_eq!(Source::Terrain.level(12.0), 11);
        assert_eq!(Source::Streets.level(13.9), 13);
        assert_eq!(Source::Streets.level(17.0), 14);
        assert_eq!(Source::Basemap.level(-3.0), 0);
    }

    #[test]
    fn urls_and_dirs() {
        let id = TileId::new(7, 107, 55);
        assert_eq!(
            Source::Basemap.url(id),
            "https://static.lb.exptech.dev/api/v1/map/tiles/7/107/55.pbf"
        );
        assert!(
            Source::Terrain
                .url(id)
                .ends_with("/map/terrain/7/107/55.png")
        );
        assert!(Source::Streets.url(id).ends_with("/map/gsi/7/107/55.pbf"));
        assert_eq!(Source::Terrain.extension(), "png");
        assert_eq!(Source::Streets.dir(), "streets");
    }

    #[test]
    fn the_tiles_of_the_initial_view_cover_taiwan() {
        let cam = Camera::new(121.6, 23.5, 6.8, 1280.0, 815.0);
        let mut tiles = Vec::new();
        covering(&cam, 6, &mut tiles);
        // lon 121.6 at z6 is column 53, lat 23.5 row 27.
        assert!(tiles.contains(&TileId::new(6, 53, 27)));
        assert!(tiles.iter().all(|t| t.z == 6));
        // Rows then columns, no duplicates.
        let mut sorted = tiles.clone();
        sorted.sort_by_key(|t| (t.y, t.x));
        sorted.dedup();
        assert_eq!(sorted, tiles);
    }

    #[test]
    fn a_view_exactly_on_one_tile_takes_only_that_tile() {
        // The centre of 13/6863/3533, 512×512 px at zoom 13.
        let (tx, ty) = (6863.5 / 8192.0, 3533.5 / 8192.0);
        let mut cam = Camera::new(0.0, 0.0, 13.0, 512.0, 512.0);
        cam.x = tx;
        cam.y = ty;
        let mut tiles = Vec::new();
        covering(&cam, 13, &mut tiles);
        assert_eq!(tiles, [TileId::new(13, 6863, 3533)]);
        covering(&cam, 9, &mut tiles);
        assert_eq!(tiles, [TileId::new(9, 428, 220)]);
    }

    #[test]
    fn covering_is_clamped_to_the_world() {
        let cam = Camera::new(0.0, 0.0, 2.0, 4000.0, 4000.0);
        let mut tiles = Vec::new();
        covering(&cam, 2, &mut tiles);
        assert_eq!(tiles.len(), 16, "the whole z2 world once");
        let far = Camera::new(180.0, 0.0, 2.0, 100.0, 100.0);
        covering(&far, 2, &mut tiles);
        assert!(tiles.iter().all(|t| t.x == 3));
    }

    #[test]
    fn a_loading_tile_is_stood_in_for_by_its_parent_then_its_children() {
        let id = TileId::new(7, 107, 55);
        let mut slots: HashMap<TileId, S> = HashMap::new();
        let (mut scratch, mut out) = (HashSet::new(), Vec::new());
        slots.insert(id, S::Loading);
        choose(&[id], &slots, &mut scratch, &mut out);
        assert!(out.is_empty());
        let parent = id.parent().unwrap();
        slots.insert(parent, S::Ready);
        choose(&[id], &slots, &mut scratch, &mut out);
        assert_eq!(out, vec![parent]);
        slots.remove(&parent);
        let kids = id.children();
        slots.insert(kids[1], S::Ready);
        choose(&[id], &slots, &mut scratch, &mut out);
        assert_eq!(out, vec![kids[1]]);
        slots.insert(id, S::Ready);
        choose(&[id], &slots, &mut scratch, &mut out);
        assert_eq!(out, vec![id]);
        // An empty tile draws nothing, not even a parent.
        slots.insert(id, S::Empty);
        slots.insert(parent, S::Ready);
        choose(&[id], &slots, &mut scratch, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn parents_sort_before_children() {
        let id = TileId::new(8, 214, 110);
        let mut slots: HashMap<TileId, S> = HashMap::new();
        slots.insert(id.parent().unwrap(), S::Ready);
        let other = TileId::new(8, 215, 110);
        slots.insert(other, S::Ready);
        let (mut scratch, mut out) = (HashSet::new(), Vec::new());
        choose(&[id, other], &slots, &mut scratch, &mut out);
        assert_eq!(out, vec![id.parent().unwrap(), other]);
    }

    #[test]
    fn eviction_keeps_what_this_frame_uses_and_goes_oldest_first() {
        let entries = [(1u8, 1u64, 10u64), (2, 2, 10), (3, 3, 10)];
        let evicted = evict_lru(entries.iter().copied(), 30, 15, 3);
        assert_eq!(evicted, vec![1, 2]);
        assert!(evict_lru(entries.iter().copied(), 30, 30, 3).is_empty());
        // Nothing to give back when everything is in use.
        assert!(evict_lru(entries.iter().map(|e| (e.0, 9, e.2)), 30, 1, 9).is_empty());
    }

    #[test]
    fn tile_family() {
        let id = TileId::new(1, 1, 0);
        assert_eq!(id.parent(), Some(TileId::new(0, 0, 0)));
        assert_eq!(TileId::new(0, 0, 0).parent(), None);
        assert!(id.children().iter().all(|c| c.parent() == Some(id)));
        let (x, y, s) = id.merc_rect();
        assert_eq!((x, y, s), (0.5, 0.0, 0.5));
    }
}
