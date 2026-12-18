//! Response files told from everything else a user drops on a window.
//!
//! A review desk takes waveforms and instrument responses in one drop. The
//! waveforms go to the waveform import as before; the response files are
//! asked about first (use them for now, or save them). The decision is made
//! from the start of each file, never its name:
//!
//! - **FDSN StationXML**: the `<FDSNStationXML>` root or the StationXML
//!   namespace;
//! - **SeisComP XML**: the `<seiscomp>` root or the SeisComP namespace, with
//!   an `<Inventory>` (an event export holds no response);
//! - **SEED RESP**: a blockette line of a channel or its stages (`B050F03`,
//!   `B052F…`, `B053F…`, `B054F…`, `B058F…`).
//!
//! miniSEED, SAC and the text waveform formats match none of these.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::{is_seiscomp_xml, is_station_xml, parse_blockette_line};

/// The bytes read from the start of a file to classify it.
pub const SNIFF_BYTES: usize = 8 * 1024;

/// The files a drop's folders are searched through, all folders together;
/// files past it are not classified.
pub const MAX_DROP_FILES: usize = 5000;

/// The deepest folder level searched below a dropped folder.
const MAX_DROP_DEPTH: usize = 32;

/// The blockettes of a SEED RESP channel: station (050), channel (052),
/// poles and zeros (053), coefficients (054) and gain (058).
const RESP_BLOCKETTES: [&str; 5] = ["050", "052", "053", "054", "058"];

/// Dropped paths split by what they hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DroppedPaths {
    /// Response files: dropped ones, and those found in dropped folders (at
    /// any depth), sorted.
    pub responses: Vec<PathBuf>,
    /// Everything else, for the waveform import. A dropped file or a folder
    /// without a response file stays as it was dropped; a folder holding
    /// response files is replaced by its own other files, the ones a
    /// waveform import of the folder reads (it does not descend).
    pub others: Vec<PathBuf>,
}

/// True when `head`, the start of a file, is a response file the importer
/// reads: StationXML, SeisComP XML with an inventory, or SEED RESP text.
pub fn looks_like_response(head: &[u8]) -> bool {
    // A multi-byte character cut by the end of the head is dropped; a file
    // that is not UTF-8 text from its start (miniSEED, SAC) is not one.
    let text = match std::str::from_utf8(head) {
        Ok(text) => text,
        Err(err) if err.error_len().is_none() => {
            std::str::from_utf8(&head[..err.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return false,
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.is_empty() {
        return false;
    }
    if text.starts_with('<') {
        if is_station_xml(text) {
            return true;
        }
        return is_seiscomp_xml(text)
            && (text.contains("<Inventory") || text.contains(":Inventory"));
    }
    text.lines().any(|line| {
        parse_blockette_line(line.trim_start())
            .is_some_and(|(kind, _, _)| RESP_BLOCKETTES.contains(&kind.as_str()))
    })
}

/// True when the file at `path` is a response file ([`looks_like_response`]
/// of its first [`SNIFF_BYTES`]). A file that cannot be read is not one.
pub fn is_response_file(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    let limit = u64::try_from(SNIFF_BYTES).unwrap_or(u64::MAX);
    if file.take(limit).read_to_end(&mut head).is_err() {
        return false;
    }
    looks_like_response(&head)
}

/// Splits dropped `paths` into response files and everything else
/// ([`DroppedPaths`]). Folders are searched recursively, skipping hidden
/// entries and symbolic links to folders, through at most
/// [`MAX_DROP_FILES`] files in all. Blank paths are left out.
pub fn classify_dropped_paths(paths: &[PathBuf]) -> DroppedPaths {
    let mut out = DroppedPaths::default();
    let mut budget = MAX_DROP_FILES;
    for path in paths {
        if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
            continue;
        }
        if path.is_dir() {
            let mut visited = Vec::new();
            walk(path, 0, &mut budget, &mut visited);
            if !visited.iter().any(|(_, response)| *response) {
                out.others.push(path.clone());
                continue;
            }
            for (file, response) in visited {
                if response {
                    out.responses.push(file);
                } else if file.parent() == Some(path.as_path()) {
                    out.others.push(file);
                }
            }
        } else if is_response_file(path) {
            out.responses.push(path.clone());
        } else {
            out.others.push(path.clone());
        }
    }
    out.responses.sort();
    out.responses.dedup();
    out
}

/// Classifies the files of `dir` into `visited`, its own files before those
/// of its folders, until `budget` files have been read.
fn walk(dir: &Path, depth: usize, budget: &mut usize, visited: &mut Vec<(PathBuf, bool)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            folders.push(path);
        } else if path.is_file() {
            // A file, or a link to one.
            files.push(path);
        }
    }
    files.sort();
    folders.sort();
    for file in files {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let response = is_response_file(&file);
        visited.push((file, response));
    }
    if depth >= MAX_DROP_DEPTH {
        return;
    }
    for folder in folders {
        walk(&folder, depth + 1, budget, visited);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATIONXML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1" schemaVersion="1.2">
  <Source>test</Source>
  <Network code="TW"><Station code="SNIF">
    <Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>500.0</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#;

    const PREFIXED_STATIONXML: &str = r#"<?xml version="1.0"?>
<fsx:FDSNStationXML xmlns:fsx="http://www.fdsn.org/xml/station/1" schemaVersion="1.1">
  <fsx:Network code="TW"/>
</fsx:FDSNStationXML>"#;

    const SC3ML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<seiscomp xmlns="http://geofon.gfz-potsdam.de/ns/seiscomp3-schema/0.10" version="0.10">
  <Inventory>
    <network code="CN"/>
  </Inventory>
</seiscomp>"#;

    const SC3ML_EVENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<seiscomp xmlns="http://geofon.gfz-potsdam.de/ns/seiscomp3-schema/0.10" version="0.10">
  <EventParameters><event publicID="ev1"/></EventParameters>
</seiscomp>"#;

    const RESP: &str = "#\t\t<< IRIS SEED Reader, Release 5.0 >>\n\
#\t\t======== CHANNEL RESPONSE DATA ========\n\
B050F03     Station:     ALS\n\
B050F16     Network:     TW\n\
B052F03     Location:    10\n\
B052F04     Channel:     HHZ\n";

    const RESP_STAGES_ONLY: &str = "B053F03     Transfer function type:  A\n\
B058F04     Gain:                    1000.0\n";

    /// The first 64 bytes of a miniSEED 2 record: the ASCII fixed header
    /// fields, then binary.
    fn mseed_record() -> Vec<u8> {
        let mut rec = b"000001D TATO 00BHZIU".to_vec();
        rec.extend_from_slice(&[0x07, 0xE4, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00]);
        rec.extend_from_slice(&[0x00, 0x00, 0x01, 0x90, 0x00, 0x14, 0xFF, 0xFF]);
        rec.extend_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        rec.extend_from_slice(&[0x00, 0x40, 0x00, 0x30, 0x03, 0xE8, 0x00, 0x00]);
        rec.resize(512, 0xA5);
        rec
    }

    /// A fresh temp directory of this test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "qn-resp-sniff-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn looks_like_response_tells_the_three_formats_from_waveforms() {
        assert!(looks_like_response(STATIONXML.as_bytes()));
        assert!(looks_like_response(PREFIXED_STATIONXML.as_bytes()));
        assert!(looks_like_response(SC3ML.as_bytes()));
        assert!(looks_like_response(RESP.as_bytes()));
        assert!(looks_like_response(RESP_STAGES_ONLY.as_bytes()));
        let bom = format!("\u{feff}\n  {STATIONXML}");
        assert!(
            looks_like_response(bom.as_bytes()),
            "a BOM and blank lines first"
        );

        assert!(
            !looks_like_response(SC3ML_EVENTS.as_bytes()),
            "no inventory"
        );
        assert!(!looks_like_response(&mseed_record()), "miniSEED");
        assert!(!looks_like_response(b""));
        assert!(!looks_like_response(b"   \n"));
        assert!(!looks_like_response(b"<html><body>B050F03</body></html>"));
        assert!(!looks_like_response(
            b"time,amplitude\n2020-01-01T00:00:00,1.0\n"
        ));
        assert!(!looks_like_response(b"B050 not a blockette line\n"));
        assert!(!looks_like_response(b"B099F03     Something:  else\n"));
    }

    #[test]
    fn looks_like_response_reads_a_head_cut_inside_a_character() {
        let mut text = RESP.as_bytes().to_vec();
        text.extend_from_slice("# 響應".as_bytes());
        let cut = text.len() - 1;
        assert!(looks_like_response(&text[..cut]));
        // Bytes that are not UTF-8 before the end are not text.
        let mut bad = vec![0xFF, 0xFE];
        bad.extend_from_slice(RESP.as_bytes());
        assert!(!looks_like_response(&bad));
    }

    #[test]
    fn is_response_file_reads_only_the_start_of_a_file() {
        let dir = temp_dir("file");
        let xml = dir.join("TW.xml");
        fs::write(&xml, STATIONXML).expect("write");
        let mseed = dir.join("TW.SNIF.mseed");
        fs::write(&mseed, mseed_record()).expect("write");
        // A blockette line past the sniffed head is not seen.
        let late = dir.join("late.txt");
        let mut body = "x\n".repeat(SNIFF_BYTES);
        body.push_str(RESP);
        fs::write(&late, body).expect("write");

        assert!(is_response_file(&xml));
        assert!(!is_response_file(&mseed));
        assert!(!is_response_file(&late));
        assert!(!is_response_file(&dir.join("missing.xml")));
        assert!(!is_response_file(&dir), "a folder");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_dropped_paths_splits_files_and_searches_folders() {
        let dir = temp_dir("classify");
        // Loose files.
        let xml = dir.join("loose.xml");
        fs::write(&xml, STATIONXML).expect("write");
        let wave = dir.join("loose.mseed");
        fs::write(&wave, mseed_record()).expect("write");
        // A folder of waveforms only: dropped as it is.
        let waves = dir.join("waves");
        fs::create_dir_all(&waves).expect("mkdir");
        fs::write(waves.join("a.mseed"), mseed_record()).expect("write");
        // A folder of both, with responses deeper down and hidden entries.
        let mixed = dir.join("mixed");
        let deep = mixed.join("resp").join("deeper");
        fs::create_dir_all(&deep).expect("mkdir");
        fs::create_dir_all(mixed.join(".hidden")).expect("mkdir");
        fs::write(mixed.join("b.mseed"), mseed_record()).expect("write");
        fs::write(mixed.join("RESP.TW.ALS.10.HHZ"), RESP).expect("write");
        fs::write(mixed.join(".DS_Store"), RESP).expect("write");
        fs::write(mixed.join(".hidden").join("x.xml"), STATIONXML).expect("write");
        fs::write(mixed.join("resp").join("cn.xml"), SC3ML).expect("write");
        fs::write(mixed.join("resp").join("c.mseed"), mseed_record()).expect("write");
        fs::write(deep.join("tw.xml"), STATIONXML).expect("write");

        let got = classify_dropped_paths(&[
            xml.clone(),
            wave.clone(),
            waves.clone(),
            mixed.clone(),
            PathBuf::from("  "),
            dir.join("missing.mseed"),
        ]);
        assert_eq!(
            got.responses,
            vec![
                xml,
                mixed.join("RESP.TW.ALS.10.HHZ"),
                deep.join("tw.xml"),
                mixed.join("resp").join("cn.xml"),
            ]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
        );
        assert_eq!(
            got.others,
            vec![
                wave,
                waves,
                // The mixed folder's own waveform; `resp/c.mseed` is below
                // what a waveform import of the folder reads.
                mixed.join("b.mseed"),
                dir.join("missing.mseed"),
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_dropped_paths_stops_searching_after_the_file_budget() {
        let dir = temp_dir("budget");
        let mut budget = 3;
        for name in ["a.xml", "b.xml", "c.xml", "d.xml"] {
            fs::write(dir.join(name), STATIONXML).expect("write");
        }
        let mut visited = Vec::new();
        walk(&dir, 0, &mut budget, &mut visited);
        assert_eq!(visited.len(), 3);
        assert_eq!(budget, 0);
        assert!(visited.iter().all(|(_, response)| *response));
        let _ = fs::remove_dir_all(&dir);
    }
}
