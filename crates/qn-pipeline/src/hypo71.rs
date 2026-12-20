//! HYPO71 text formats: the phase cards a HYPO71 run reads, and the summary
//! card it writes for a solution.
//!
//! Phase card (Lee & Lahr 1975; the column layout of USGS's Java HYPO71,
//! which Swarm runs, reads it with
//! `(2A4,T8,F1.0,T10,I8,I2,F5.2,T32,F5.2,A4,T40,F1.0,T44,F4.0,F3.2,…,T71,F5.0)`):
//!
//! | columns | content |
//! |---|---|
//! | 1–4 | station code (left-justified) |
//! | 5–8 | P remark: onset `I`/`E` (5), `P` (6), first motion `U`/`D` (7), weight 0–4 (8) |
//! | 10–17 | year (2 digits), month, day, hour of the P minute |
//! | 18–19 | minute |
//! | 20–24 | P seconds, `F5.2` |
//! | 32–36 | S seconds from the same minute, `F5.2` (may exceed 60) |
//! | 37–40 | S remark: onset, `S`, first motion, weight |
//! | 44–47, 48–50, 71–75 | amplitude, period, F−P duration: left blank |
//!
//! One card per station (P and S together), in P-time order; a blank card
//! ends the event. A station with S but no P gets P weight 4 (not used) on
//! the S minute. An S more than 99.99 s after the P minute does not fit and
//! is left off. Times are rounded to 0.01 s before the minute is chosen, so
//! seconds never read 60.00.
//!
//! Summary card (the Java HYPO71's
//! `(I6,1X,2I2,F6.2,I3,A,F5.2,I4,A,F5.2,1X,F6.2,A1,A6,I3,I4,F5.1,F5.2,2A5,3A1)`):
//! date `YYMMDD` (1–6), `HHMM` (8–11), seconds (12–17), latitude degrees
//! (18–20), hemisphere `N`/`S` (21), minutes (22–26), longitude degrees
//! (27–30), `E`/`W` (31), minutes (32–36), depth km (38–43), `*` when the
//! depth was held fixed (44), the headline magnitude
//! ([`crate::magnitude::headline_magnitude`]; 45–50, blank without one), number
//! of phases used (51–53), gap (54–57), DMIN km (58–62), RMS s (63–67), ERH
//! and ERZ km (68–72, 73–77, blank when undetermined), and in 78–80 the
//! quality `A`–`D` followed by its fit (QS) and geometry (QD) parts. HYPO71
//! itself writes `-` between degrees and minutes; QuakeNeko writes the
//! hemisphere there so the sign survives. A value too wide for its field is
//! written as asterisks, as Fortran does.

use std::collections::BTreeMap;

use qn_core::time::civil_from_days;
use qn_core::{Epoch, Event, Onset, Phase, Pick, Polarity, StationId};
use serde::{Deserialize, Serialize};

use crate::error::{PipelineError, Result};

/// Options for the phase cards.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hypo71Options {
    /// Cut station codes longer than HYPO71's four characters instead of
    /// failing. Default false.
    pub truncate_codes: bool,
}

/// Fortran `Fw.d`: right-justified, asterisks when it does not fit or is not
/// finite.
fn fortran_f(x: f64, w: usize, d: usize) -> String {
    let s = format!("{x:w$.d$}");
    if !x.is_finite() || s.len() > w {
        "*".repeat(w)
    } else {
        s
    }
}

/// Fortran `Iw`.
fn fortran_i(x: i64, w: usize) -> String {
    let s = format!("{x:w$}");
    if s.len() > w { "*".repeat(w) } else { s }
}

/// Calendar fields of a whole-minute epoch: (yy, mm, dd, hh, mi).
fn minute_fields(minute_epoch: i64) -> (i64, u32, u32, u32, u32) {
    let days = minute_epoch.div_euclid(1440);
    let mins = minute_epoch.rem_euclid(1440);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, (mins / 60) as u32, (mins % 60) as u32)
}

/// Rounds to centiseconds: (whole minutes since the epoch, centiseconds in it).
fn centi(t: Epoch) -> Result<(i64, i64)> {
    if !t.is_finite() || t.abs() > 1e13 {
        return Err(PipelineError::Export(format!("time {t} cannot be written")));
    }
    let cs = (t * 100.0).round() as i64;
    Ok((cs.div_euclid(6000), cs.rem_euclid(6000)))
}

fn onset_char(o: Onset) -> char {
    match o {
        Onset::Impulsive => 'I',
        Onset::Emergent => 'E',
        Onset::Questionable => ' ',
    }
}

fn motion_char(p: Polarity) -> char {
    p.as_char()
}

fn remark(p: &Pick) -> String {
    format!(
        "{}{}{}{}",
        onset_char(p.onset),
        p.phase.as_char(),
        motion_char(p.polarity),
        p.weight.min(4)
    )
}

fn station_code(id: &StationId, opts: &Hypo71Options) -> Result<String> {
    let n = id.sta.chars().count();
    if n > 4 && !opts.truncate_codes {
        return Err(PipelineError::Export(format!(
            "station code {:?} is longer than HYPO71's 4 characters",
            id.sta
        )));
    }
    Ok(format!("{:<4}", id.sta.chars().take(4).collect::<String>()))
}

/// The phase cards of one event, ending with a blank card.
pub fn hypo71_phase_cards(event: &Event, opts: &Hypo71Options) -> Result<String> {
    // Per station: its (earliest) P and S.
    let mut by_sta: BTreeMap<StationId, (Option<&Pick>, Option<&Pick>)> = BTreeMap::new();
    for p in &event.picks {
        let e = by_sta.entry(p.nslc.station_id()).or_default();
        let slot = match p.phase {
            Phase::P => &mut e.0,
            Phase::S => &mut e.1,
        };
        if slot.is_none_or(|q| p.time < q.time) {
            *slot = Some(p);
        }
    }
    let mut cards: Vec<(Epoch, String)> = Vec::new();
    for (id, (p, s)) in by_sta {
        let code = station_code(&id, opts)?;
        let (minute, p_cs, prmk) = match (p, s) {
            (Some(p), _) => {
                let (m, cs) = centi(p.time)?;
                (m, Some(cs), remark(p))
            }
            (None, Some(s)) => {
                let (m, _) = centi(s.time)?;
                (m, None, "   4".to_owned())
            }
            (None, None) => continue,
        };
        let (y, mo, d, h, mi) = minute_fields(minute);
        let mut card = format!(
            "{code}{prmk} {:02}{:02}{:02}{:02}{:02}",
            y.rem_euclid(100),
            mo,
            d,
            h,
            mi
        );
        match p_cs {
            Some(cs) => card.push_str(&fortran_f(cs as f64 / 100.0, 5, 2)),
            None => card.push_str("     "),
        }
        if let Some(s) = s {
            let (sm, scs) = centi(s.time)?;
            let rel = (sm - minute) * 6000 + scs;
            if (0..=9999).contains(&rel) {
                card.push_str(&" ".repeat(7)); // 25–31
                card.push_str(&fortran_f(rel as f64 / 100.0, 5, 2));
                card.push_str(&remark(s));
            }
        }
        let t = p.or(s).map_or(0.0, |k| k.time);
        cards.push((t, card.trim_end().to_owned()));
    }
    cards.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = String::new();
    for (_, c) in cards {
        out.push_str(&c);
        out.push('\n');
    }
    out.push('\n');
    Ok(out)
}

/// The phase cards of several events, one after another.
pub fn hypo71_phase_file(events: &[Event], opts: &Hypo71Options) -> Result<String> {
    let mut out = String::new();
    for e in events {
        out.push_str(&hypo71_phase_cards(e, opts)?);
    }
    Ok(out)
}

/// Degrees and minutes of |v| rounded to 0.01′.
fn deg_min(v: f64) -> (i64, f64) {
    let cm = (v.abs() * 6000.0).round() as i64;
    (cm / 6000, (cm % 6000) as f64 / 100.0)
}

/// The summary card of the event's origin (no trailing newline). Errors
/// without an origin or with a non-finite origin time or position.
pub fn hypo71_summary_line(event: &Event) -> Result<String> {
    let o = event
        .origin
        .as_ref()
        .ok_or_else(|| PipelineError::Export("event has no origin".into()))?;
    let h = &o.hypo;
    if !(h.lat.is_finite() && h.lon.is_finite() && h.depth_km.is_finite()) {
        return Err(PipelineError::Export(
            "origin position is not finite".into(),
        ));
    }
    let (minute, cs) = centi(h.time)?;
    let (y, mo, d, hh, mi) = minute_fields(minute);
    let (lad, lam) = deg_min(h.lat);
    let (lod, lom) = deg_min(h.lon);
    let ns = if h.lat < 0.0 { 'S' } else { 'N' };
    let ew = if h.lon < 0.0 { 'W' } else { 'E' };
    let mag = crate::magnitude::event_headline(event, &[])
        .filter(|m| m.value.is_finite())
        .map_or_else(|| " ".repeat(6), |m| fortran_f(m.value, 6, 2));
    let opt = |v: f64| {
        if v.is_finite() {
            fortran_f(v, 5, 1)
        } else {
            " ".repeat(5)
        }
    };
    let q = |c: char| if c.is_ascii_alphabetic() { c } else { ' ' };
    let gap = if o.gap_deg.is_finite() {
        fortran_i(o.gap_deg.round() as i64, 4)
    } else {
        " ".repeat(4)
    };
    Ok(format!(
        "{:02}{:02}{:02} {:02}{:02}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{}{}{}{}{}",
        y.rem_euclid(100),
        mo,
        d,
        hh,
        mi,
        fortran_f(cs as f64 / 100.0, 6, 2),
        fortran_i(lad, 3),
        ns,
        fortran_f(lam, 5, 2),
        fortran_i(lod, 4),
        ew,
        fortran_f(lom, 5, 2),
        fortran_f(h.depth_km, 6, 2),
        if o.depth_fixed { '*' } else { ' ' },
        mag,
        fortran_i(o.n_phases() as i64, 3),
        gap,
        if o.dmin_km.is_finite() {
            fortran_f(o.dmin_km, 5, 1)
        } else {
            " ".repeat(5)
        },
        if o.rms.is_finite() {
            fortran_f(o.rms, 5, 2)
        } else {
            " ".repeat(5)
        },
        opt(o.erh_km),
        opt(o.erz_km),
        q(o.quality),
        q(o.quality_fit),
        q(o.quality_geometry),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::time::from_ymdhms;
    use qn_core::{Hypocenter, MagType, Magnitude, Nslc, Origin};

    fn pick(sta: &str, cha: &str, ph: Phase, t: f64) -> Pick {
        Pick::manual(Nslc::new("TW", sta, "", cha), ph, t)
    }

    fn event() -> Event {
        let t0 = from_ymdhms(2026, 9, 28, 18, 20, 45.234);
        let mut p1 = pick("NACB", "HHZ", Phase::P, t0 + 5.678);
        p1.polarity = Polarity::Up;
        let mut s1 = pick("NACB", "HHN", Phase::S, t0 + 10.0);
        s1.onset = Onset::Emergent;
        s1.weight = 2;
        let mut p2 = pick("EGC", "HHZ", Phase::P, t0 + 4.999);
        p2.onset = Onset::Emergent;
        p2.polarity = Polarity::Down;
        p2.weight = 1;
        let s3 = pick("HWA", "HHE", Phase::S, t0 + 20.0);
        Event {
            picks: vec![p1, s1, p2, s3],
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: t0,
                    lat: 23.74337,
                    lon: 121.80782,
                    depth_km: 16.92,
                },
                rms: 0.24,
                erh_km: 0.7,
                erz_km: f64::NAN,
                gap_deg: 139.9,
                dmin_km: 25.4,
                quality: 'C',
                quality_fit: 'B',
                quality_geometry: 'C',
                n_p: 70,
                n_s: 73,
                ..Default::default()
            }),
            magnitudes: vec![Magnitude {
                mag_type: MagType::ML,
                value: 5.2116,
                uncertainty: 0.2,
                station_magnitudes: vec![],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn phase_cards_columns() {
        let text = hypo71_phase_cards(&event(), &Hypo71Options::default()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert_eq!(lines[3], "", "blank card ends the event");
        // P-time order: EGC (P 18:20:50.233), NACB (50.912), HWA (S only)
        assert_eq!(lines[0], "EGC EPD1 260928182050.23");
        assert_eq!(lines[1], "NACBIPU0 260928182050.91       55.23ES 2");
        // columns: station 1–4, remark 5–8, date 10–17, minute 18–19, sec 20–24, S 32–36, SRMK 37–40
        let l = lines[1];
        assert_eq!(&l[0..4], "NACB");
        assert_eq!(&l[4..8], "IPU0");
        assert_eq!(&l[8..9], " ");
        assert_eq!(&l[9..17], "26092818");
        assert_eq!(&l[17..19], "20");
        assert_eq!(&l[19..24], "50.91");
        assert_eq!(&l[31..36], "55.23");
        assert_eq!(&l[36..40], "ES 2");
        // S-only station: P weight 4, S seconds on its own minute
        assert_eq!(
            lines[2],
            format!("HWA    4 2609281821{} 5.23IS 0", " ".repeat(12))
        );
        assert_eq!(&lines[2][31..36], " 5.23");
    }

    #[test]
    fn rounding_long_codes_and_far_s() {
        let t = from_ymdhms(2026, 12, 31, 23, 59, 59.996);
        let mut e = Event {
            picks: vec![
                pick("ABCDE", "HHZ", Phase::P, t),
                pick("ABCDE", "HHN", Phase::S, t + 200.0),
            ],
            ..Default::default()
        };
        assert!(hypo71_phase_cards(&e, &Hypo71Options::default()).is_err());
        let opts = Hypo71Options {
            truncate_codes: true,
        };
        let text = hypo71_phase_cards(&e, &opts).unwrap();
        // 23:59:59.996 rounds to 00:00:00.00 of the new year; the S does not fit
        assert_eq!(text.lines().next().unwrap(), "ABCDIP 0 2701010000 0.00");
        e.picks[0].time = f64::NAN;
        assert!(hypo71_phase_cards(&e, &opts).is_err());
        assert_eq!(hypo71_phase_cards(&Event::default(), &opts).unwrap(), "\n");
        let two = hypo71_phase_file(&[event(), event()], &opts).unwrap();
        assert_eq!(two.lines().filter(|l| l.is_empty()).count(), 2);
    }

    #[test]
    fn summary_card_columns() {
        let s = hypo71_summary_line(&event()).unwrap();
        assert_eq!(
            s,
            "260928 1820 45.23 23N44.60 121E48.47  16.92   5.21143 140 25.4 0.24  0.7     CBC"
        );
        assert_eq!(s.len(), 80);
        assert_eq!(&s[17..20], " 23");
        assert_eq!(&s[20..21], "N");
        assert_eq!(&s[37..43], " 16.92");
        assert_eq!(&s[44..50], "  5.21");
        assert_eq!(&s[50..53], "143");
        assert_eq!(&s[77..80], "CBC");
        let mut e = event();
        let o = e.origin.as_mut().unwrap();
        o.hypo.lat = -12.5;
        o.hypo.lon = -77.25;
        o.depth_fixed = true;
        o.hypo.depth_km = 12345.0;
        e.magnitudes.clear();
        let s = hypo71_summary_line(&e).unwrap();
        assert_eq!(&s[17..36], " 12S30.00  77W15.00");
        assert_eq!(&s[37..50], "*******      ");
        assert!(hypo71_summary_line(&Event::default()).is_err());
        e.origin.as_mut().unwrap().hypo.lat = f64::NAN;
        assert!(hypo71_summary_line(&e).is_err());
    }

    /// The magnitude column is the headline: ML before Mw; without ML or a
    /// local Mw, an Mwp of 6.5 or more from four stations before Mj; a
    /// lower-bound Mw (6.58 by value) gives way to it.
    #[test]
    fn summary_card_writes_the_headline_magnitude() {
        let counted = |mag_type: MagType, value: f64, n: usize| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: (0..n)
                .map(|i| qn_core::StationMagnitude {
                    station: qn_core::StationId::new("IU", &format!("S{i}")),
                    channel: "BHZ".into(),
                    mag_type,
                    value,
                    amplitude: f64::NAN,
                    period: None,
                    distance_km: 5_000.0,
                    used: true,
                })
                .collect(),
        };
        let column = |mags: Vec<Magnitude>| {
            let mut e = event();
            e.magnitudes = mags;
            hypo71_summary_line(&e).unwrap()[44..50].to_string()
        };
        assert_eq!(
            column(vec![
                counted(MagType::ML, 5.21, 9),
                counted(MagType::Mw, 5.04, 6)
            ]),
            "  5.21"
        );
        assert_eq!(
            column(vec![
                counted(MagType::Mj, 7.51, 20),
                counted(MagType::Mwp, 7.15, 30)
            ]),
            "  7.15"
        );
        assert_eq!(
            column(vec![
                counted(MagType::Mj, 7.51, 20),
                counted(MagType::Mwp, 7.15, 3)
            ]),
            "  7.51"
        );
        assert_eq!(
            column(vec![
                counted(MagType::Mw, 6.58, 6),
                counted(MagType::Mwp, 7.15, 30),
                counted(MagType::Mwpd, 7.11, 30),
            ]),
            "  7.15"
        );
    }

    /// Verbatim copy of `minute_fields` before it used qn-core's calendar.
    fn old_minute_fields(minute_epoch: i64) -> (i64, u32, u32, u32, u32) {
        let days = minute_epoch.div_euclid(1440);
        let mins = minute_epoch.rem_euclid(1440);
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let y = yoe + era * 400 + i64::from(m <= 2);
        (y, m, d, (mins / 60) as u32, (mins % 60) as u32)
    }

    #[test]
    fn minute_fields_match_the_inline_calendar() {
        // Every day of 1700–2300 at a varying minute, then the whole range
        // `centi` lets through (|t| ≤ 1e13 s) in coarse steps.
        let dense = (-98_000_i64..=120_000).map(|d| d * 1440 + (d * 37).rem_euclid(1440));
        let coarse = (-1_000_i64..=1_000).map(|k| k * 166_666_667 + k.rem_euclid(1440));
        for m in dense.chain(coarse) {
            assert_eq!(minute_fields(m), old_minute_fields(m), "{m}");
        }
    }

    #[test]
    fn helpers() {
        assert_eq!(fortran_f(1.23456, 5, 2), " 1.23");
        assert_eq!(fortran_f(123.456, 5, 2), "*****");
        assert_eq!(fortran_f(f64::NAN, 4, 1), "****");
        assert_eq!(fortran_i(12, 3), " 12");
        assert_eq!(fortran_i(1234, 3), "***");
        assert_eq!(minute_fields(0), (1970, 1, 1, 0, 0));
        let t = from_ymdhms(2024, 2, 29, 13, 7, 0.0);
        assert_eq!(minute_fields((t / 60.0) as i64), (2024, 2, 29, 13, 7));
        assert_eq!(deg_min(23.74337), (23, 44.6));
        assert_eq!(deg_min(23.99999), (24, 0.0));
    }
}
