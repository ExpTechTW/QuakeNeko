//! The data files of the simulations: where they are and how they are read.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use qn_net::{Gebco, GebcoError, GebcoTile, RepoFile, TILE_BYTES, TSUNAMI_FILES_URL, ensure_files};
use qn_tsunami::bathymetry::{Tile, TileSource};
use qn_tsunami::run::plan_grid;
use qn_tsunami::world::{GLOBAL_DEPTH, PACKS};
use qn_tsunami::{Setup, World};

/// Fetched depths that are kept at most: some 700 tiles of 5°.
const CACHE_BYTES: u64 = 1 << 30;
/// After it was tried in vain the server is left alone for this long. The other
/// grids of the same run ask within a few seconds, a later run after more.
const UNREACHABLE: Duration = Duration::from_secs(10);

/// The folders of the simulations' data.
#[derive(Clone, Debug)]
pub(super) struct Places {
    /// Files every run needs, fetched once.
    packs: PathBuf,
    /// Depths that were fetched for a run.
    cache: PathBuf,
    /// The packs of a source checkout, which are copied. An installed app has
    /// no such folder.
    checkout: PathBuf,
    /// Whether anything may be downloaded.
    online: bool,
}

impl Places {
    /// Under `data_dir`, or under the temporary directory without one.
    pub fn new(data_dir: Option<&Path>, online: bool) -> Self {
        let packs = match data_dir {
            Some(dir) => dir.join("tsunami"),
            None => std::env::temp_dir().join("quakeneko-tsunami"),
        };
        Self {
            cache: packs.join("cache"),
            packs,
            checkout: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/tsunami"),
            online,
        }
    }

    /// Fetches the packs that are not there or damaged and opens them. `progress`
    /// gets bytes done and bytes in all. Only the depths of the whole Earth are
    /// indispensable: without another pack the world says what it lacks.
    pub fn load(
        &self,
        progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<World, String> {
        // Offline the copies are made and the download is cancelled before it
        // begins.
        let never = AtomicBool::new(true);
        let fetched = ensure_files(
            &self.packs,
            &PACKS.map(|pack| RepoFile {
                name: pack.file,
                bytes: pack.bytes,
                crc32: pack.crc32,
            }),
            Some(&self.checkout),
            TSUNAMI_FILES_URL,
            progress,
            if self.online { cancel } else { &never },
        );
        if let Err(text) = &fetched {
            log::warn!("tsunami data: {text}");
        }
        let mut world = World::open(&self.packs, &self.cache).map_err(|err| err.to_string())?;
        if world.missing.contains(&GLOBAL_DEPTH) {
            return Err(fetched
                .err()
                .unwrap_or_else(|| format!("{} is not there", GLOBAL_DEPTH.file)));
        }
        if self.online {
            world.bathymetry = world.bathymetry.online(Online::new(Gebco::default()));
        }
        Ok(world)
    }
}

/// Depths from GEBCO's server.
struct Online {
    client: Gebco,
    /// When there was no connection, and what was said.
    failed: Mutex<Option<(Instant, String)>>,
}

impl Online {
    fn new(client: Gebco) -> Self {
        Self {
            client,
            failed: Mutex::new(None),
        }
    }
}

impl TileSource for Online {
    fn tiles(
        &self,
        tiles: &[Tile],
        cache: &Path,
        progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<Vec<Vec<i16>>, String> {
        let tiles: Vec<GebcoTile> = tiles.iter().copied().map(gebco).collect();
        let failed = || self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, text)) = &*failed()
            && at.elapsed() < UNREACHABLE
            && !tiles.iter().all(|tile| tile.is_kept(cache))
        {
            return Err(text.clone());
        }
        let cells = self.client.tiles(&tiles, cache, progress, cancel);
        // The run has read what it needs.
        trim(cache, CACHE_BYTES);
        cells.map_err(|err| {
            let text = err.to_string();
            if matches!(err, GebcoError::Connection(_)) {
                *failed() = Some((Instant::now(), text.clone()));
            }
            text
        })
    }

    fn is_kept(&self, tile: Tile, cache: &Path) -> bool {
        gebco(tile).is_kept(cache)
    }
}

fn gebco(tile: Tile) -> GebcoTile {
    GebcoTile {
        cells_per_degree: tile.cells_per_degree,
        col: tile.col,
        row: tile.row,
    }
}

/// Bytes a run of `setup` will have to download.
pub(super) fn download_bytes(world: &World, setup: &Setup) -> u64 {
    let tiles: HashSet<Tile> = setup
        .grids
        .iter()
        .filter_map(|plan| plan_grid(plan).ok())
        .flat_map(|grid| world.bathymetry.missing_tiles(&grid))
        .collect();
    tiles.len() as u64 * TILE_BYTES
}

/// Removes the files in the folders of `cache` that were not used for longest,
/// until the others have at most `most` bytes. What cannot be read or removed
/// stays: it is only a cache.
fn trim(cache: &Path, most: u64) {
    let list = |folder: &Path| std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<(SystemTime, u64, PathBuf)> = list(cache)
        .flat_map(|folder| list(&folder.path()))
        .filter_map(|file| {
            let about = file.metadata().ok().filter(|m| m.is_file())?;
            Some((about.modified().ok()?, about.len(), file.path()))
        })
        .collect();
    files.sort();
    let mut bytes: u64 = files.iter().map(|file| file.1).sum();
    for (_, size, path) in files {
        if bytes <= most {
            break;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => bytes -= size,
            Err(err) => log::warn!("tsunami cache: {}: {err}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use qn_tsunami::setup::{Detail, Entry};
    use qn_tsunami::world::Pack;

    use super::*;

    /// A folder of this test that is gone when it ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("qn-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn load(places: &Places) -> Result<World, String> {
        places.load(&mut |_, _| {}, &AtomicBool::new(false))
    }

    #[test]
    fn a_checkout_fills_the_folder_without_a_network() {
        let dir = Folder::new("tsunami-packs");
        let world = load(&Places::new(Some(&dir.0), false)).unwrap();
        assert!(world.missing.is_empty());
        assert!(!world.stations.is_empty() && !world.zones.is_empty());
        for pack in PACKS {
            let copied = std::fs::metadata(dir.0.join("tsunami").join(pack.file)).unwrap();
            assert_eq!(copied.len(), pack.bytes, "{}", pack.file);
        }
    }

    /// The size is right, so only the checksum tells.
    #[test]
    fn a_damaged_pack_is_replaced_and_no_optional_one_stops_the_rest() {
        let dir = Folder::new("tsunami-damaged");
        let mut places = Places::new(Some(&dir.0), false);
        load(&places).unwrap();
        let damage = |pack: &Pack| {
            let path = places.packs.join(pack.file);
            let mut content = std::fs::read(&path).unwrap();
            let last = content.len() - 1;
            content[last / 2] ^= 1;
            std::fs::write(path, content).unwrap();
        };
        PACKS.iter().for_each(damage);
        assert!(load(&places).unwrap().missing.is_empty());
        for pack in PACKS {
            let [ours, whole] = [&places.packs, &places.checkout]
                .map(|folder| std::fs::read(folder.join(pack.file)).unwrap());
            assert!(ours == whole, "{}", pack.file);
        }

        // Nothing replaces them now.
        PACKS[1..].iter().for_each(damage);
        places.checkout = PathBuf::from("/nonexistent");
        let world = load(&places).unwrap();
        assert_eq!(world.missing, PACKS[1..]);
        let global = places.packs.join(GLOBAL_DEPTH.file);
        std::fs::write(&global, vec![0; GLOBAL_DEPTH.bytes as usize]).unwrap();
        assert!(load(&places).is_err());
    }

    /// Nobody listens at the address.
    #[test]
    fn a_server_that_is_not_reached_is_not_tried_for_every_grid() {
        let dir = Folder::new("tsunami-unreachable");
        let pause = Duration::from_millis(300);
        let online = Online::new(Gebco::new("http://127.0.0.1:1/g.nc").with_pauses(pause));
        let ask = |col| {
            let tile = Tile {
                cells_per_degree: 60,
                col,
                row: 0,
            };
            let started = Instant::now();
            let go = AtomicBool::new(false);
            let answer = online.tiles(&[tile], &dir.0, &mut |_, _| {}, &go);
            (answer.unwrap_err(), started.elapsed())
        };
        let (first, took) = ask(0);
        assert!(took >= 3 * pause, "{took:?}");
        let (next, took) = ask(1);
        assert!(took < pause, "{took:?}");
        assert_eq!(first, next);
        // A later run asks again.
        let earlier = Instant::now().checked_sub(UNREACHABLE).unwrap();
        online.failed.lock().unwrap().as_mut().unwrap().0 = earlier;
        assert!(ask(1).1 >= 3 * pause);
    }

    #[test]
    fn the_download_is_the_tiles_that_are_not_kept() {
        let dir = Folder::new("tsunami-tiles");
        let mut places = Places::new(Some(&dir.0), false);
        let mut request = crate::tsunami::tests::request("a");
        request.run.detail = Some(Entry::user(Detail::Standard));
        let world = load(&places).unwrap();
        let setup = qn_tsunami::resolve(&request, Some(&world)).unwrap();
        // Nothing is fetched offline.
        assert_eq!(download_bytes(&world, &setup), 0);
        places.online = true;
        let world = load(&places).unwrap();
        let bytes = download_bytes(&world, &setup);
        assert!(bytes > 0 && bytes.is_multiple_of(TILE_BYTES), "{bytes}");
        let grids = setup.grids.iter().map(|g| plan_grid(g).unwrap());
        let tile = grids
            .flat_map(|g| world.bathymetry.missing_tiles(&g))
            .next()
            .unwrap();
        let kept = places.cache.join(format!(
            "gebco-2026/{}-{:02}-{:02}.tile",
            tile.cells_per_degree, tile.col, tile.row
        ));
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(kept, b"tile").unwrap();
        assert_eq!(download_bytes(&world, &setup), bytes - TILE_BYTES);
    }

    #[test]
    fn the_oldest_files_of_the_cache_go_first() {
        let dir = Folder::new("tsunami-cache");
        let folder = dir.0.join("gebco-2026");
        std::fs::create_dir_all(&folder).unwrap();
        // Written in another order than their age.
        for (name, age) in [("b", 200), ("c", 100), ("a", 300)] {
            let path = folder.join(name);
            std::fs::write(&path, [0; 10]).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        let left = || {
            let files = std::fs::read_dir(&folder).unwrap();
            let mut names: Vec<_> = files.map(|f| f.unwrap().file_name()).collect();
            names.sort();
            names
        };
        trim(&dir.0, 30);
        assert_eq!(left(), ["a", "b", "c"]);
        trim(&dir.0, 25);
        assert_eq!(left(), ["b", "c"]);
        trim(&dir.0, 0);
        assert!(left().is_empty());
        trim(Path::new("/nonexistent"), 0);
    }

    #[test]
    fn only_the_depths_of_the_earth_are_indispensable() {
        let dir = Folder::new("tsunami-gaps");
        let mut places = Places::new(Some(&dir.0), false);
        let checkout = std::mem::replace(&mut places.checkout, PathBuf::from("/nonexistent"));
        assert_eq!(load(&places).err(), Some("cancelled".into()));
        std::fs::create_dir_all(&places.packs).unwrap();
        let file = GLOBAL_DEPTH.file;
        std::fs::copy(checkout.join(file), places.packs.join(file)).unwrap();
        let world = load(&places).unwrap();
        assert_eq!(world.missing.len(), PACKS.len() - 1);
    }
}
