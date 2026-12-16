//! Settings backup: what `backup_command` runs (docs/STATE.md 3.5 and P19;
//! the file is docs/SETTINGS_FORMAT.md). Every operation works over
//! [`backup_codecs`] (the settings sections plus `responses`) and the
//! `qn-store` archive container.
//!
//! - [`inventory`] lists every section with its [`SectionSummary`] and size,
//!   for the export page.
//! - [`export`] writes an archive of the chosen sections to a path. URL
//!   userinfo is removed from the sources (format section 6), and the reply
//!   lists the sources it was removed from. Downloaded response epochs
//!   (`origin: "fdsn"`) are written only when asked for.
//! - [`preview`] reads an archive, previews every section against the store
//!   and keeps the parsed file in [`BackupTokens`] under a token.
//! - [`apply`] imports the planned sections of the token's file in **one**
//!   store write: when one section fails, none changes. The store's change
//!   then reaches every window as `config` and `responses` notices; nothing
//!   here notifies anyone.
//! - [`discard`] drops the token. It always succeeds: a token that expired,
//!   was used, or was replaced by a newer preview has nothing to drop.
//!
//! Paths are required here. The desktop shell shows the native dialog when
//! the page sends `path: null` ([`default_file_name`] names the export), and
//! the bridge refuses it.

use std::fs::File;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use qn_store::{
    AppliedSection, ApplyError, Archive, ArchiveOptions, ArchiveSectionPreview, ExportOptions,
    ImportCounts, ImportMode, ImportPlan, Limits, Problem, ProblemCode, SectionDiff, SectionError,
    StoreError, archive_file_name, json_size, read_archive_from,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{
    Density, DisplayTimeZone, Locale, MapBase, PickDisplay, PickerMode, SpectroPalette, Theme,
    backup_codecs, redacted_source_ids,
};
use crate::responses::{RESPONSES_SECTION, ResponseOrigin};
use crate::shared::SharedState;

/// How long a preview's file stays ready for `apply` (docs/STATE.md 3.5).
pub const PREVIEW_TOKEN_TTL: Duration = Duration::from_secs(10 * 60);

/// `backup_command{cmd}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackupCommand {
    /// Every section, for the export page.
    Inventory,
    /// Write an archive of `sections`. `path: None` is the save dialog,
    /// which only the desktop shell shows.
    Export {
        sections: Vec<String>,
        /// Also write the `origin: "fdsn"` response epochs.
        #[serde(default)]
        include_downloaded_responses: bool,
        #[serde(default)]
        path: Option<String>,
    },
    /// Read an archive and preview it. `path: None` is the open dialog.
    Preview {
        #[serde(default)]
        path: Option<String>,
    },
    /// Import the sections of `plan` from the file the preview `token` holds.
    /// Sections left out, and `skip`, stay as they are.
    Apply {
        token: String,
        #[serde(default)]
        plan: ImportPlan,
    },
    /// Drop the preview `token`.
    Discard { token: String },
}

/// The reply to a [`BackupCommand`].
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackupReply {
    Inventory {
        sections: Vec<SectionInfo>,
    },
    Exported {
        path: String,
        bytes: u64,
        /// The sections written, in import order.
        sections: Vec<String>,
        /// Ids of the sources whose URL userinfo was removed.
        redacted: Vec<String>,
    },
    Preview {
        token: String,
        file: PreviewFile,
        /// Problems about the file as a whole (none today: a file that
        /// cannot be read fails the command).
        problems: Vec<BackupProblem>,
        /// Every section in the file, sorted by name.
        sections: Vec<BackupSectionPreview>,
    },
    Applied {
        sections: Vec<BackupApplied>,
        /// `general.hardware_acceleration` or `window` changed: they apply
        /// at the next launch.
        restart_needed: bool,
    },
    /// The user closed the dialog.
    Cancelled,
    Discarded,
}

/// A problem as the page shows it: a [`Problem`] with its severity
/// (errors disable a section, warnings do not).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BackupProblem {
    pub code: ProblemCode,
    pub severity: Severity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

/// `severity` of a [`BackupProblem`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

impl From<Problem> for BackupProblem {
    fn from(p: Problem) -> Self {
        BackupProblem {
            severity: if p.code.is_warning() {
                Severity::Warning
            } else {
                Severity::Error
            },
            code: p.code,
            section: p.section,
            path: p.path,
            message: p.message,
        }
    }
}

fn problems(list: Vec<Problem>) -> Vec<BackupProblem> {
    list.into_iter().map(Into::into).collect()
}

/// One section `apply` imported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BackupApplied {
    pub section: String,
    pub mode: ImportMode,
    #[serde(flatten)]
    pub counts: ImportCounts,
    /// Warnings found while validating again.
    pub problems: Vec<BackupProblem>,
}

impl From<AppliedSection> for BackupApplied {
    fn from(a: AppliedSection) -> Self {
        BackupApplied {
            section: a.section,
            mode: a.mode,
            counts: a.counts,
            problems: problems(a.problems),
        }
    }
}

/// What a section holds, as the backup page shows it next to the section's
/// name. Counts, names and setting values only: the page words it in its
/// locale (`backup.summary.<kind>`), so no sentence leaves the engine.
/// Enum values keep their settings spelling (`"dark"`, `"inferno"`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SectionSummary {
    /// `general`.
    General {
        locale: Locale,
        timezone: DisplayTimeZone,
        theme: Theme,
    },
    /// `time` with its own NTP server.
    NtpServer { host: String },
    /// `time` with the built-in NTP server.
    NtpBuiltIn,
    /// `sources`: the source names, in order.
    Sources { count: usize, names: Vec<String> },
    /// `subscriptions`: the channels pinned and unpinned by hand.
    Subscriptions { pinned: usize, unpinned: usize },
    /// `stations`: the history stations chosen, and how they are picked.
    Stations {
        history_stations: usize,
        picker: PickerMode,
    },
    /// `monitor`.
    Monitor {
        step_s: f64,
        window_s: f64,
        notify_magnitude: f64,
    },
    /// `locate`: the pick method and velocity model ids.
    Locate {
        method: String,
        model: String,
        station_terms: bool,
    },
    /// `display`.
    Display {
        density: Density,
        pick_display: PickDisplay,
        palette: SpectroPalette,
        spectro_window_s: f64,
    },
    /// `channel_prefs`: the channels with their own display settings.
    ChannelPrefs { channels: usize },
    /// `map`.
    Map { base: MapBase },
    /// `keybindings`: the shortcuts changed from their defaults.
    Keybindings { overrides: usize },
    /// `workspace`: the rows of the main window's layout.
    Workspace { rows: usize },
    /// `window`: the windows with a saved position.
    Window { windows: usize },
    /// `responses`: every epoch, split by where it came from, and the
    /// `NET.STA` stations they cover.
    Responses {
        epochs: usize,
        imported: usize,
        downloaded: usize,
        stations: usize,
    },
    /// The stored section was written by a newer build, at `schema`.
    NewerSchema { schema: u32 },
    /// Nothing to show: the section is unknown to this build, or its data
    /// cannot be read.
    Empty,
}

/// One section of the inventory.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SectionInfo {
    pub section: String,
    pub summary: SectionSummary,
    /// Size of what a plain export writes, as compact JSON.
    pub bytes: usize,
    /// The number of keyed items (sources, channels, bindings, epochs), for
    /// keyed sections.
    pub items: Option<usize>,
    /// Ticked by default on the export page.
    pub default_export: bool,
    /// Stored by a newer build: it cannot be exported or imported.
    pub read_only: bool,
    /// `responses` only: what "include downloaded responses" adds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloaded: Option<DownloadedInfo>,
}

/// The downloaded response epochs an export leaves out by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DownloadedInfo {
    pub items: usize,
    pub bytes: usize,
}

/// The file part of a preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreviewFile {
    /// The file's base name.
    pub name: String,
    /// The container version.
    pub version: u32,
    pub app_version: String,
    pub created: String,
}

/// One section of a preview (docs/SETTINGS_FORMAT.md, section 9).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BackupSectionPreview {
    pub section: String,
    /// This build has a codec for the section.
    pub known: bool,
    /// [`SectionSummary::Empty`] for an unknown section.
    pub summary: SectionSummary,
    /// Size of the section in the file.
    pub bytes: usize,
    /// The allowed modes, default first. Empty for an unknown section.
    pub modes: Vec<ImportMode>,
    pub default_mode: ImportMode,
    /// Errors disable the section; warnings do not.
    pub problems: Vec<BackupProblem>,
    /// What the default mode would change.
    pub diff: BackupDiff,
    /// Known, and no problem other than warnings.
    pub importable: bool,
    /// Ticked by default: importable, and the default mode changes something.
    pub selected: bool,
}

/// `diff` of a [`BackupSectionPreview`]: counts for keyed sections, else the
/// top-level fields that differ.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum BackupDiff {
    Keyed(ImportCounts),
    Fields { fields: Vec<String> },
}

impl From<SectionDiff> for BackupDiff {
    fn from(diff: SectionDiff) -> Self {
        match diff {
            SectionDiff::Keyed(counts) => BackupDiff::Keyed(counts),
            SectionDiff::Fields(fields) => BackupDiff::Fields { fields },
        }
    }
}

impl From<ArchiveSectionPreview<SectionSummary>> for BackupSectionPreview {
    fn from(p: ArchiveSectionPreview<SectionSummary>) -> Self {
        BackupSectionPreview {
            section: p.section,
            known: p.known,
            summary: p.summary.unwrap_or(SectionSummary::Empty),
            bytes: p.bytes,
            modes: p.modes,
            default_mode: p.default_mode,
            problems: problems(p.problems),
            diff: p.diff.into(),
            importable: p.importable,
            selected: p.selected,
        }
    }
}

/// Why a backup command failed.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    /// `path: null` outside the desktop shell, which shows a dialog for it.
    #[error("{0} needs a file path")]
    PathRequired(&'static str),
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The file is not an archive this build can read (format section 8,
    /// file-level codes). The message starts with the first problem's code.
    #[error("{}", describe(.0))]
    Unreadable(Vec<Problem>),
    /// The token is not the pending preview's, or it expired.
    #[error("the preview was discarded or has expired; preview the file again")]
    UnknownToken,
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Nothing was imported.
    #[error(transparent)]
    Apply(#[from] ApplyError),
}

fn describe(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|p| format!("{}: {}", code_text(p.code), p.message))
        .collect::<Vec<_>>()
        .join("; ")
}

fn code_text(code: ProblemCode) -> String {
    match serde_json::to_value(code) {
        Ok(Value::String(s)) => s,
        _ => format!("{code:?}"),
    }
}

/// The parsed file of the pending preview, under its token. There is one at
/// a time: a new preview replaces it, and it is dropped after a successful
/// `apply`, after `discard`, or after its time to live.
pub struct BackupTokens {
    ttl: Duration,
    pending: Mutex<Option<Pending>>,
    seq: AtomicU64,
}

struct Pending {
    token: String,
    archive: Arc<Archive>,
    since: Instant,
}

impl Default for BackupTokens {
    fn default() -> Self {
        BackupTokens::new()
    }
}

impl BackupTokens {
    /// Tokens that live [`PREVIEW_TOKEN_TTL`].
    pub fn new() -> Self {
        BackupTokens::with_ttl(PREVIEW_TOKEN_TTL)
    }

    /// Tokens that live `ttl` (tests use zero).
    pub fn with_ttl(ttl: Duration) -> Self {
        BackupTokens {
            ttl,
            pending: Mutex::new(None),
            seq: AtomicU64::new(1),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keep `archive` under a new token, replacing any pending one.
    pub fn insert(&self, archive: Archive) -> String {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let salt = std::collections::hash_map::RandomState::new().hash_one(seq);
        let token = format!("{salt:016x}{seq:x}");
        *self.slot() = Some(Pending {
            token: token.clone(),
            archive: Arc::new(archive),
            since: Instant::now(),
        });
        token
    }

    /// The file of `token`, when it is the pending one and has not expired.
    /// An expired one is dropped.
    pub fn get(&self, token: &str) -> Option<Arc<Archive>> {
        let mut slot = self.slot();
        let pending = slot.as_ref().filter(|p| p.token == token)?;
        if pending.since.elapsed() >= self.ttl {
            *slot = None;
            return None;
        }
        Some(Arc::clone(&pending.archive))
    }

    /// Drop `token`. True when it was pending and had not expired.
    pub fn remove(&self, token: &str) -> bool {
        let mut slot = self.slot();
        match slot.as_ref() {
            Some(p) if p.token == token => {
                let live = p.since.elapsed() < self.ttl;
                *slot = None;
                live
            }
            _ => false,
        }
    }

    /// The pending token, expired or not.
    pub fn pending(&self) -> Option<String> {
        self.slot().as_ref().map(|p| p.token.clone())
    }
}

/// Run `cmd`. Export and preview need a path.
pub fn run(
    shared: &SharedState,
    tokens: &BackupTokens,
    cmd: BackupCommand,
) -> Result<BackupReply, BackupError> {
    match cmd {
        BackupCommand::Inventory => Ok(BackupReply::Inventory {
            sections: inventory(shared)?,
        }),
        BackupCommand::Export {
            sections,
            include_downloaded_responses,
            path,
        } => {
            let path = path.ok_or(BackupError::PathRequired("export"))?;
            export(
                shared,
                &sections,
                include_downloaded_responses,
                Path::new(&path),
            )
        }
        BackupCommand::Preview { path } => {
            let path = path.ok_or(BackupError::PathRequired("preview"))?;
            preview(shared, tokens, Path::new(&path))
        }
        BackupCommand::Apply { token, plan } => apply(shared, tokens, &token, &plan),
        BackupCommand::Discard { token } => Ok(discard(tokens, &token)),
    }
}

/// The conventional name of an export now (`quakeneko-YYYYMMDD-HHMM.json.gz`),
/// from the engine clock in `general.timezone`.
pub fn default_file_name(shared: &SharedState) -> Result<String, BackupError> {
    let tz = shared.config.general()?.timezone;
    Ok(archive_file_name(shared.clock().now(), tz.utc_offset_s()))
}

/// Every section of [`backup_codecs`], in import order.
pub fn inventory(shared: &SharedState) -> Result<Vec<SectionInfo>, BackupError> {
    let mut out = Vec::new();
    for codec in backup_codecs() {
        let name = codec.name();
        let responses = name == RESPONSES_SECTION;
        let mut opts = ExportOptions::default();
        // The downloaded epochs are read too, to say what the option adds.
        opts.include_downloaded = responses;
        let data = match shared.store.read(|conn| codec.export(conn, &opts)) {
            Ok(data) => data,
            Err(StoreError::Section {
                source: SectionError::NewerSchema { found, .. },
                ..
            }) => {
                out.push(SectionInfo {
                    section: name.to_owned(),
                    summary: SectionSummary::NewerSchema { schema: found },
                    bytes: 0,
                    items: None,
                    default_export: codec.default_export(),
                    read_only: true,
                    downloaded: None,
                });
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        let summary = codec.summary(&data);
        let (data, downloaded) = if responses {
            let (data, downloaded) = without_downloaded(data);
            (data, Some(downloaded))
        } else {
            (data, None)
        };
        out.push(SectionInfo {
            section: name.to_owned(),
            summary,
            bytes: json_size(&data),
            items: items_of(name, &data),
            default_export: codec.default_export(),
            read_only: false,
            downloaded,
        });
    }
    Ok(out)
}

/// The `responses` data without its `fdsn` epochs, as a plain export
/// writes it, and what those epochs add.
fn without_downloaded(mut data: Value) -> (Value, DownloadedInfo) {
    let all = json_size(&data);
    let mut items = 0;
    if let Some(doc) = data.as_object_mut() {
        if let Some(Value::Array(epochs)) = doc.get_mut("epochs") {
            let before = epochs.len();
            epochs.retain(|e| {
                e.get("origin").and_then(Value::as_str) != Some(ResponseOrigin::Fdsn.as_str())
            });
            items = before - epochs.len();
        }
        doc.insert("include_downloaded".to_owned(), Value::Bool(false));
    }
    let bytes = all.saturating_sub(json_size(&data));
    (data, DownloadedInfo { items, bytes })
}

/// The keyed items of a section's data (docs/SETTINGS_FORMAT.md, section 9).
fn items_of(section: &str, data: &Value) -> Option<usize> {
    let len = |key: &str| {
        data.get(key).map_or(Some(0), |v| {
            v.as_array()
                .map(Vec::len)
                .or_else(|| v.as_object().map(serde_json::Map::len))
        })
    };
    match section {
        "sources" => len("sources"),
        "subscriptions" => Some(len("pinned")? + len("unpinned")?),
        "channel_prefs" => len("channels"),
        "keybindings" => len("overrides"),
        RESPONSES_SECTION => len("epochs"),
        _ => None,
    }
}

fn unix_seconds(epoch: f64) -> i64 {
    if epoch.is_finite() {
        epoch.floor() as i64
    } else {
        0
    }
}

/// Write an archive of `sections` to `path` (gzip JSON), read from one
/// snapshot of the store. A name without a codec, or a section stored by a
/// newer build, fails the export and writes nothing.
pub fn export(
    shared: &SharedState,
    sections: &[String],
    include_downloaded_responses: bool,
    path: &Path,
) -> Result<BackupReply, BackupError> {
    let names: Vec<&str> = sections.iter().map(String::as_str).collect();
    let redacted = if names.contains(&"sources") {
        redacted_source_ids(&shared.config.view()?.sources)
    } else {
        Vec::new()
    };
    let mut opts = ArchiveOptions::new(crate::version(), unix_seconds(shared.clock().now()));
    opts.section.include_downloaded = include_downloaded_responses;
    let out = qn_store::export(&shared.store, &backup_codecs(), Some(&names), &opts)?;
    std::fs::write(path, &out.bytes).map_err(|source| BackupError::Io {
        path: path.to_owned(),
        source,
    })?;
    Ok(BackupReply::Exported {
        path: path.to_string_lossy().into_owned(),
        bytes: out.bytes.len() as u64,
        sections: out.sections,
        redacted,
    })
}

/// Read the archive at `path`, preview it against the store and keep it
/// under a new token (replacing any pending preview).
pub fn preview(
    shared: &SharedState,
    tokens: &BackupTokens,
    path: &Path,
) -> Result<BackupReply, BackupError> {
    let file = File::open(path).map_err(|source| BackupError::Io {
        path: path.to_owned(),
        source,
    })?;
    let archive = read_archive_from(file, &Limits::default()).map_err(BackupError::Unreadable)?;
    let p = qn_store::preview(&shared.store, &backup_codecs(), &archive)?;
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let token = tokens.insert(archive);
    Ok(BackupReply::Preview {
        token,
        file: PreviewFile {
            name,
            version: p.file.version,
            app_version: p.file.app_version,
            created: p.file.created,
        },
        problems: problems(p.problems),
        sections: p.sections.into_iter().map(Into::into).collect(),
    })
}

/// Import the sections of `plan` from the file of `token` in one store
/// write; every section is migrated and validated again inside it. On
/// success the token is dropped. On failure nothing changed and the token
/// stays, so the page can apply a smaller plan.
pub fn apply(
    shared: &SharedState,
    tokens: &BackupTokens,
    token: &str,
    plan: &ImportPlan,
) -> Result<BackupReply, BackupError> {
    let archive = tokens.get(token).ok_or(BackupError::UnknownToken)?;
    let acceleration = shared.config.general()?.hardware_acceleration;
    let sections = qn_store::apply(&shared.store, &backup_codecs(), &archive, plan)?;
    tokens.remove(token);
    let restart_needed = shared.config.general()?.hardware_acceleration != acceleration
        || sections
            .iter()
            .any(|s| s.section == "window" && !s.counts.is_noop());
    Ok(BackupReply::Applied {
        sections: sections.into_iter().map(Into::into).collect(),
        restart_needed,
    })
}

/// Drop the preview `token`, as the page's Cancel does. Idempotent: an
/// unknown, expired or used token replies `discarded` too, and only the
/// pending preview with this very token is dropped, never a newer one.
pub fn discard(tokens: &BackupTokens, token: &str) -> BackupReply {
    if !tokens.remove(token) {
        log::debug!("backup: discard of a token that is no longer pending");
    }
    BackupReply::Discarded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::ClockSpec;
    use qn_store::read_archive;
    use serde_json::json;

    fn shared() -> Arc<SharedState> {
        SharedState::in_memory(ClockSpec::System).expect("in-memory store")
    }

    fn archive() -> Archive {
        read_archive(br#"{"format":"quakeneko-settings","version":1,"app_version":"t","created":"2026-12-15T00:00:00Z","sections":{}}"#)
            .expect("empty archive")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "qn-engine-backup-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn station_xml(sta: &str) -> String {
        format!(
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XQ"><Station code="{sta}">
    <Channel code="HHZ" locationCode="00" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>4.2E8</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
        )
    }

    #[test]
    fn tokens_hold_one_preview_until_apply_discard_or_expiry() {
        let tokens = BackupTokens::new();
        assert_eq!(tokens.pending(), None);
        let first = tokens.insert(archive());
        assert!(tokens.get(&first).is_some());
        assert!(tokens.get("nope").is_none());
        // A new preview replaces the pending one.
        let second = tokens.insert(archive());
        assert_ne!(first, second);
        assert!(tokens.get(&first).is_none());
        assert_eq!(tokens.pending().as_deref(), Some(second.as_str()));
        assert!(!tokens.remove(&first));
        assert!(tokens.remove(&second));
        assert!(!tokens.remove(&second));
        assert_eq!(tokens.pending(), None);

        // An expired token is unknown and is dropped.
        let quick = BackupTokens::with_ttl(Duration::ZERO);
        let token = quick.insert(archive());
        assert!(quick.get(&token).is_none());
        assert_eq!(quick.pending(), None);
        let token = quick.insert(archive());
        assert!(!quick.remove(&token));
        assert_eq!(quick.pending(), None);
        assert_eq!(BackupTokens::default().ttl, PREVIEW_TOKEN_TTL);
    }

    #[test]
    fn discard_is_idempotent_and_keeps_a_newer_preview() {
        let tokens = BackupTokens::new();
        let old = tokens.insert(archive());
        assert_eq!(discard(&tokens, &old), BackupReply::Discarded);
        assert_eq!(discard(&tokens, &old), BackupReply::Discarded);
        assert_eq!(discard(&tokens, "never-issued"), BackupReply::Discarded);
        // A stale token leaves another preview's newer token alone.
        let newer = tokens.insert(archive());
        assert_eq!(discard(&tokens, &old), BackupReply::Discarded);
        assert!(tokens.get(&newer).is_some());

        let quick = BackupTokens::with_ttl(Duration::ZERO);
        let expired = quick.insert(archive());
        assert_eq!(discard(&quick, &expired), BackupReply::Discarded);
        assert_eq!(quick.pending(), None);
    }

    #[test]
    fn run_needs_paths_and_reports_unreadable_files_by_code() {
        let shared = shared();
        let tokens = BackupTokens::new();
        let no_path = BackupCommand::Export {
            sections: vec!["map".into()],
            include_downloaded_responses: false,
            path: None,
        };
        assert!(matches!(
            run(&shared, &tokens, no_path),
            Err(BackupError::PathRequired("export"))
        ));
        assert!(matches!(
            run(&shared, &tokens, BackupCommand::Preview { path: None }),
            Err(BackupError::PathRequired("preview"))
        ));

        let dir = temp_dir("unreadable");
        let text = dir.join("notes.txt");
        std::fs::write(&text, "hello").expect("write");
        let err = preview(&shared, &tokens, &text).expect_err("not an archive");
        assert!(matches!(err, BackupError::Unreadable(_)), "{err}");
        assert!(err.to_string().starts_with("not_gzip_or_json: "), "{err}");
        let other = dir.join("other.json");
        std::fs::write(&other, r#"{"format":"something-else"}"#).expect("write");
        let err = preview(&shared, &tokens, &other).expect_err("another format");
        assert!(err.to_string().starts_with("not_an_archive: "), "{err}");
        let err = preview(&shared, &tokens, &dir.join("missing.json.gz")).expect_err("missing");
        assert!(matches!(err, BackupError::Io { .. }), "{err}");
        assert_eq!(tokens.pending(), None);

        // An export into a folder that does not exist writes nothing.
        let err = export(&shared, &["map".into()], false, &dir.join("no/such/x.gz"))
            .expect_err("no folder");
        assert!(matches!(err, BackupError::Io { .. }), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_codecs_add_responses_after_the_settings_codecs() {
        let settings: Vec<&str> = crate::config::codecs().iter().map(|c| c.name()).collect();
        let all: Vec<&str> = backup_codecs().iter().map(|c| c.name()).collect();
        assert_eq!(all.len(), settings.len() + 1);
        assert_eq!(all[..settings.len()], settings[..]);
        assert_eq!(all.last(), Some(&RESPONSES_SECTION));
    }

    #[test]
    fn inventory_lists_every_section_with_sizes_and_read_only_ones() {
        let shared = shared();
        let user = crate::parse_stationxml_responses(&station_xml("QNAA"), "a.xml").expect("xml");
        let fdsn = crate::parse_stationxml_responses(&station_xml("QNBB"), "FDSN").expect("xml");
        shared
            .responses
            .insert_epochs(user, ResponseOrigin::User)
            .expect("user epoch");
        shared
            .responses
            .insert_epochs(fdsn, ResponseOrigin::Fdsn)
            .expect("fdsn epoch");
        shared
            .store
            .write(|tx| tx.put_section("map", 99, &json!({"base": "future"})))
            .expect("newer map");

        let sections = inventory(&shared).expect("inventory");
        let names: Vec<&str> = sections.iter().map(|s| s.section.as_str()).collect();
        let expected: Vec<&str> = backup_codecs().iter().map(|c| c.name()).collect();
        assert_eq!(names, expected);
        let get = |name: &str| sections.iter().find(|s| s.section == name).expect(name);

        let sources = get("sources");
        assert_eq!(sources.items, Some(2));
        assert!(sources.default_export && !sources.read_only);
        let names: Vec<String> = (shared.config.view().expect("view").sources)
            .iter()
            .map(|s| s.name.clone())
            .collect();
        assert_eq!(sources.summary, SectionSummary::Sources { count: 2, names });
        assert!(sources.bytes > 0);
        assert_eq!(get("subscriptions").items, Some(0));
        assert_eq!(get("general").items, None);

        let map = get("map");
        assert!(map.read_only);
        assert_eq!((map.bytes, map.items), (0, None));
        assert_eq!(map.summary, SectionSummary::NewerSchema { schema: 99 });

        assert!(!get("window").default_export);
        let responses = get("responses");
        assert!(!responses.default_export);
        assert_eq!(responses.items, Some(1));
        let downloaded = responses.downloaded.expect("downloaded");
        assert_eq!(downloaded.items, 1);
        assert!(downloaded.bytes > 0);
        assert_eq!(
            responses.summary,
            SectionSummary::Responses {
                epochs: 2,
                imported: 1,
                downloaded: 1,
                stations: 2,
            }
        );
        assert!(
            sections
                .iter()
                .all(|s| s.section == "responses" || s.downloaded.is_none())
        );
    }

    #[test]
    fn inventory_summarises_the_default_settings_of_every_section() {
        let shared = shared();
        let sources: Vec<String> = (shared.config.view().expect("view").sources)
            .iter()
            .map(|s| s.name.clone())
            .collect();
        // The default layout's channel rows.
        let rows = crate::config::default_sections()["workspace"]["rows"]
            .as_array()
            .map_or(0, Vec::len);
        assert!(rows > 0);
        let summaries: Vec<(String, SectionSummary)> = inventory(&shared)
            .expect("inventory")
            .into_iter()
            .map(|s| (s.section, s.summary))
            .collect();
        let expected = [
            (
                "general",
                SectionSummary::General {
                    locale: Locale::ZhTw,
                    timezone: DisplayTimeZone::Taipei,
                    theme: Theme::Dark,
                },
            ),
            ("time", SectionSummary::NtpBuiltIn),
            (
                "sources",
                SectionSummary::Sources {
                    count: sources.len(),
                    names: sources,
                },
            ),
            (
                "subscriptions",
                SectionSummary::Subscriptions {
                    pinned: 0,
                    unpinned: 0,
                },
            ),
            (
                "stations",
                SectionSummary::Stations {
                    history_stations: 0,
                    picker: PickerMode::Map,
                },
            ),
            (
                "monitor",
                SectionSummary::Monitor {
                    step_s: 30.0,
                    window_s: 300.0,
                    notify_magnitude: 3.0,
                },
            ),
            (
                "locate",
                SectionSummary::Locate {
                    method: "phasenet".into(),
                    model: "taiwan_h14_1d".into(),
                    station_terms: true,
                },
            ),
            (
                "display",
                SectionSummary::Display {
                    density: Density::Compact,
                    pick_display: PickDisplay::All,
                    palette: SpectroPalette::Inferno,
                    spectro_window_s: crate::spectro::DEFAULT_SPECTRO_WINDOW_S,
                },
            ),
            (
                "channel_prefs",
                SectionSummary::ChannelPrefs { channels: 0 },
            ),
            (
                "map",
                SectionSummary::Map {
                    base: MapBase::Standard,
                },
            ),
            ("keybindings", SectionSummary::Keybindings { overrides: 0 }),
            ("workspace", SectionSummary::Workspace { rows }),
            ("window", SectionSummary::Window { windows: 0 }),
            (
                "responses",
                SectionSummary::Responses {
                    epochs: 0,
                    imported: 0,
                    downloaded: 0,
                    stations: 0,
                },
            ),
        ]
        .map(|(name, summary)| (name.to_owned(), summary));
        assert_eq!(summaries, expected);
    }

    #[test]
    fn preview_summarises_the_file_and_leaves_unknown_sections_empty() {
        let shared = shared();
        let tokens = BackupTokens::new();
        let dir = temp_dir("summary");
        let path = dir.join("settings.json");
        let file = json!({
            "format": "quakeneko-settings", "version": 1, "app_version": "t",
            "created": "2026-12-15T00:00:00Z",
            "sections": {
                "time": {"schema": 1, "data": {"ntp_server": "time.example.org"}},
                "keybindings": {"schema": 1, "data": {"overrides": {"save": ["Ctrl+S"]}}},
                "map": {"schema": 1, "data": [1, 2]},
                "future_thing": {"schema": 1, "data": {"x": 1}},
            },
        });
        std::fs::write(&path, file.to_string()).expect("write");
        let BackupReply::Preview { sections, .. } =
            preview(&shared, &tokens, &path).expect("preview")
        else {
            panic!("not a preview");
        };
        let summary = |name: &str| {
            sections
                .iter()
                .find(|s| s.section == name)
                .map(|s| s.summary.clone())
                .expect(name)
        };
        assert_eq!(
            summary("time"),
            SectionSummary::NtpServer {
                host: "time.example.org".into()
            }
        );
        // Summarised from the file even when the section cannot be imported.
        assert_eq!(
            summary("keybindings"),
            SectionSummary::Keybindings { overrides: 1 }
        );
        assert_eq!(summary("map"), SectionSummary::Empty);
        assert_eq!(summary("future_thing"), SectionSummary::Empty);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn section_summaries_round_trip_tagged_by_kind() {
        let all = [
            SectionSummary::General {
                locale: Locale::Ja,
                timezone: DisplayTimeZone::Utc,
                theme: Theme::System,
            },
            SectionSummary::NtpServer {
                host: "ntp.example.org:123".into(),
            },
            SectionSummary::NtpBuiltIn,
            SectionSummary::Sources {
                count: 2,
                names: vec!["EarthScope".into(), "GEOFON (GFZ)".into()],
            },
            SectionSummary::Subscriptions {
                pinned: 1,
                unpinned: 2,
            },
            SectionSummary::Stations {
                history_stations: 3,
                picker: PickerMode::List,
            },
            SectionSummary::Monitor {
                step_s: 30.0,
                window_s: 300.0,
                notify_magnitude: 3.5,
            },
            SectionSummary::Locate {
                method: "sta_lta".into(),
                model: "taiwan_h14_1d".into(),
                station_terms: false,
            },
            SectionSummary::Display {
                density: Density::Spacious,
                pick_display: PickDisplay::Current,
                palette: SpectroPalette::Grayscale,
                spectro_window_s: 2.5,
            },
            SectionSummary::ChannelPrefs { channels: 4 },
            SectionSummary::Map {
                base: MapBase::Terrain,
            },
            SectionSummary::Keybindings { overrides: 5 },
            SectionSummary::Workspace { rows: 6 },
            SectionSummary::Window { windows: 7 },
            SectionSummary::Responses {
                epochs: 10,
                imported: 8,
                downloaded: 2,
                stations: 3,
            },
            SectionSummary::NewerSchema { schema: 99 },
            SectionSummary::Empty,
        ];
        let mut kinds = Vec::new();
        for summary in all {
            let value = serde_json::to_value(&summary).expect("json");
            kinds.push(value["kind"].as_str().expect("kind").to_owned());
            let back: SectionSummary = serde_json::from_value(value).expect("parse");
            assert_eq!(back, summary);
        }
        // Each kind is a `backup.summary.<kind>` key of the page.
        assert_eq!(
            kinds,
            [
                "general",
                "ntp_server",
                "ntp_built_in",
                "sources",
                "subscriptions",
                "stations",
                "monitor",
                "locate",
                "display",
                "channel_prefs",
                "map",
                "keybindings",
                "workspace",
                "window",
                "responses",
                "newer_schema",
                "empty",
            ]
        );
        assert_eq!(
            serde_json::to_value(SectionSummary::General {
                locale: Locale::ZhTw,
                timezone: DisplayTimeZone::Taipei,
                theme: Theme::Dark,
            })
            .expect("json"),
            json!({"kind": "general", "locale": "zh-TW", "timezone": "taipei", "theme": "dark"})
        );
        assert_eq!(
            serde_json::to_value(SectionSummary::Display {
                density: Density::Standard,
                pick_display: PickDisplay::All,
                palette: SpectroPalette::Inferno,
                spectro_window_s: 5.0,
            })
            .expect("json"),
            json!({
                "kind": "display",
                "density": "standard",
                "pick_display": "all",
                "palette": "inferno",
                "spectro_window_s": 5.0
            })
        );
        assert_eq!(
            serde_json::to_value(SectionSummary::Sources {
                count: 1,
                names: vec!["Local".into()],
            })
            .expect("json"),
            json!({"kind": "sources", "count": 1, "names": ["Local"]})
        );
        assert_eq!(
            serde_json::to_value(SectionSummary::Empty).expect("json"),
            json!({"kind": "empty"})
        );
        // An inventory row carries it as an object.
        let row = SectionInfo {
            section: "time".into(),
            summary: SectionSummary::NtpBuiltIn,
            bytes: 2,
            items: None,
            default_export: true,
            read_only: false,
            downloaded: None,
        };
        assert_eq!(
            serde_json::to_value(row).expect("json")["summary"],
            json!({"kind": "ntp_built_in"})
        );
    }

    #[test]
    fn replies_serialise_as_the_page_reads_them() {
        let keyed = BackupDiff::Keyed(ImportCounts {
            added: 1,
            changed: 2,
            removed: 3,
            unchanged: 4,
        });
        assert_eq!(
            serde_json::to_value(keyed).expect("json"),
            json!({"added": 1, "changed": 2, "removed": 3, "unchanged": 4})
        );
        let fields = BackupDiff::Fields {
            fields: vec!["theme".into()],
        };
        assert_eq!(
            serde_json::to_value(fields).expect("json"),
            json!({"fields": ["theme"]})
        );
        assert_eq!(
            serde_json::to_value(BackupReply::Cancelled).expect("json"),
            json!({"type": "cancelled"})
        );
        let error = BackupProblem::from(
            Problem::new(ProblemCode::NewerSchema, "newer")
                .with_section("map")
                .at("base"),
        );
        assert_eq!(
            serde_json::to_value(error).expect("json"),
            json!({"code": "newer_schema", "severity": "error", "section": "map",
                   "path": "base", "message": "newer"})
        );
        let warning = BackupProblem::from(Problem::new(ProblemCode::UnknownSection, "?"));
        assert_eq!(
            serde_json::to_value(warning).expect("json"),
            json!({"code": "unknown_section", "severity": "warning", "message": "?"})
        );
        let cmd: BackupCommand = serde_json::from_value(json!({
            "type": "apply", "token": "t", "plan": {"map": "overwrite", "sources": "merge"}
        }))
        .expect("apply");
        let BackupCommand::Apply { plan, .. } = cmd else {
            panic!("apply");
        };
        assert_eq!(plan.get("sources"), Some(&ImportMode::Merge));
        let cmd: BackupCommand =
            serde_json::from_value(json!({"type": "export", "sections": ["map"]})).expect("export");
        assert_eq!(
            cmd,
            BackupCommand::Export {
                sections: vec!["map".into()],
                include_downloaded_responses: false,
                path: None
            }
        );
    }

    #[test]
    fn default_file_name_follows_the_display_timezone() {
        let shared = shared();
        let name = default_file_name(&shared).expect("name");
        assert!(
            name.starts_with("quakeneko-") && name.ends_with(".json.gz"),
            "{name}"
        );
        assert_eq!(name.len(), "quakeneko-20261215-1036.json.gz".len());
    }
}
