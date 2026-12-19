//! Gzip for the travel-time catalogue's data files ([`crate::catalog`]).
//!
//! Every bundled data file is stored gzip-compressed by [`compress`], which
//! is deterministic: no time stamp (`mtime` 0), no stored file name, the
//! "unknown" operating system byte and the best compression level of the
//! one deflate implementation the workspace builds, so compressing the same
//! bytes again gives the same file, byte for byte. The loaders read through
//! [`read`] and [`read_to_string`], which take a gzip file or a plain one
//! alike (told apart by the gzip magic), so a user's own uncompressed model
//! still loads.

use std::io::{Read, Write};
use std::path::Path;

use flate2::{Compression, GzBuilder, read::MultiGzDecoder};

use crate::error::VelocityError;

/// The two bytes every gzip stream starts with.
pub const MAGIC: [u8; 2] = [0x1f, 0x8b];

/// The gzip header's operating-system byte [`compress`] writes: 255,
/// "unknown", the same on every platform.
const OS_UNKNOWN: u8 = 255;

/// Whether `bytes` start like a gzip stream.
pub fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC)
}

/// `data` gzip-compressed, deterministically (see the module docs).
pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut enc = GzBuilder::new()
        .mtime(0)
        .operating_system(OS_UNKNOWN)
        .write(Vec::with_capacity(data.len() / 2), Compression::best());
    // Writing to a Vec cannot fail.
    enc.write_all(data).expect("gzip into memory");
    enc.finish().expect("gzip into memory")
}

/// The bytes of the gzip stream `gz` (all its members, as `gunzip` reads
/// them).
pub fn decompress(gz: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(gz.len() * 3);
    MultiGzDecoder::new(gz).read_to_end(&mut out)?;
    Ok(out)
}

/// `bytes`, decompressed when they are a gzip stream; `origin` names them
/// in errors.
pub fn decode(origin: &Path, bytes: Vec<u8>) -> Result<Vec<u8>, VelocityError> {
    if is_gzip(&bytes) {
        decompress(&bytes).map_err(|e| VelocityError::io(origin, e))
    } else {
        Ok(bytes)
    }
}

/// The file at `path`, decompressed when it is gzip.
pub fn read(path: impl AsRef<Path>) -> Result<Vec<u8>, VelocityError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|e| VelocityError::io(path, e))?;
    decode(path, bytes)
}

/// The text file at `path`, decompressed when it is gzip.
pub fn read_to_string(path: impl AsRef<Path>) -> Result<String, VelocityError> {
    let path = path.as_ref();
    String::from_utf8(read(path)?).map_err(|e| {
        VelocityError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidData, e.utf8_error()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_determinism() {
        let data: Vec<u8> = (0..50_000u32)
            .flat_map(|i| (i % 251).to_le_bytes())
            .collect();
        let a = compress(&data);
        assert!(is_gzip(&a));
        assert!(a.len() < data.len() / 4, "{}", a.len());
        assert_eq!(compress(&data), a, "the same bytes compress the same");
        assert_eq!(decompress(&a).unwrap(), data);
        // The header: deflate, no flags (no file name), mtime 0, OS unknown.
        assert_eq!(&a[..4], &[0x1f, 0x8b, 8, 0]);
        assert_eq!(&a[4..8], &[0, 0, 0, 0]);
        assert_eq!(a[9], OS_UNKNOWN);
        assert_eq!(decompress(&compress(b"")).unwrap(), b"");
    }

    #[test]
    fn plain_and_gzip_files_read_alike() {
        let dir = std::env::temp_dir().join(format!("qn-velocity-gz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = "0.0 5.0 3.0\n10.0 6.0 3.5\n";
        let plain = dir.join("m.vel");
        let packed = dir.join("m.vel.gz");
        std::fs::write(&plain, text).unwrap();
        std::fs::write(&packed, compress(text.as_bytes())).unwrap();
        assert_eq!(read_to_string(&plain).unwrap(), text);
        assert_eq!(read_to_string(&packed).unwrap(), text);
        assert_eq!(read(&packed).unwrap(), text.as_bytes());
        // A broken stream and a missing file are I/O errors.
        let broken = dir.join("broken.gz");
        std::fs::write(&broken, [0x1f, 0x8b, 8, 0, 1, 2]).unwrap();
        assert!(matches!(read(&broken), Err(VelocityError::Io { .. })));
        assert!(matches!(
            read(dir.join("missing.gz")),
            Err(VelocityError::Io { .. })
        ));
        let latin1 = dir.join("latin1.txt.gz");
        std::fs::write(&latin1, compress(&[0xff, 0xfe, b'x'])).unwrap();
        assert!(matches!(
            read_to_string(&latin1),
            Err(VelocityError::Io { .. })
        ));
        std::fs::remove_dir_all(&dir).ok();
    }
}
