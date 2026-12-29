//! Data files of this repository that the app downloads once.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::download::{SILENCE, agent, get, write_whole};

/// Where the files of `data/tsunami/` are.
pub const TSUNAMI_FILES_URL: &str =
    "https://raw.githubusercontent.com/ExpTechTW/QuakeNeko/main/data/tsunami";

/// A file of this repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepoFile<'a> {
    pub name: &'a str,
    pub bytes: u64,
    /// CRC-32 of the content, as in gzip.
    pub crc32: u32,
}

impl RepoFile<'_> {
    /// Says what is wrong with `content`.
    fn check(&self, content: &[u8]) -> Result<(), String> {
        let (n, bytes) = (content.len() as u64, self.bytes);
        if n != bytes {
            return Err(format!("{n} bytes instead of {bytes}"));
        }
        let mut crc = flate2::Crc::new();
        crc.update(content);
        if crc.sum() != self.crc32 {
            return Err("damaged: the checksum is another".into());
        }
        Ok(())
    }

    /// The content of `path` when it is this file.
    fn read(&self, path: &Path) -> Result<Vec<u8>, String> {
        let content = std::fs::read(path).map_err(|e| e.to_string())?;
        self.check(&content).map(|()| content)
    }
}

/// Makes sure that every one of `files` is in `folder`, whole.
///
/// Every file is read and checked each time. A good one is left as it is.
/// Otherwise it is copied from `seed`, the folder of a checkout, or downloaded from
/// `url`; a damaged one that cannot be replaced is removed. `progress` gets bytes
/// done and bytes in all of what has to be downloaded; `cancel` is looked at between
/// reads. When a file fails the others are still fetched, and the first failure is
/// returned.
pub fn ensure_files(
    folder: &Path,
    files: &[RepoFile<'_>],
    seed: Option<&Path>,
    url: &str,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut wanted = Vec::new();
    let mut result = Ok(());
    for file in files {
        let path = folder.join(file.name);
        match file.read(&path) {
            Ok(_) => continue,
            Err(e) if path.is_file() => {
                log::warn!("{}: {e}; it is fetched again", path.display());
                if let Err(e) = std::fs::remove_file(&path) {
                    log::warn!("{}: {e}", path.display());
                }
            }
            Err(_) => {}
        }
        match seed.and_then(|seed| file.read(&seed.join(file.name)).ok()) {
            Some(copy) => {
                let copied = write_whole(&path, &copy).map_err(|e| format!("{}: {e}", file.name));
                result = result.and(copied);
            }
            None => wanted.push((file, path)),
        }
    }
    let mut total: u64 = wanted.iter().map(|(file, _)| file.bytes).sum();
    let agent = agent(SILENCE);
    let mut before = 0;
    for (file, path) in wanted {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let address = format!("{url}/{}", file.name);
        let mut done = |n: u64| progress(before + n, total);
        let got = get(&agent, &address, file.bytes, &mut done, cancel)
            .map_err(|e| e.message)
            .and_then(|body| {
                file.check(&body)?;
                write_whole(&path, &body).map_err(|e| e.to_string())
            });
        match got {
            Ok(()) => before += file.bytes,
            Err(e) => {
                total -= file.bytes;
                result = result.and(Err(format!("{}: {e}", file.name)));
            }
        }
    }
    result
}
