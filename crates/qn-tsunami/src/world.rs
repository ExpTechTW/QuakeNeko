//! The data files a run needs.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use flate2::read::GzDecoder;

use crate::Error;
use crate::bathymetry::Bathymetry;
use crate::coast::{Station, Zone};
use crate::slab::Slabs;

/// A file of `data/tsunami/` that the app downloads once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pack {
    pub file: &'static str,
    /// Size of the file. A file that changes gets a new name, so that an older
    /// version of the app still finds its own.
    pub bytes: u64,
    /// CRC-32 of the file (`tool/data/tsunami/README.md`).
    pub crc32: u32,
}

pub const GLOBAL_DEPTH: Pack = Pack {
    file: "gebco-2026-4min.bin",
    bytes: 4_570_423,
    crc32: 0x7178_f31d,
};
pub const WEST_PACIFIC_DEPTH: Pack = Pack {
    file: "gebco-2026-1min-west-pacific.bin",
    bytes: 6_685_334,
    crc32: 0x4b9b_cadc,
};
pub const SLABS: Pack = Pack {
    file: "slab2.bin.gz",
    bytes: 366_992,
    crc32: 0x3891_dfbb,
};
pub const STATIONS: Pack = Pack {
    file: "stations.tsv.gz",
    bytes: 27_013,
    crc32: 0x3523_c70e,
};
pub const ZONES: Pack = Pack {
    file: "zones.tsv.gz",
    bytes: 40_638,
    crc32: 0x0ccc_7298,
};
/// All of them, what every run needs first.
pub const PACKS: [Pack; 5] = [GLOBAL_DEPTH, SLABS, STATIONS, ZONES, WEST_PACIFIC_DEPTH];

pub struct World {
    pub bathymetry: Bathymetry,
    pub slabs: Slabs,
    pub stations: Vec<Station>,
    pub zones: Vec<Zone>,
    /// The packs that are not there or cannot be read. Their part of the world is
    /// empty: without [`GLOBAL_DEPTH`] no run is possible, without the others a run
    /// has less to go by and less to report.
    pub missing: Vec<Pack>,
}

impl World {
    /// Reads what is needed before a run. `packs` holds the files that were
    /// downloaded once, `cache` what is fetched for a run. A file that is not
    /// there or that is damaged is listed in [`World::missing`]; only a damaged
    /// [`GLOBAL_DEPTH`] is an error.
    pub fn open(packs: &Path, cache: &Path) -> Result<Self, Error> {
        let bathymetry = Bathymetry::open(packs, cache)?;
        let slabs = Slabs::read(&packs.join(SLABS.file)).ok().flatten();
        let stations = Station::read(&packs.join(STATIONS.file)).ok().flatten();
        let zones = Zone::read(&packs.join(ZONES.file)).ok().flatten();
        let there = [
            (GLOBAL_DEPTH, bathymetry.has(GLOBAL_DEPTH)),
            (SLABS, slabs.is_some()),
            (STATIONS, stations.is_some()),
            (ZONES, zones.is_some()),
            (WEST_PACIFIC_DEPTH, bathymetry.has(WEST_PACIFIC_DEPTH)),
        ];
        Ok(Self {
            bathymetry,
            slabs: slabs.unwrap_or_default(),
            stations: stations.unwrap_or_default(),
            zones: zones.unwrap_or_default(),
            missing: there
                .into_iter()
                .filter_map(|(pack, there)| (!there).then_some(pack))
                .collect(),
        })
    }

    /// A world with nothing but a sea whose depth at (longitude, latitude) is a
    /// formula, for tests.
    pub fn formula(depth: impl Fn(f64, f64) -> f64 + Send + Sync + 'static) -> Self {
        Self {
            bathymetry: Bathymetry::formula(depth),
            slabs: Slabs::default(),
            stations: Vec::new(),
            zones: Vec::new(),
            missing: Vec::new(),
        }
    }
}

/// The content of a gzip file. `None` when there is no such file.
pub(crate) fn read_gzip(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    /// More than any pack holds, for a damaged file.
    const MOST: u64 = 64 << 20;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    GzDecoder::new(file)
        .take(MOST)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Bathymetry(format!("{}: {e}", path.display())))?;
    Ok(Some(bytes))
}

/// Little-endian numbers from the front of a slice.
pub(crate) struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.take(2)?.try_into().ok().map(u16::from_le_bytes)
    }

    pub fn i32(&mut self) -> Option<i32> {
        self.take(4)?.try_into().ok().map(i32::from_le_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packs_of_the_repository_open_and_are_those_of_the_list() {
        let folder = crate::pack::tests::folder();
        for pack in PACKS {
            let content = std::fs::read(folder.join(pack.file)).unwrap();
            let mut crc = flate2::Crc::new();
            crc.update(&content);
            let is = (content.len() as u64, crc.sum());
            assert_eq!(is, (pack.bytes, pack.crc32), "{}: {is:#x?}", pack.file);
        }
        let world = World::open(&folder, Path::new("/nonexistent")).unwrap();
        assert!(world.missing.is_empty() && !world.slabs.is_empty());
        assert_eq!(world.zones.len(), 72);
        assert!(world.stations.len() > 1200);
    }

    #[test]
    fn a_damaged_pack_is_as_good_as_none() {
        let folder = std::env::temp_dir().join(format!("qn-damaged-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let whole = crate::pack::tests::folder();
        std::fs::copy(
            whole.join(GLOBAL_DEPTH.file),
            folder.join(GLOBAL_DEPTH.file),
        )
        .unwrap();
        for pack in &PACKS[1..] {
            let mut content = std::fs::read(whole.join(pack.file)).unwrap();
            content[..20].fill(0);
            std::fs::write(folder.join(pack.file), content).unwrap();
        }
        let world = World::open(&folder, &folder).unwrap();
        assert_eq!(world.missing, PACKS[1..]);
        std::fs::write(folder.join(GLOBAL_DEPTH.file), b"QNDP").unwrap();
        assert!(World::open(&folder, &folder).is_err());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_first_start_without_a_network_gives_an_empty_world() {
        let none = Path::new("/nonexistent");
        let world = World::open(none, none).unwrap();
        assert_eq!(world.missing, PACKS);
        assert!(world.slabs.is_empty() && world.stations.is_empty() && world.zones.is_empty());
    }
}
