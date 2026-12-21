//! What a report says on Discord: the values of one issued report
//! ([`ReportSnapshot`]) and the embed built from them, in zh-TW like the
//! report image.

use chrono::{DateTime, FixedOffset, SecondsFormat};
use qn_core::{DepthSource, Epoch, Magnitude};
use qn_pipeline::realtime::{AutoEvent, ReportKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Embed colours by headline magnitude (Tailwind's 500 shades), and the
/// withdrawn grey.
pub(crate) const COLOR_SLATE: u32 = 0x64748B;
pub(crate) const COLOR_GREEN: u32 = 0x22C55E;
pub(crate) const COLOR_YELLOW: u32 = 0xEAB308;
pub(crate) const COLOR_ORANGE: u32 = 0xF97316;
pub(crate) const COLOR_RED: u32 = 0xEF4444;
pub(crate) const COLOR_GREY: u32 = 0x6B7280;

/// Discord's embed limits.
pub(crate) const MAX_TITLE: usize = 256;
pub(crate) const MAX_DESCRIPTION: usize = 4096;
pub(crate) const MAX_FIELDS: usize = 25;
pub(crate) const MAX_FIELD_NAME: usize = 256;
pub(crate) const MAX_FIELD_VALUE: usize = 1024;
pub(crate) const MAX_FOOTER: usize = 2048;
pub(crate) const MAX_TOTAL: usize = 6000;

/// How many magnitudes 其他規模 lists.
pub(crate) const MAX_OTHER_MAGNITUDES: usize = 6;

/// The attachment the embed's image names.
pub(crate) const IMAGE_NAME: &str = "report.png";

const BASE_NOTE: &str = "QuakeNeko 自動定位結果，未經人工審閱。";
const FINAL_NOTE: &str = "最終報：震波已通過所有連線測站，結果不再更新。";
const WITHDRAWN_NOTE: &str = "此事件已撤銷：後續資料不支持這個事件，先前的報告作廢。";
const TEST_TITLE: &str = "測試訊息｜QuakeNeko Discord 通知";
const TEST_EVENT_NOTE: &str = "這是 QuakeNeko 的測試訊息，用來確認 Discord 通知的設定。\
     以下內容取自最近一筆自動事件，並不是新的地震報告。";
const TEST_SYNTHETIC_NOTE: &str = "這是 QuakeNeko 的測試訊息，用來確認 Discord 通知的設定。\
     以下為示範資料，並不是真實的地震。";

/// One magnitude as the embed shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MagnitudeLine {
    /// `ML`, `Mww`, … ([`qn_core::MagType`]'s `Display`).
    pub label: String,
    pub value: f64,
    /// Shown as `± u` when present.
    pub uncertainty: Option<f64>,
    /// Stations used; shown as `· N 站` when above zero.
    pub stations: usize,
    /// The method saturates: shown as `≥6.6`.
    pub lower_bound: bool,
    /// The value may be inaccurate: prefixed `⚠`.
    pub inaccurate: bool,
}

impl MagnitudeLine {
    fn of(m: &Magnitude, hypo: &qn_core::Hypocenter) -> MagnitudeLine {
        let flags = qn_pipeline::magnitude::magnitude_flags(m, Some(hypo), &[]);
        MagnitudeLine {
            label: m.mag_type.to_string(),
            value: m.value,
            uncertainty: Some(m.uncertainty).filter(|u| u.is_finite() && *u > 0.0),
            stations: m.n_used(),
            lower_bound: flags.lower_bound,
            inaccurate: flags.is_inaccurate(),
        }
    }

    /// `≥6.6` or `4.3`: one decimal, as the report image draws it.
    fn value_text(&self) -> String {
        let sign = if self.lower_bound { "≥" } else { "" };
        format!("{sign}{:.1}", self.value)
    }

    /// `⚠ Mww ≥6.8 ± 0.1 · 12 站`.
    fn text(&self) -> String {
        let mut out = String::new();
        if self.inaccurate {
            out.push_str("⚠ ");
        }
        out.push_str(&format!("{} {}", self.label, self.value_text()));
        if let Some(u) = self.uncertainty {
            out.push_str(&format!(" ± {u:.1}"));
        }
        if self.stations > 0 {
            out.push_str(&format!(" · {} 站", self.stations));
        }
        out
    }

    /// The value as shown, rounded to 0.1: what the colour goes by.
    fn shown_value(&self) -> f64 {
        (self.value * 10.0).round() / 10.0
    }
}

/// Where a test message's content came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TestSource {
    /// The latest automatic event.
    Event,
    /// Made-up values: there was no automatic event.
    Synthetic,
}

/// Everything one issued report shows, read from the automatic event when
/// it was issued. Kept with each posted message, so the message can be
/// restyled when the event is withdrawn later.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReportSnapshot {
    pub event_id: String,
    pub kind: ReportKind,
    /// 1-based position in the event's reports (`AutoEvent::revisions`).
    pub number: usize,
    /// When the report was issued (monitor time), epoch s.
    pub reported_at: Epoch,
    /// The display time zone at the origin time, s east of UTC.
    pub tz_offset_s: i32,
    pub origin_time: Epoch,
    pub lat: f64,
    pub lon: f64,
    /// The Taiwan township, when the epicentre is in one.
    pub place: Option<String>,
    pub depth_km: f64,
    pub depth_fixed: bool,
    /// What decided the depth (the note after it, [`Self::depth_text`]).
    pub depth_source: DepthSource,
    pub erz_km: Option<f64>,
    pub headline: Option<MagnitudeLine>,
    /// The other magnitudes, at most [`MAX_OTHER_MAGNITUDES`].
    pub others: Vec<MagnitudeLine>,
    /// HYPO71 grade `A`–`D`.
    pub quality: Option<String>,
    pub rms_s: Option<f64>,
    pub gap_deg: Option<f64>,
    pub n_p: usize,
    pub n_s: usize,
    pub n_stations: usize,
    /// The velocity model's name.
    pub model: String,
    /// The app's version label, e.g. `26w50a`.
    pub version: String,
    /// Set for a test message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<TestSource>,
}

/// How a message shows a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
    /// As issued.
    Report,
    /// An earlier report of an event withdrawn since: withdrawn style with
    /// its own values.
    Voided,
}

fn finite(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

impl ReportSnapshot {
    /// The report at `index` of `auto.revisions`, `None` when there is no
    /// such report or it has no complete origin. `tz_offset_s` is the
    /// display time zone at the origin time; `version` the app's label.
    pub(crate) fn from_auto(
        auto: &AutoEvent,
        index: usize,
        tz_offset_s: i32,
        version: &str,
    ) -> Option<ReportSnapshot> {
        let record = auto.revisions.get(index)?;
        let origin = record.origin.as_ref()?;
        let hypo = origin.hypo;
        if !(hypo.time.is_finite() && hypo.lat.is_finite() && hypo.lon.is_finite()) {
            return None;
        }
        let headline =
            qn_pipeline::magnitude::headline_magnitude(&record.magnitudes, Some(&hypo), &[]);
        let others = record
            .magnitudes
            .iter()
            .filter(|m| m.value.is_finite())
            .filter(|m| headline.is_none_or(|h| !std::ptr::eq(*m, h)))
            .take(MAX_OTHER_MAGNITUDES)
            .map(|m| MagnitudeLine::of(m, &hypo))
            .collect();
        let place = qn_report::Basemap::embedded()
            .ok()
            .and_then(|map| map.describe_taiwan_place(hypo.lon, hypo.lat))
            .filter(|p| !p.trim().is_empty());
        let model = qn_velocity::Catalog::bundled()
            .find(&origin.velocity_model)
            .map_or_else(|| origin.velocity_model.clone(), |m| m.name.clone());
        Some(ReportSnapshot {
            event_id: auto.id.clone(),
            kind: record.kind,
            number: index + 1,
            reported_at: record.reported_at,
            tz_offset_s,
            origin_time: hypo.time,
            lat: hypo.lat,
            lon: hypo.lon,
            place,
            depth_km: finite(hypo.depth_km).unwrap_or(0.0),
            depth_fixed: origin.depth_fixed,
            depth_source: origin.depth_source,
            erz_km: finite(origin.erz_km).filter(|_| !origin.depth_fixed),
            headline: headline.map(|m| MagnitudeLine::of(m, &hypo)),
            others,
            quality: ('A'..='D')
                .contains(&origin.quality)
                .then(|| origin.quality.to_string()),
            rms_s: finite(origin.rms),
            gap_deg: finite(origin.gap_deg),
            n_p: origin.n_p,
            n_s: origin.n_s,
            n_stations: origin.n_stations,
            model,
            version: version.to_owned(),
            test: None,
        })
    }

    /// A made-up M 4.3 under Hualien, for a test without automatic events.
    pub(crate) fn synthetic(now: Epoch, tz_offset_s: i32, version: &str) -> ReportSnapshot {
        let line = |label: &str, value: f64, uncertainty: f64, stations: usize| MagnitudeLine {
            label: label.into(),
            value,
            uncertainty: Some(uncertainty),
            stations,
            lower_bound: false,
            inaccurate: false,
        };
        let (lat, lon) = (24.0, 121.6);
        ReportSnapshot {
            event_id: "TEST".into(),
            kind: ReportKind::Initial,
            number: 1,
            reported_at: now,
            tz_offset_s,
            origin_time: now - 60.0,
            lat,
            lon,
            place: qn_report::Basemap::embedded()
                .ok()
                .and_then(|map| map.describe_taiwan_place(lon, lat)),
            depth_km: 12.3,
            depth_fixed: false,
            depth_source: DepthSource::Free,
            erz_km: Some(1.8),
            headline: Some(line("ML", 4.3, 0.2, 18)),
            others: vec![line("Mpd", 4.1, 0.3, 9)],
            quality: Some("B".into()),
            rms_s: Some(0.24),
            gap_deg: Some(66.0),
            n_p: 18,
            n_s: 11,
            n_stations: 20,
            model: "TW-H14 1-D".into(),
            version: version.to_owned(),
            test: Some(TestSource::Synthetic),
        }
    }

    /// This report as a test message, issued `now`.
    pub(crate) fn into_test(mut self, now: Epoch) -> ReportSnapshot {
        self.test = Some(TestSource::Event);
        self.reported_at = now;
        self
    }

    /// The report's name: 第 N 報, 最終報, 撤銷.
    fn label(&self) -> String {
        match self.kind {
            ReportKind::Initial | ReportKind::Update => format!("第 {} 報", self.number),
            ReportKind::Final => "最終報".into(),
            ReportKind::Withdrawn => "撤銷".into(),
        }
    }

    /// The epicentre in words: the township, else `23.85°N 120.58°E`.
    fn where_text(&self) -> String {
        self.place
            .clone()
            .unwrap_or_else(|| coordinates(self.lat, self.lon))
    }

    /// `M 4.3 花蓮縣秀林鄉`.
    fn headline_text(&self) -> String {
        let magnitude = match &self.headline {
            Some(m) => format!("M {}", m.value_text()),
            None => "規模未定".into(),
        };
        format!("{magnitude} {}", self.where_text())
    }

    /// `23.5 km ± 1.2 km`; a held depth with where it came from instead of
    /// an error (`48.6 km（區域歷史深度）`, `33.0 km（固定）`,
    /// `20.0 km（手動固定）`); one from depth phases with them after it.
    fn depth_text(&self) -> String {
        if self.depth_fixed {
            let note = match self.depth_source {
                DepthSource::SeismicityPrior => "區域歷史深度",
                DepthSource::User => "手動固定",
                _ => "固定",
            };
            return format!("{:.1} km（{note}）", self.depth_km);
        }
        let depth = match self.erz_km {
            Some(erz) => format!("{:.1} km ± {erz:.1} km", self.depth_km),
            None => format!("{:.1} km", self.depth_km),
        };
        if self.depth_source == DepthSource::DepthPhases {
            format!("{depth}（深度相位）")
        } else {
            depth
        }
    }

    fn quality_text(&self) -> String {
        let parts: Vec<String> = [
            self.quality.clone(),
            self.rms_s.map(|v| format!("RMS {v:.2} s")),
            self.gap_deg.map(|v| format!("GAP {v:.0}°")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            "—".into()
        } else {
            parts.join(" · ")
        }
    }

    fn data_text(&self) -> String {
        format!("{} P / {} S · {} 站", self.n_p, self.n_s, self.n_stations)
    }

    fn others_text(&self) -> String {
        self.others
            .iter()
            .map(MagnitudeLine::text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn model_text(&self) -> String {
        if self.model.trim().is_empty() {
            "—".into()
        } else {
            self.model.clone()
        }
    }

    /// The values the embed shows, rounded as it shows them, without the
    /// report's name and time: two updates with the same key read the same.
    pub(crate) fn content_key(&self) -> String {
        [
            self.headline_text(),
            local_time(self.origin_time, self.tz_offset_s),
            coordinates(self.lat, self.lon),
            self.depth_text(),
            self.headline
                .as_ref()
                .map_or_else(String::new, MagnitudeLine::text),
            self.others_text(),
            self.quality_text(),
            self.data_text(),
            self.model_text(),
        ]
        .join("\u{1f}")
    }

    /// The colour of the headline magnitude, grey when withdrawn.
    pub(crate) fn color(&self, style: Style) -> u32 {
        if self.withdrawn(style) {
            return COLOR_GREY;
        }
        match self.headline.as_ref().map(MagnitudeLine::shown_value) {
            Some(m) if m >= 6.0 => COLOR_RED,
            Some(m) if m >= 5.0 => COLOR_ORANGE,
            Some(m) if m >= 4.0 => COLOR_YELLOW,
            Some(m) if m >= 3.0 => COLOR_GREEN,
            _ => COLOR_SLATE,
        }
    }

    fn withdrawn(&self, style: Style) -> bool {
        self.test.is_none() && (style == Style::Voided || self.kind == ReportKind::Withdrawn)
    }

    fn embed(&self, style: Style, image: bool) -> Embed {
        let withdrawn = self.withdrawn(style);
        let title = match self.test {
            Some(_) => TEST_TITLE.to_owned(),
            None if withdrawn => format!("已撤銷｜~~{}~~", self.headline_text()),
            None if self.kind == ReportKind::Final => {
                format!("最終報｜{}", self.headline_text())
            }
            None => format!("{}｜{}", self.label(), self.headline_text()),
        };
        let mut description = match self.test {
            Some(TestSource::Event) => TEST_EVENT_NOTE.to_owned(),
            Some(TestSource::Synthetic) => TEST_SYNTHETIC_NOTE.to_owned(),
            None => BASE_NOTE.to_owned(),
        };
        if self.test.is_none() {
            if withdrawn {
                description.push('\n');
                description.push_str(WITHDRAWN_NOTE);
            } else if self.kind == ReportKind::Final {
                description.push('\n');
                description.push_str(FINAL_NOTE);
            }
        }
        let unix = self.origin_time.round() as i64;
        let mut fields = vec![
            Field::new(
                "發震時間",
                format!(
                    "{}\n<t:{unix}:F>（<t:{unix}:R>）",
                    local_time(self.origin_time, self.tz_offset_s)
                ),
                false,
            ),
            Field::new(
                "震央",
                match &self.place {
                    Some(place) => format!("{place}\n{}", coordinates(self.lat, self.lon)),
                    None => coordinates(self.lat, self.lon),
                },
                true,
            ),
            Field::new("深度", self.depth_text(), true),
            Field::new(
                "規模",
                self.headline
                    .as_ref()
                    .map_or_else(|| "未定".into(), MagnitudeLine::text),
                true,
            ),
        ];
        if !self.others.is_empty() {
            fields.push(Field::new("其他規模", self.others_text(), true));
        }
        let report = match self.test {
            Some(_) => "測試".to_owned(),
            None if style == Style::Voided && self.kind != ReportKind::Withdrawn => {
                format!("{}（已撤銷）", self.label())
            }
            None => self.label(),
        };
        fields.extend([
            Field::new("定位品質", self.quality_text(), true),
            Field::new("使用資料", self.data_text(), true),
            Field::new("速度模型", self.model_text(), true),
            Field::new(
                "報別",
                format!(
                    "{report}\n{}",
                    local_time(self.reported_at, self.tz_offset_s)
                ),
                true,
            ),
            Field::new("事件 ID", format!("`{}`", self.event_id), true),
        ]);
        let footer = match self.test {
            Some(_) => format!("QuakeNeko {} · 測試訊息", self.version),
            None => format!("QuakeNeko {} · 自動定位", self.version),
        };
        let mut embed = Embed {
            title,
            description,
            color: self.color(style),
            fields,
            footer,
            timestamp: iso_time(self.reported_at),
            image,
        };
        embed.fit();
        embed
    }

    /// The message body (`payload_json`): one embed, no mentions. `image`:
    /// the embed shows the attached [`IMAGE_NAME`].
    pub(crate) fn payload(&self, style: Style, image: bool) -> Value {
        json!({
            "embeds": [self.embed(style, image).to_json()],
            "allowed_mentions": { "parse": [] },
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Field {
    name: String,
    value: String,
    inline: bool,
}

impl Field {
    fn new(name: &str, value: String, inline: bool) -> Field {
        Field {
            name: name.to_owned(),
            value,
            inline,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Embed {
    title: String,
    description: String,
    color: u32,
    fields: Vec<Field>,
    footer: String,
    timestamp: String,
    image: bool,
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// `s` cut to `max` characters, the last one `…` when it was cut.
fn clip(s: &str, max: usize) -> String {
    if chars(s) <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl Embed {
    /// The characters Discord counts against [`MAX_TOTAL`].
    fn total(&self) -> usize {
        chars(&self.title)
            + chars(&self.description)
            + chars(&self.footer)
            + self
                .fields
                .iter()
                .map(|f| chars(&f.name) + chars(&f.value))
                .sum::<usize>()
    }

    /// Within Discord's limits: every part cut to its own, at most
    /// [`MAX_FIELDS`] fields, then the longest field value and at last the
    /// description cut until the whole is at most [`MAX_TOTAL`].
    fn fit(&mut self) {
        self.title = clip(&self.title, MAX_TITLE);
        self.description = clip(&self.description, MAX_DESCRIPTION);
        self.footer = clip(&self.footer, MAX_FOOTER);
        self.fields.truncate(MAX_FIELDS);
        for f in &mut self.fields {
            f.name = clip(&f.name, MAX_FIELD_NAME);
            f.value = clip(&f.value, MAX_FIELD_VALUE);
        }
        while self.total() > MAX_TOTAL {
            let excess = self.total() - MAX_TOTAL;
            let longest = self
                .fields
                .iter_mut()
                .max_by_key(|f| chars(&f.value))
                .filter(|f| chars(&f.value) > 64);
            match longest {
                Some(f) => {
                    let keep = chars(&f.value).saturating_sub(excess).max(64);
                    f.value = clip(&f.value, keep);
                }
                None => {
                    let keep = chars(&self.description).saturating_sub(excess);
                    self.description = clip(&self.description, keep.max(1));
                    if self.total() > MAX_TOTAL {
                        self.fields.pop();
                    }
                }
            }
        }
    }

    fn to_json(&self) -> Value {
        let fields: Vec<Value> = self
            .fields
            .iter()
            .map(|f| json!({ "name": f.name, "value": f.value, "inline": f.inline }))
            .collect();
        let mut embed = json!({
            "title": self.title,
            "description": self.description,
            "color": self.color,
            "fields": fields,
            "footer": { "text": self.footer },
            "timestamp": self.timestamp,
        });
        if self.image {
            embed["image"] = json!({ "url": format!("attachment://{IMAGE_NAME}") });
        }
        embed
    }
}

/// `23.85°N 120.58°E`.
pub(crate) fn coordinates(lat: f64, lon: f64) -> String {
    let ns = if lat < 0.0 { 'S' } else { 'N' };
    let ew = if lon < 0.0 { 'W' } else { 'E' };
    format!("{:.2}°{ns} {:.2}°{ew}", lat.abs(), lon.abs())
}

/// `UTC`, `UTC+8`, `UTC+5:30`, `UTC-3`.
fn tz_label(offset_s: i32) -> String {
    if offset_s == 0 {
        return "UTC".into();
    }
    let sign = if offset_s > 0 { '+' } else { '-' };
    let abs = offset_s.unsigned_abs();
    let (hours, minutes) = (abs / 3600, (abs % 3600) / 60);
    if minutes == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{minutes:02}")
    }
}

/// `2026-12-21 14:03:05 (UTC+8)`, to the second.
pub(crate) fn local_time(epoch: Epoch, offset_s: i32) -> String {
    let Some(utc) = epoch
        .is_finite()
        .then(|| DateTime::from_timestamp(epoch.round() as i64, 0))
        .flatten()
    else {
        return "—".into();
    };
    let offset = FixedOffset::east_opt(offset_s).unwrap_or(FixedOffset::east_opt(0).expect("UTC"));
    format!(
        "{} ({})",
        utc.with_timezone(&offset).format("%Y-%m-%d %H:%M:%S"),
        tz_label(offset_s)
    )
}

/// ISO 8601 in UTC, to the millisecond.
fn iso_time(epoch: Epoch) -> String {
    let ms = if epoch.is_finite() {
        (epoch * 1000.0).round() as i64
    } else {
        0
    };
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use qn_core::{Event, Hypocenter, MagType, Origin, StationId, StationMagnitude};
    use qn_pipeline::realtime::{EventStatus, RevisionRecord};

    /// 2026-12-21 06:03:05 UTC.
    pub(crate) const T0: Epoch = 1_797_832_985.0;

    pub(crate) fn line(label: &str, value: f64, stations: usize) -> MagnitudeLine {
        MagnitudeLine {
            label: label.into(),
            value,
            uncertainty: Some(0.2),
            stations,
            lower_bound: false,
            inaccurate: false,
        }
    }

    /// A fixed report: 第 `number` 報 of `20261221060305.00`, M `value`.
    pub(crate) fn snapshot(kind: ReportKind, number: usize, value: f64) -> ReportSnapshot {
        ReportSnapshot {
            event_id: "20261221060305.00".into(),
            kind,
            number,
            reported_at: T0 + 20.0 + 30.0 * number as f64,
            tz_offset_s: 8 * 3600,
            origin_time: T0 + 0.2,
            lat: 24.0123,
            lon: 121.6345,
            place: Some("花蓮縣秀林鄉".into()),
            depth_km: 23.46,
            depth_fixed: false,
            depth_source: DepthSource::Free,
            erz_km: Some(1.24),
            headline: Some(line("ML", value, 12)),
            others: vec![
                MagnitudeLine {
                    lower_bound: true,
                    uncertainty: None,
                    ..line("Mpd", 4.08, 8)
                },
                MagnitudeLine {
                    inaccurate: true,
                    ..line("Mw", 4.11, 5)
                },
            ],
            quality: Some("B".into()),
            rms_s: Some(0.241),
            gap_deg: Some(66.4),
            n_p: 12,
            n_s: 17,
            n_stations: 22,
            model: "TW-H14 1-D".into(),
            version: "26w50a".into(),
            test: None,
        }
    }

    /// The golden payload `name`. `QN_BLESS=1` writes `got` as the golden
    /// file first (see `tests/fixtures/discord/README.md`).
    fn golden(name: &str, got: &Value) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/discord")
            .join(format!("{name}.json"));
        if std::env::var_os("QN_BLESS").is_some() {
            let text = serde_json::to_string_pretty(got).expect("json") + "\n";
            std::fs::write(&path, text).expect("write the golden file");
        }
        let text = std::fs::read_to_string(&path).expect("golden file (QN_BLESS=1 makes it)");
        serde_json::from_str(&text).expect("golden JSON")
    }

    #[test]
    fn the_four_reports_match_their_golden_json() {
        let cases = [
            ("initial", snapshot(ReportKind::Initial, 1, 4.26), true),
            ("update", snapshot(ReportKind::Update, 3, 4.34), true),
            ("final", snapshot(ReportKind::Final, 5, 4.34), false),
            ("withdrawn", snapshot(ReportKind::Withdrawn, 4, 2.96), true),
        ];
        for (name, s, image) in cases {
            let got = s.payload(Style::Report, image);
            assert_eq!(got, golden(name, &got), "{name}");
        }
    }

    /// The depth field says where a held depth, or one from depth phases,
    /// came from.
    #[test]
    fn the_depth_says_where_it_came_from() {
        let mut s = snapshot(ReportKind::Update, 2, 4.3);
        assert_eq!(s.depth_text(), "23.5 km ± 1.2 km");
        s.depth_source = DepthSource::DepthPhases;
        assert_eq!(s.depth_text(), "23.5 km ± 1.2 km（深度相位）");
        s.depth_fixed = true;
        s.erz_km = None;
        s.depth_km = 48.6;
        for (source, text) in [
            (DepthSource::SeismicityPrior, "48.6 km（區域歷史深度）"),
            (DepthSource::Conventional, "48.6 km（固定）"),
            (DepthSource::User, "48.6 km（手動固定）"),
            (DepthSource::Free, "48.6 km（固定）"),
        ] {
            s.depth_source = source;
            assert_eq!(s.depth_text(), text, "{source}");
        }
        let embed = &s.payload(Style::Report, false)["embeds"][0];
        assert!(embed.to_string().contains("（固定）"), "{embed}");
    }

    #[test]
    fn titles_follow_the_report() {
        let title = |s: &ReportSnapshot, style| {
            s.payload(style, false)["embeds"][0]["title"]
                .as_str()
                .expect("title")
                .to_owned()
        };
        let update = snapshot(ReportKind::Update, 2, 4.3);
        assert_eq!(title(&update, Style::Report), "第 2 報｜M 4.3 花蓮縣秀林鄉");
        assert_eq!(
            title(&update, Style::Voided),
            "已撤銷｜~~M 4.3 花蓮縣秀林鄉~~"
        );
        assert_eq!(
            title(&snapshot(ReportKind::Final, 6, 4.3), Style::Report),
            "最終報｜M 4.3 花蓮縣秀林鄉"
        );
        let mut abroad = snapshot(ReportKind::Initial, 1, 6.84);
        abroad.place = None;
        abroad.lat = -23.851;
        abroad.lon = -120.578;
        abroad.headline.as_mut().expect("headline").lower_bound = true;
        assert_eq!(
            title(&abroad, Style::Report),
            "第 1 報｜M ≥6.8 23.85°S 120.58°W"
        );
        abroad.headline = None;
        assert_eq!(
            title(&abroad, Style::Report),
            "第 1 報｜規模未定 23.85°S 120.58°W"
        );
        let test = snapshot(ReportKind::Update, 2, 4.3).into_test(T0 + 999.0);
        assert_eq!(title(&test, Style::Report), TEST_TITLE);
        let synthetic = ReportSnapshot::synthetic(T0, 8 * 3600, "26w50a");
        assert_eq!(title(&synthetic, Style::Report), TEST_TITLE);
        let embed = &synthetic.payload(Style::Report, false)["embeds"][0];
        assert!(embed["description"].as_str().unwrap().contains("示範資料"));
        assert_eq!(embed["footer"]["text"], "QuakeNeko 26w50a · 測試訊息");
    }

    #[test]
    fn a_voided_report_keeps_its_own_values_in_withdrawn_style() {
        let s = snapshot(ReportKind::Update, 2, 4.3);
        let embed = &s.payload(Style::Voided, false)["embeds"][0];
        assert_eq!(embed["color"], COLOR_GREY);
        assert!(
            embed["description"]
                .as_str()
                .unwrap()
                .ends_with(WITHDRAWN_NOTE)
        );
        let report = embed["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "報別")
            .expect("報別");
        assert!(
            report["value"]
                .as_str()
                .unwrap()
                .starts_with("第 2 報（已撤銷）")
        );
    }

    #[test]
    fn colors_follow_the_shown_headline() {
        let color = |value: Option<f64>| {
            let mut s = snapshot(ReportKind::Update, 2, 0.0);
            s.headline = value.map(|v| line("ML", v, 3));
            s.color(Style::Report)
        };
        assert_eq!(color(None), COLOR_SLATE);
        assert_eq!(color(Some(2.94)), COLOR_SLATE);
        assert_eq!(color(Some(2.96)), COLOR_GREEN, "shown as 3.0");
        assert_eq!(color(Some(3.9)), COLOR_GREEN);
        assert_eq!(color(Some(4.0)), COLOR_YELLOW);
        assert_eq!(color(Some(5.0)), COLOR_ORANGE);
        assert_eq!(color(Some(5.94)), COLOR_ORANGE);
        assert_eq!(color(Some(6.0)), COLOR_RED);
        assert_eq!(color(Some(8.1)), COLOR_RED);
        let withdrawn = snapshot(ReportKind::Withdrawn, 3, 6.5);
        assert_eq!(withdrawn.color(Style::Report), COLOR_GREY);
    }

    #[test]
    fn the_content_key_ignores_the_report_name_and_time() {
        let a = snapshot(ReportKind::Update, 2, 4.34);
        let mut b = snapshot(ReportKind::Update, 3, 4.31);
        assert_eq!(a.content_key(), b.content_key(), "both show 4.3");
        b.depth_km = 25.0;
        assert_ne!(a.content_key(), b.content_key());
        let mut c = a.clone();
        c.n_s += 1;
        assert_ne!(a.content_key(), c.content_key());
    }

    #[test]
    fn the_limits_hold_for_any_values() {
        let mut s = snapshot(ReportKind::Update, 3, 4.3);
        s.place = Some("很長的地名".repeat(400));
        s.model = "M".repeat(3000);
        s.event_id = "x".repeat(2000);
        s.others = (0..MAX_OTHER_MAGNITUDES)
            .map(|i| line(&"L".repeat(500), i as f64, i))
            .collect();
        s.version = "v".repeat(3000);
        for style in [Style::Report, Style::Voided] {
            let payload = s.payload(style, true);
            let embed = &payload["embeds"][0];
            let text = |v: &Value| chars(v.as_str().unwrap_or_default());
            let fields = embed["fields"].as_array().unwrap();
            assert!(fields.len() <= MAX_FIELDS);
            assert!(text(&embed["title"]) <= MAX_TITLE);
            assert!(text(&embed["description"]) <= MAX_DESCRIPTION);
            assert!(text(&embed["footer"]["text"]) <= MAX_FOOTER);
            let mut total = text(&embed["title"])
                + text(&embed["description"])
                + text(&embed["footer"]["text"]);
            for f in fields {
                assert!(text(&f["name"]) <= MAX_FIELD_NAME);
                assert!(text(&f["value"]) <= MAX_FIELD_VALUE);
                total += text(&f["name"]) + text(&f["value"]);
            }
            assert!(total <= MAX_TOTAL, "{total}");
        }
    }

    #[test]
    fn times_are_local_with_their_offset() {
        assert_eq!(
            local_time(T0 + 0.2, 8 * 3600),
            "2026-12-21 14:03:05 (UTC+8)"
        );
        assert_eq!(local_time(T0 + 0.6, 0), "2026-12-21 06:03:06 (UTC)");
        assert_eq!(
            local_time(T0, 5 * 3600 + 1800),
            "2026-12-21 11:33:05 (UTC+5:30)"
        );
        assert_eq!(local_time(T0, -3 * 3600), "2026-12-21 03:03:05 (UTC-3)");
        assert_eq!(local_time(f64::NAN, 0), "—");
        assert_eq!(iso_time(T0 + 0.25), "2026-12-21T06:03:05.250Z");
        assert_eq!(coordinates(23.8549, 120.5751), "23.85°N 120.58°E");
    }

    fn mag(mag_type: MagType, value: f64, n: usize) -> Magnitude {
        Magnitude {
            mag_type,
            value,
            uncertainty: 0.15,
            station_magnitudes: (0..n)
                .map(|i| StationMagnitude {
                    station: StationId::new("TW", &format!("S{i}")),
                    channel: "HH?".into(),
                    mag_type,
                    value,
                    amplitude: 1.0,
                    period: None,
                    distance_km: 10.0,
                    used: true,
                })
                .collect(),
        }
    }

    /// An automatic event under Hualien with three reports: initial ML 3.1,
    /// update ML 4.2 (with Mpd), withdrawn.
    pub(crate) fn auto_event() -> AutoEvent {
        let origin = Origin {
            hypo: Hypocenter {
                time: T0,
                lat: 24.0,
                lon: 121.6,
                depth_km: 15.04,
            },
            rms: 0.31,
            erh_km: 0.9,
            erz_km: 1.6,
            gap_deg: 71.0,
            dmin_km: 5.0,
            quality: 'B',
            quality_fit: 'B',
            quality_geometry: 'B',
            n_stations: 9,
            n_p: 9,
            n_s: 6,
            velocity_model: "taiwan_h14_1d".into(),
            ..Origin::default()
        };
        let record = |kind, value: f64, at: Epoch| RevisionRecord {
            revision: 1,
            status: EventStatus::Open,
            kind,
            reported_at: at,
            origin: Some(origin.clone()),
            magnitudes: vec![
                mag(MagType::ML, value, 6),
                mag(MagType::Mpd, value - 0.2, 4),
            ],
            n_picks: 15,
        };
        AutoEvent {
            id: "20261221060305.00".into(),
            status: EventStatus::Withdrawn,
            revision: 2,
            created_at: T0 + 20.0,
            updated_at: T0 + 50.0,
            event: Event {
                id: "20261221060305.00".into(),
                origin: Some(origin.clone()),
                ..Event::default()
            },
            revisions: vec![
                record(ReportKind::Initial, 3.1, T0 + 20.0),
                record(ReportKind::Update, 4.2, T0 + 50.0),
                record(ReportKind::Withdrawn, 4.2, T0 + 80.0),
            ],
        }
    }

    #[test]
    fn a_snapshot_reads_its_own_report() {
        let auto = auto_event();
        let s = ReportSnapshot::from_auto(&auto, 1, 8 * 3600, "26w50a").expect("report 2");
        assert_eq!(s.kind, ReportKind::Update);
        assert_eq!(s.number, 2);
        assert_eq!(s.reported_at, T0 + 50.0);
        let headline = s.headline.as_ref().expect("headline");
        assert_eq!(headline.label, "ML");
        assert!((headline.value - 4.2).abs() < 1e-9);
        assert_eq!(headline.stations, 6);
        assert_eq!(s.others.len(), 1);
        assert_eq!(s.others[0].label, "Mpd");
        assert_eq!(s.quality.as_deref(), Some("B"));
        assert_eq!((s.n_p, s.n_s, s.n_stations), (9, 6, 9));
        assert!(
            s.place.as_deref().is_some_and(|p| p.contains("花蓮")),
            "{:?}",
            s.place
        );
        assert!(!s.model.is_empty());
        let w = ReportSnapshot::from_auto(&auto, 2, 0, "26w50a").expect("report 3");
        assert_eq!(w.kind, ReportKind::Withdrawn);
        assert!(ReportSnapshot::from_auto(&auto, 3, 0, "26w50a").is_none());
        let mut no_origin = auto.clone();
        no_origin.revisions[0].origin = None;
        assert!(ReportSnapshot::from_auto(&no_origin, 0, 0, "26w50a").is_none());
    }
}
