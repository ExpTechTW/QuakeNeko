//! Event files: JSON save/load (qn-pipeline's events document), HYPO71 phase cards and a
//! picks CSV.
//!
//! Pure formatting plus small, atomic file helpers for the real backend.
//!
//! # HYPO71 phase card columns (1-based)
//!
//! | cols  | content                                                   |
//! |-------|-----------------------------------------------------------|
//! | 1–4   | station code (left-justified, truncated to 4)             |
//! | 5–8   | P remark: onset (`I`/`E`), `P`, first motion (`U`/`D`/blank), weight 0–4 |
//! | 9     | blank                                                     |
//! | 10–19 | `yymmddhhmm` of the reference minute (UTC)                |
//! | 20–24 | P seconds after the reference minute (`F5.2`)             |
//! | 25–31 | blank                                                     |
//! | 32–36 | S seconds after the same reference minute (`F5.2`; may exceed 60) |
//! | 37–40 | S remark: onset, `S`, first motion, weight                |
//!
//! The reference minute is that of the P pick (of the S pick for S-only stations, whose P
//! fields are left blank). An S pick more than 99.99 s after the reference minute is omitted.
//! Each event ends with a blank line.

use std::io::Write;
use std::path::Path;

use anyhow::Context;
use qn_core::{Event, Phase, Pick, PickSource, StationId};

/// Writes `contents` to `path` atomically (temporary file in the same directory, then rename).
pub fn write_atomic(path: &Path, contents: &[u8]) -> anyhow::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    {
        let mut f =
            std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(contents)?;
        f.sync_all().ok();
    }
    std::fs::rename(&tmp, path).with_context(|| format!("renaming to {}", path.display()))?;
    Ok(())
}

/// Saves an event as a qn-pipeline events document (pretty JSON, atomically; NaN-safe).
pub fn save_event_json(path: &Path, event: &Event) -> anyhow::Result<()> {
    let json = qn_pipeline::event_json::event_to_json(event)?;
    write_atomic(path, json.as_bytes())
}

/// Loads an event saved by [`save_event_json`] (or an older bare-event file).
pub fn load_event_json(path: &Path) -> anyhow::Result<Event> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    qn_pipeline::event_json::event_from_json(&text)
        .with_context(|| format!("parsing {}", path.display()))
}

fn remark(p: &Pick) -> String {
    p.remark()
}

/// The P and S picks per station, stations ordered by first arrival.
fn picks_by_station(event: &Event) -> Vec<(StationId, Option<&Pick>, Option<&Pick>)> {
    let mut rows: Vec<(StationId, Option<&Pick>, Option<&Pick>)> = Vec::new();
    for p in &event.picks {
        let sid = p.nslc.station_id();
        let idx = match rows.iter().position(|r| r.0 == sid) {
            Some(i) => i,
            None => {
                rows.push((sid, None, None));
                rows.len() - 1
            }
        };
        let slot = if p.phase == Phase::P {
            &mut rows[idx].1
        } else {
            &mut rows[idx].2
        };
        // Prefer the vertical channel for P and keep the first pick otherwise.
        if slot.is_none()
            || (p.phase == Phase::P
                && p.nslc.is_vertical()
                && !slot.is_some_and(|s| s.nslc.is_vertical()))
        {
            *slot = Some(p);
        }
    }
    let first = |r: &(StationId, Option<&Pick>, Option<&Pick>)| {
        r.1.or(r.2).map(|p| p.time).unwrap_or(f64::INFINITY)
    };
    rows.sort_by(|a, b| first(a).total_cmp(&first(b)));
    rows
}

/// HYPO71 phase cards for an event (see the module docs for the columns).
pub fn hypo71_phase_lines(event: &Event) -> String {
    let mut out = String::new();
    for (sid, p, s) in picks_by_station(event) {
        let Some(reference) = p.or(s) else { continue };
        let minute = (reference.time / 60.0).floor() * 60.0;
        let stamp = qn_core::time::format(minute, "%y%m%d%H%M");
        let sta: String = sid.sta.chars().take(4).collect();
        let (p_remark, p_sec) = match p {
            Some(p) => (remark(p), format!("{:5.2}", p.time - minute)),
            None => ("    ".to_string(), "     ".to_string()),
        };
        let mut line = format!("{sta:<4}{p_remark} {stamp}{p_sec}");
        if let Some(s) = s {
            let sec = s.time - minute;
            if sec < 99.995 {
                line.push_str(&format!("       {sec:5.2}{}", remark(s)));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push('\n');
    out
}

fn source_label(s: &PickSource) -> String {
    match s {
        PickSource::Manual => "manual".into(),
        PickSource::StaLta => "stalta".into(),
        PickSource::Ml(name) => format!("ml:{name}"),
    }
}

/// Picks as CSV with a header line.
pub fn picks_csv(event: &Event) -> String {
    let mut out = String::from(
        "net,sta,loc,cha,phase,time,uncertainty_s,weight,polarity,onset,source,probability\n",
    );
    for p in &event.picks {
        out.push_str(&format!(
            "{},{},{},{},{},{},{:.3},{},{},{},{},{}\n",
            p.nslc.net,
            p.nslc.sta,
            p.nslc.loc,
            p.nslc.cha,
            p.phase,
            qn_core::time::format_iso(p.time),
            p.uncertainty,
            p.weight,
            p.polarity.as_char().to_string().trim(),
            p.onset.as_char(),
            source_label(&p.source),
            p.probability.map(|v| format!("{v:.2}")).unwrap_or_default(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Nslc, Onset, Polarity};

    fn t(h: u32, m: u32, s: f64) -> f64 {
        qn_core::time::from_ymdhms(2024, 4, 2, h, m, s)
    }

    fn sample_event() -> Event {
        let mut p = Pick::manual(Nslc::new("TW", "HWA", "", "HHZ"), Phase::P, t(23, 58, 9.53));
        p.polarity = Polarity::Up;
        p.onset = Onset::Impulsive;
        p.weight = 0;
        let mut s = Pick::manual(
            Nslc::new("TW", "HWA", "", "HHN"),
            Phase::S,
            t(23, 58, 17.25),
        );
        s.onset = Onset::Emergent;
        s.weight = 1;
        let mut p2 = Pick::manual(
            Nslc::new("TW", "EGFH", "", "HHZ"),
            Phase::P,
            t(23, 58, 12.0),
        );
        p2.polarity = Polarity::Down;
        p2.onset = Onset::Emergent;
        p2.weight = 2;
        let mut s3 = Pick::manual(
            Nslc::new("TW", "NACBX", "", "HHE"),
            Phase::S,
            t(23, 59, 1.5),
        );
        s3.onset = Onset::Emergent;
        s3.weight = 3;
        s3.source = PickSource::Ml("PhaseNet ETHZ".into());
        s3.probability = Some(0.8);
        Event {
            picks: vec![s3, p2, s, p],
            ..Default::default()
        }
    }

    #[test]
    fn hypo71_cards_have_documented_columns() {
        let text = hypo71_phase_lines(&sample_event());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "HWA IPU0 2404022358 9.53       17.25ES 1");
        assert_eq!(lines[1], "EGFHEPD2 240402235812.00");
        // S-only station: blank P fields, reference minute of the S pick; code truncated.
        assert_eq!(lines[2], "NACB     2404022359             1.50ES 3");
        assert_eq!(lines[3], "");
        assert_eq!(lines.len(), 4);
        // Column checks on the first card (1-based → 0-based).
        let l = lines[0];
        assert_eq!(&l[4..8], "IPU0");
        assert_eq!(&l[9..19], "2404022358");
        assert_eq!(&l[19..24], " 9.53");
        assert_eq!(&l[31..36], "17.25");
        assert_eq!(&l[36..40], "ES 1");
    }

    #[test]
    fn s_after_next_minute_uses_seconds_above_sixty() {
        let p = Pick::manual(Nslc::new("TW", "TTN", "", "HHZ"), Phase::P, t(10, 0, 55.0));
        let s = Pick::manual(Nslc::new("TW", "TTN", "", "HHE"), Phase::S, t(10, 1, 5.5));
        let text = hypo71_phase_lines(&Event {
            picks: vec![p, s],
            ..Default::default()
        });
        assert!(
            text.lines().next().unwrap().contains("55.00       65.50"),
            "{text}"
        );
    }

    #[test]
    fn json_round_trip_through_a_file() {
        let ev = sample_event();
        let dir = std::env::temp_dir().join(format!("qn-io-test-{}", std::process::id()));
        let path = dir.join("event.json");
        save_event_json(&path, &ev).unwrap();
        let back = load_event_json(&path).unwrap();
        assert_eq!(back, ev);
        // Files written as a bare event (before the events document) still load.
        std::fs::write(dir.join("old.json"), serde_json::to_string(&ev).unwrap()).unwrap();
        assert_eq!(load_event_json(&dir.join("old.json")).unwrap(), ev);
        assert!(load_event_json(&dir.join("missing.json")).is_err());
        std::fs::write(dir.join("bad.json"), "{not json").unwrap();
        assert!(load_event_json(&dir.join("bad.json")).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn csv_has_header_and_rows() {
        let csv = picks_csv(&sample_event());
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 5);
        assert!(lines[0].starts_with("net,sta"));
        assert!(lines[1].contains("NACBX") && lines[1].ends_with("ml:PhaseNet ETHZ,0.80"));
        assert!(
            lines[4].starts_with("TW,HWA,,HHZ,P,2024-04-02T23:58:09.5"),
            "{}",
            lines[4]
        );
        assert!(lines[4].ends_with(",0.050,0,U,I,manual,"), "{}", lines[4]);
    }
}
