//! Daily + size-based rotating file logger for QuakeNeko desktop.
//!
//! Writes structured log lines to `quakeneko-YYYY-MM-DD.log` inside the
//! configured log directory, rotating automatically when the local calendar
//! date rolls over or when the active file reaches [`RotationPolicy::max_file_bytes`].
//! Old rotated files are pruned by age (`max_days`) and total file count (`max_files`).

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate};
use log::{Level, Log, Metadata, Record};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

const FILE_PREFIX: &str = "quakeneko-";
const FILE_SUFFIX: &str = ".log";
const DEFAULT_FILTER: &str = "info,wgpu_core=warn,wgpu_hal=warn,naga=warn,tao=warn,wry=warn";
const FLUSH_INTERVAL: Duration = Duration::from_secs(2);
const BUF_CAPACITY: usize = 8 * 1024;
const RING_CAPACITY: usize = 2000;

/// Active log directory once initialized for this process.
static ACTIVE_LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
/// App handle used to stream live log entries to the dedicated `log` window when open.
static LOG_APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
/// Bounded in-memory ring buffer backing the live Log Window.
static LOG_RING: OnceLock<Mutex<VecDeque<LogEntry>>> = OnceLock::new();
static LOG_SEQ: AtomicU64 = AtomicU64::new(1);

/// One structured log line shown in the standalone Log Window.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct LogEntry {
    pub seq: u64,
    pub time: String,
    pub level: String,
    pub target: String,
    pub message: String,
}

fn ring() -> &'static Mutex<VecDeque<LogEntry>> {
    LOG_RING.get_or_init(|| Mutex::new(VecDeque::with_capacity(256)))
}

/// Registers the Tauri app handle so live log entries stream to the `log` window while open.
pub(crate) fn attach_app(app: AppHandle) {
    let _ = LOG_APP_HANDLE.set(app);
}

/// Returns a snapshot of recent log entries from the in-memory ring buffer.
pub(crate) fn recent_entries() -> Vec<LogEntry> {
    ring()
        .lock()
        .map(|buf| buf.iter().cloned().collect())
        .unwrap_or_default()
}

/// Clears the in-memory ring buffer (on-disk rotating log files remain untouched).
pub(crate) fn clear_recent() {
    if let Ok(mut buf) = ring().lock() {
        buf.clear();
    }
}

fn push_ring_entry(now: DateTime<Local>, level: Level, target: &str, message: &str) -> LogEntry {
    let entry = LogEntry {
        seq: LOG_SEQ.fetch_add(1, Ordering::Relaxed),
        time: now.format("%H:%M:%S%.3f").to_string(),
        level: level.as_str().to_ascii_lowercase(),
        target: target.to_string(),
        message: message.to_string(),
    };
    if let Ok(mut buf) = ring().lock() {
        if buf.len() >= RING_CAPACITY {
            buf.pop_front();
        }
        buf.push_back(entry.clone());
    }
    entry
}

/// Rotation and retention limits for [`RotatingFileLogger`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RotationPolicy {
    /// Rotate the active file once it reaches this many bytes.
    pub max_file_bytes: u64,
    /// Delete rotated log files whose date is strictly older than `today - max_days`.
    pub max_days: i64,
    /// Keep at most this many `quakeneko-*.log` files in the directory (oldest removed first).
    pub max_files: usize,
}

impl Default for RotationPolicy {
    fn default() -> Self {
        Self {
            max_file_bytes: 10 * 1024 * 1024, // 10 MiB per file
            max_days: 14,                     // retain 14 days
            max_files: 30,                    // hard cap on total files (~300 MiB worst-case)
        }
    }
}

/// Returns the active log directory path, if file logging was initialized.
pub(crate) fn active_dir() -> Option<&'static Path> {
    ACTIVE_LOG_DIR.get().map(PathBuf::as_path)
}

/// Initializes the global `log` backend writing into `dir` with default
/// rotation policy (`10 MiB` per file, `14` days / `30` files retention) and
/// installs a panic hook so crashes are persisted before exit.
pub(crate) fn init(dir: PathBuf) -> io::Result<()> {
    let filter_spec = std::env::var("RUST_LOG").ok();
    let echo_stderr = filter_spec.is_some() || cfg!(debug_assertions);
    let filter = build_filter(filter_spec.as_deref());
    let max_level = filter.filter();

    let logger =
        RotatingFileLogger::new(dir.clone(), RotationPolicy::default(), filter, echo_stderr)?;
    let _ = ACTIVE_LOG_DIR.set(dir);

    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(max_level);
        install_panic_hook();
    }
    Ok(())
}

/// Flushes buffered log records to disk. Safe to call during shutdown.
pub(crate) fn flush() {
    log::logger().flush();
}

/// Routes a frontend error/warning message into the rotating log file.
pub(crate) fn record_frontend(level: &str, message: &str) {
    match level.trim().to_ascii_lowercase().as_str() {
        "error" | "fatal" => log::error!(target: "frontend", "{message}"),
        "warn" | "warning" => log::warn!(target: "frontend", "{message}"),
        "debug" => log::debug!(target: "frontend", "{message}"),
        "trace" => log::trace!(target: "frontend", "{message}"),
        _ => log::info!(target: "frontend", "{message}"),
    }
}

fn build_filter(spec: Option<&str>) -> env_logger::Logger {
    let mut builder = env_logger::Builder::new();
    match spec {
        Some(raw) if !raw.trim().is_empty() => {
            builder.parse_filters(raw);
        }
        _ => {
            builder.parse_filters(DEFAULT_FILTER);
        }
    }
    builder.build()
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown location".into());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".into()
        };
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("unnamed");
        log::error!(
            target: "panic",
            "thread '{thread_name}' panicked at {location}: {payload}"
        );
        log::logger().flush();
        previous(info);
    }));
}

struct WriterState {
    dir: PathBuf,
    policy: RotationPolicy,
    active_date: NaiveDate,
    writer: Option<BufWriter<File>>,
    written_bytes: u64,
    last_flush: Instant,
}

impl WriterState {
    fn open(dir: PathBuf, policy: RotationPolicy, today: NaiveDate) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let (writer, written_bytes) = open_daily_file(&dir, today)?;
        let state = Self {
            dir,
            policy,
            active_date: today,
            writer: Some(writer),
            written_bytes,
            last_flush: Instant::now(),
        };
        state.prune(today);
        Ok(state)
    }

    fn write_entry(
        &mut self,
        now: DateTime<Local>,
        level: Level,
        target: &str,
        message: &str,
    ) -> io::Result<()> {
        let today = now.date_naive();
        if today != self.active_date {
            self.roll_to_date(today)?;
        }

        let line = format!(
            "{} [{:<5}] [{}] {}\n",
            now.format("%Y-%m-%dT%H:%M:%S%.3f%:z"),
            level.as_str(),
            target,
            message
        );
        let bytes = line.as_bytes();

        if self.policy.max_file_bytes > 0
            && self.written_bytes > 0
            && self.written_bytes.saturating_add(bytes.len() as u64) > self.policy.max_file_bytes
        {
            self.rotate_current_file(today)?;
        }

        if self.writer.is_none() {
            let (writer, size) = open_daily_file(&self.dir, today)?;
            self.writer = Some(writer);
            self.written_bytes = size;
        }

        if let Some(writer) = self.writer.as_mut() {
            writer.write_all(bytes)?;
            self.written_bytes = self.written_bytes.saturating_add(bytes.len() as u64);

            let urgent = matches!(level, Level::Error | Level::Warn);
            if urgent || self.last_flush.elapsed() >= FLUSH_INTERVAL {
                writer.flush()?;
                self.last_flush = Instant::now();
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(writer) = self.writer.as_mut() {
            writer.flush()?;
        }
        self.last_flush = Instant::now();
        Ok(())
    }

    fn close_writer(&mut self) {
        if let Some(mut writer) = self.writer.take() {
            let _ = writer.flush();
        }
    }

    fn roll_to_date(&mut self, next_date: NaiveDate) -> io::Result<()> {
        self.close_writer();
        let (writer, written_bytes) = open_daily_file(&self.dir, next_date)?;
        self.active_date = next_date;
        self.writer = Some(writer);
        self.written_bytes = written_bytes;
        self.last_flush = Instant::now();
        self.prune(next_date);
        Ok(())
    }

    fn rotate_current_file(&mut self, today: NaiveDate) -> io::Result<()> {
        // Close the file handle before renaming so Windows does not reject the rename.
        self.close_writer();

        let active_path = daily_path(&self.dir, today, None);
        if active_path.exists() {
            let next_part = next_part_index(&self.dir, today);
            let archived_path = daily_path(&self.dir, today, Some(next_part));
            fs::rename(&active_path, &archived_path)?;
        }

        let (writer, written_bytes) = open_daily_file(&self.dir, today)?;
        self.writer = Some(writer);
        self.written_bytes = written_bytes;
        self.last_flush = Instant::now();
        self.prune(today);
        Ok(())
    }

    fn prune(&self, today: NaiveDate) {
        prune_logs(&self.dir, today, self.policy);
    }
}

struct RotatingFileLogger {
    filter: env_logger::Logger,
    echo_stderr: bool,
    state: Mutex<WriterState>,
}

impl RotatingFileLogger {
    fn new(
        dir: PathBuf,
        policy: RotationPolicy,
        filter: env_logger::Logger,
        echo_stderr: bool,
    ) -> io::Result<Self> {
        let today = Local::now().date_naive();
        let state = WriterState::open(dir, policy, today)?;
        Ok(Self {
            filter,
            echo_stderr,
            state: Mutex::new(state),
        })
    }
}

impl Log for RotatingFileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.filter.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        if !self.filter.matches(record) {
            return;
        }
        let now = Local::now();
        let message = format!("{}", record.args());
        let entry = push_ring_entry(now, record.level(), record.target(), &message);
        if self.echo_stderr {
            let _ = writeln!(
                io::stderr(),
                "{} [{:<5}] [{}] {}",
                entry.time,
                record.level().as_str(),
                record.target(),
                message
            );
        }
        if let Ok(mut state) = self.state.lock() {
            let _ = state.write_entry(now, record.level(), record.target(), &message);
        }
        if let Some(app) = LOG_APP_HANDLE.get()
            && let Some(win) = app.get_webview_window("log")
        {
            let _ = win.emit("log-entry", &entry);
        }
    }

    fn flush(&self) {
        if let Ok(mut state) = self.state.lock() {
            let _ = state.flush();
        }
    }
}

fn daily_path(dir: &Path, date: NaiveDate, part: Option<u32>) -> PathBuf {
    let stem = date.format("%Y-%m-%d");
    match part {
        Some(n) => dir.join(format!("{FILE_PREFIX}{stem}.{n}{FILE_SUFFIX}")),
        None => dir.join(format!("{FILE_PREFIX}{stem}{FILE_SUFFIX}")),
    }
}

fn open_daily_file(dir: &Path, date: NaiveDate) -> io::Result<(BufWriter<File>, u64)> {
    fs::create_dir_all(dir)?;
    let path = daily_path(dir, date, None);
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    Ok((BufWriter::with_capacity(BUF_CAPACITY, file), size))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ParsedLogFile {
    date: NaiveDate,
    /// `1` for archived `.1.log`, `2` for `.2.log`, ..., `u32::MAX` for the active `.log`.
    order_in_day: u32,
    path: PathBuf,
}

fn parse_log_filename(path: &Path) -> Option<ParsedLogFile> {
    let name = path.file_name()?.to_str()?;
    let body = name.strip_prefix(FILE_PREFIX)?.strip_suffix(FILE_SUFFIX)?;
    if let Some((date_str, part_str)) = body.split_once('.') {
        let date = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()?;
        let part: u32 = part_str.parse().ok()?;
        if part == 0 {
            return None;
        }
        Some(ParsedLogFile {
            date,
            order_in_day: part,
            path: path.to_path_buf(),
        })
    } else {
        let date = NaiveDate::parse_from_str(body, "%Y-%m-%d").ok()?;
        Some(ParsedLogFile {
            date,
            order_in_day: u32::MAX,
            path: path.to_path_buf(),
        })
    }
}

fn list_log_files(dir: &Path) -> Vec<ParsedLogFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<ParsedLogFile> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter_map(|path| parse_log_filename(&path))
        .collect();
    files.sort();
    files
}

fn next_part_index(dir: &Path, date: NaiveDate) -> u32 {
    let max_existing = list_log_files(dir)
        .into_iter()
        .filter(|entry| entry.date == date && entry.order_in_day != u32::MAX)
        .map(|entry| entry.order_in_day)
        .max()
        .unwrap_or(0);
    max_existing.saturating_add(1)
}

fn prune_logs(dir: &Path, today: NaiveDate, policy: RotationPolicy) {
    let mut files = list_log_files(dir);
    if files.is_empty() {
        return;
    }

    if policy.max_days > 0 {
        let cutoff = today - chrono::TimeDelta::days(policy.max_days);
        files.retain(|entry| {
            if entry.date < cutoff {
                let _ = fs::remove_file(&entry.path);
                false
            } else {
                true
            }
        });
    }

    if policy.max_files > 0 && files.len() > policy.max_files {
        let to_remove = files.len() - policy.max_files;
        for entry in files.into_iter().take(to_remove) {
            let _ = fs::remove_file(&entry.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_log_dir(label: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "quakeneko-log-test-{}-{}-{seq}",
            label,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn local_ts(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, min, sec)
            .single()
            .unwrap()
    }

    #[test]
    fn writes_formatted_daily_file() {
        let dir = temp_log_dir("daily");
        let t = local_ts(2026, 12, 13, 21, 15, 3);
        let mut state = WriterState::open(dir.clone(), RotationPolicy::default(), t.date_naive())
            .expect("open logger");

        state
            .write_entry(t, Level::Info, "qn_engine::monitor", "cycle complete")
            .unwrap();
        state.flush().unwrap();

        let body = fs::read_to_string(dir.join("quakeneko-2026-12-13.log")).unwrap();
        assert!(body.contains("[INFO ] [qn_engine::monitor] cycle complete\n"));
        assert!(body.starts_with("2026-12-13T21:15:03.000"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_when_date_advances() {
        let dir = temp_log_dir("date-rollover");
        let day1 = local_ts(2026, 12, 13, 23, 59, 59);
        let day2 = local_ts(2026, 12, 14, 0, 0, 1);

        let mut state =
            WriterState::open(dir.clone(), RotationPolicy::default(), day1.date_naive()).unwrap();
        state
            .write_entry(day1, Level::Info, "app", "before midnight")
            .unwrap();
        state
            .write_entry(day2, Level::Info, "app", "after midnight")
            .unwrap();
        state.flush().unwrap();

        let body1 = fs::read_to_string(dir.join("quakeneko-2026-12-13.log")).unwrap();
        let body2 = fs::read_to_string(dir.join("quakeneko-2026-12-14.log")).unwrap();
        assert!(body1.contains("before midnight"));
        assert!(!body1.contains("after midnight"));
        assert!(body2.contains("after midnight"));
        assert!(!body2.contains("before midnight"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_when_max_file_bytes_exceeded() {
        let dir = temp_log_dir("size-rollover");
        let t = local_ts(2026, 12, 13, 12, 0, 0);
        let policy = RotationPolicy {
            max_file_bytes: 120,
            max_days: 14,
            max_files: 30,
        };
        let mut state = WriterState::open(dir.clone(), policy, t.date_naive()).unwrap();

        for i in 0..5 {
            let msg = format!("entry-{i}-{}", "x".repeat(40));
            state.write_entry(t, Level::Info, "app", &msg).unwrap();
        }
        state.flush().unwrap();

        let files = list_log_files(&dir);
        assert!(
            files.len() >= 3,
            "expected size rotation into multiple parts, got {:?}",
            files
        );
        assert!(dir.join("quakeneko-2026-12-13.1.log").exists());
        assert!(dir.join("quakeneko-2026-12-13.2.log").exists());
        assert!(dir.join("quakeneko-2026-12-13.log").exists());

        let combined: String = files
            .iter()
            .map(|f| fs::read_to_string(&f.path).unwrap())
            .collect();
        for i in 0..5 {
            assert!(combined.contains(&format!("entry-{i}-")));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_expired_days_and_keeps_unrelated_files() {
        let dir = temp_log_dir("prune-days");
        fs::write(dir.join("quakeneko-2026-11-20.log"), "old").unwrap();
        fs::write(dir.join("quakeneko-2026-11-20.1.log"), "old part").unwrap();
        fs::write(dir.join("quakeneko-2026-12-10.log"), "recent").unwrap();
        fs::write(dir.join("README.txt"), "keep me").unwrap();

        let today = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        let policy = RotationPolicy {
            max_file_bytes: 10 * 1024 * 1024,
            max_days: 7,
            max_files: 30,
        };
        let _state = WriterState::open(dir.clone(), policy, today).unwrap();

        assert!(!dir.join("quakeneko-2026-11-20.log").exists());
        assert!(!dir.join("quakeneko-2026-11-20.1.log").exists());
        assert!(dir.join("quakeneko-2026-12-10.log").exists());
        assert!(dir.join("quakeneko-2026-12-13.log").exists());
        assert!(dir.join("README.txt").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_oldest_files_when_exceeding_max_files() {
        let dir = temp_log_dir("prune-count");
        fs::write(dir.join("quakeneko-2026-12-10.1.log"), "1").unwrap();
        fs::write(dir.join("quakeneko-2026-12-10.log"), "2").unwrap();
        fs::write(dir.join("quakeneko-2026-12-11.log"), "3").unwrap();
        fs::write(dir.join("quakeneko-2026-12-12.log"), "4").unwrap();

        let today = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        let policy = RotationPolicy {
            max_file_bytes: 10 * 1024 * 1024,
            max_days: 30,
            max_files: 3,
        };
        let _state = WriterState::open(dir.clone(), policy, today).unwrap();

        let remaining: Vec<String> = list_log_files(&dir)
            .into_iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            remaining,
            vec![
                "quakeneko-2026-12-11.log",
                "quakeneko-2026-12-12.log",
                "quakeneko-2026-12-13.log",
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_log_filenames_strictly() {
        assert_eq!(
            parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.log")).map(|p| p.order_in_day),
            Some(u32::MAX)
        );
        assert_eq!(
            parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.2.log"))
                .map(|p| p.order_in_day),
            Some(2)
        );
        assert!(parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.0.log")).is_none());
        assert!(parse_log_filename(Path::new("/tmp/other-2026-12-13.log")).is_none());
        assert!(parse_log_filename(Path::new("/tmp/quakeneko-not-a-date.log")).is_none());
    }
}
