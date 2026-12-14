//! Daily + size-based rotating file logger for QuakeNeko desktop.
//!
//! Writes structured log lines to `quakeneko-YYYY-MM-DD.log` inside the
//! configured log directory on a fixed periodic flush timer (rather than
//! event-driven disk writes on every log call) to minimize disk I/O.
//! Rotates automatically when the local calendar date rolls over or when the
//! active file reaches [`RotationPolicy::max_file_bytes`]. Previous days' log
//! files are gzip-compressed (`*.log.gz`), and rotated files older than
//! `max_days` (default: 7 days) or beyond `max_files` are pruned.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate};
use flate2::Compression;
use flate2::write::GzEncoder;
use log::{Level, Log, Metadata, Record};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

const FILE_PREFIX: &str = "quakeneko-";
const FILE_SUFFIX: &str = ".log";
const GZ_SUFFIX: &str = ".log.gz";
const DEFAULT_FILTER: &str = "info,wgpu_core=warn,wgpu_hal=warn,naga=warn,tao=warn,wry=warn";
/// Periodic interval for flushing batched log lines to disk.
const FLUSH_INTERVAL: Duration = Duration::from_secs(10);
/// Safety memory cap: wake the writer thread early if pending lines exceed this size.
const MAX_PENDING_BYTES: usize = 256 * 1024;
/// Bounded wait during explicit `flush()` (shutdown / panic) so callers never deadlock.
const FLUSH_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
const BUF_CAPACITY: usize = 32 * 1024;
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
    /// Keep at most this many `quakeneko-*.log(.gz)` files in the directory (oldest removed first).
    pub max_files: usize,
}

impl Default for RotationPolicy {
    fn default() -> Self {
        Self {
            max_file_bytes: 10 * 1024 * 1024, // 10 MiB per file
            max_days: 7,                      // retain 7 days
            max_files: 30,                    // hard cap on total files
        }
    }
}

/// Returns the active log directory path, if file logging was initialized.
pub(crate) fn active_dir() -> Option<&'static Path> {
    ACTIVE_LOG_DIR.get().map(PathBuf::as_path)
}

/// Initializes the global `log` backend writing into `dir` with default
/// rotation policy (`10 MiB` per file, `7` days / `30` files retention,
/// gzip compression for past days, and timed 10 s batch disk writes) and
/// installs a panic hook so crashes are persisted before exit.
pub(crate) fn init(dir: PathBuf) -> io::Result<()> {
    let filter_spec = std::env::var("RUST_LOG").ok();
    let echo_stderr = filter_spec.is_some() || cfg!(debug_assertions);
    let filter = build_filter(filter_spec.as_deref());
    let max_level = filter.filter();

    let logger = RotatingFileLogger::new(
        dir.clone(),
        RotationPolicy::default(),
        filter,
        echo_stderr,
        FLUSH_INTERVAL,
    )?;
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

fn format_log_line(now: DateTime<Local>, level: Level, target: &str, message: &str) -> String {
    format!(
        "{} [{:<5}] [{}] {}\n",
        now.format("%Y-%m-%dT%H:%M:%S%.3f%:z"),
        level.as_str(),
        target,
        message
    )
}

struct PendingRecord {
    date: NaiveDate,
    line: String,
}

struct PendingQueue {
    records: Vec<PendingRecord>,
    pending_bytes: usize,
    flush_requested: u64,
    flush_completed: u64,
    shutdown: bool,
}

impl PendingQueue {
    fn new() -> Self {
        Self {
            records: Vec::new(),
            pending_bytes: 0,
            flush_requested: 0,
            flush_completed: 0,
            shutdown: false,
        }
    }
}

struct WriterState {
    dir: PathBuf,
    policy: RotationPolicy,
    active_date: NaiveDate,
    writer: Option<BufWriter<File>>,
    written_bytes: u64,
}

impl WriterState {
    /// Opens today's log file without running past-day maintenance yet.
    fn open_raw(dir: PathBuf, policy: RotationPolicy, today: NaiveDate) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let (writer, written_bytes) = open_daily_file(&dir, today)?;
        Ok(Self {
            dir,
            policy,
            active_date: today,
            writer: Some(writer),
            written_bytes,
        })
    }

    /// Opens today's log file and immediately prunes expired logs & compresses past days.
    #[cfg(test)]
    fn open(dir: PathBuf, policy: RotationPolicy, today: NaiveDate) -> io::Result<Self> {
        let state = Self::open_raw(dir, policy, today)?;
        state.maintain(today);
        Ok(state)
    }

    fn write_formatted(&mut self, date: NaiveDate, line: &str) -> io::Result<()> {
        if date != self.active_date {
            self.roll_to_date(date)?;
        }

        let bytes = line.as_bytes();
        if self.policy.max_file_bytes > 0
            && self.written_bytes > 0
            && self.written_bytes.saturating_add(bytes.len() as u64) > self.policy.max_file_bytes
        {
            self.rotate_current_file(date)?;
        }

        if self.writer.is_none() {
            let (writer, size) = open_daily_file(&self.dir, date)?;
            self.writer = Some(writer);
            self.written_bytes = size;
        }

        if let Some(writer) = self.writer.as_mut() {
            writer.write_all(bytes)?;
            self.written_bytes = self.written_bytes.saturating_add(bytes.len() as u64);
        }
        Ok(())
    }

    #[cfg(test)]
    fn write_entry(
        &mut self,
        now: DateTime<Local>,
        level: Level,
        target: &str,
        message: &str,
    ) -> io::Result<()> {
        let line = format_log_line(now, level, target, message);
        self.write_formatted(now.date_naive(), &line)
    }

    fn write_batch(&mut self, batch: &[PendingRecord]) -> io::Result<()> {
        for rec in batch {
            self.write_formatted(rec.date, &rec.line)?;
        }
        self.flush()
    }

    /// Handles midnight date rollover even during idle periods with no new logs.
    fn check_date_rollover(&mut self, today: NaiveDate) -> io::Result<()> {
        if today != self.active_date {
            self.roll_to_date(today)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(writer) = self.writer.as_mut() {
            writer.flush()?;
        }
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
        self.maintain(next_date);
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
        self.prune(today);
        Ok(())
    }

    /// Prunes expired files first (avoiding wasted compression work), then
    /// gzip-compresses all uncompressed log files from days prior to `today`.
    fn maintain(&self, today: NaiveDate) {
        self.prune(today);
        compress_past_days(&self.dir, today);
        // Re-check file count in case compression shifted part numbering.
        self.prune(today);
    }

    fn prune(&self, today: NaiveDate) {
        prune_logs(&self.dir, today, self.policy);
    }
}

/// Asynchronous periodic log writer backed by a single dedicated background
/// thread. Log producers push into an in-memory buffer without touching disk;
/// the writer wakes on a fixed interval (or explicit flush / high-water mark)
/// and commits the entire batch in one sequential flush.
struct PeriodicWriter {
    shared: Arc<(Mutex<PendingQueue>, Condvar)>,
}

impl PeriodicWriter {
    fn spawn(dir: PathBuf, policy: RotationPolicy, flush_interval: Duration) -> io::Result<Self> {
        let today = Local::now().date_naive();
        // Validate directory & active log file synchronously so `init()` reports I/O errors.
        let mut state = WriterState::open_raw(dir, policy, today)?;
        let shared = Arc::new((Mutex::new(PendingQueue::new()), Condvar::new()));
        let bg = Arc::clone(&shared);

        thread::Builder::new()
            .name("qn-log-writer".into())
            .spawn(move || {
                // Run initial pruning and gzip compression off the startup thread.
                state.maintain(today);
                let (lock, cvar) = &*bg;
                loop {
                    let deadline = Instant::now() + flush_interval;
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        let now_inst = Instant::now();
                        if guard.shutdown
                            || guard.flush_requested > guard.flush_completed
                            || guard.pending_bytes >= MAX_PENDING_BYTES
                            || now_inst >= deadline
                        {
                            break;
                        }
                        let remaining = deadline.saturating_duration_since(now_inst);
                        let (next_guard, _) = cvar
                            .wait_timeout(guard, remaining)
                            .unwrap_or_else(|e| e.into_inner());
                        guard = next_guard;
                    }

                    let batch = std::mem::take(&mut guard.records);
                    guard.pending_bytes = 0;
                    let target_flush = guard.flush_requested;
                    let stopping = guard.shutdown;
                    drop(guard);

                    if !batch.is_empty() {
                        let _ = state.write_batch(&batch);
                    } else {
                        let _ = state.check_date_rollover(Local::now().date_naive());
                    }

                    if target_flush > 0 || stopping {
                        let _ = state.flush();
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if target_flush > guard.flush_completed {
                            guard.flush_completed = target_flush;
                        }
                        cvar.notify_all();
                        if stopping {
                            break;
                        }
                    }
                }
                state.close_writer();
            })?;

        Ok(Self { shared })
    }

    fn push(&self, date: NaiveDate, line: String) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_bytes = guard.pending_bytes.saturating_add(line.len());
        guard.records.push(PendingRecord { date, line });
        // Only wake early when the safety high-water mark is reached; normal
        // traffic waits for the periodic timer to avoid event-driven disk I/O.
        if guard.pending_bytes >= MAX_PENDING_BYTES {
            cvar.notify_one();
        }
    }

    fn flush(&self) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.flush_requested = guard.flush_requested.saturating_add(1);
        let target = guard.flush_requested;
        cvar.notify_all();
        let deadline = Instant::now() + FLUSH_WAIT_TIMEOUT;
        while guard.flush_completed < target {
            let now_inst = Instant::now();
            if now_inst >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now_inst);
            let (next_guard, _) = cvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
    }

    #[cfg(test)]
    fn shutdown(&self) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.flush_requested = guard.flush_requested.saturating_add(1);
        let target = guard.flush_requested;
        guard.shutdown = true;
        cvar.notify_all();
        let deadline = Instant::now() + FLUSH_WAIT_TIMEOUT;
        while guard.flush_completed < target {
            let now_inst = Instant::now();
            if now_inst >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now_inst);
            let (next_guard, _) = cvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
    }
}

struct RotatingFileLogger {
    filter: env_logger::Logger,
    echo_stderr: bool,
    writer: PeriodicWriter,
}

impl RotatingFileLogger {
    fn new(
        dir: PathBuf,
        policy: RotationPolicy,
        filter: env_logger::Logger,
        echo_stderr: bool,
        flush_interval: Duration,
    ) -> io::Result<Self> {
        let writer = PeriodicWriter::spawn(dir, policy, flush_interval)?;
        Ok(Self {
            filter,
            echo_stderr,
            writer,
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
        let line = format_log_line(now, record.level(), record.target(), &message);
        self.writer.push(now.date_naive(), line);
        if let Some(app) = LOG_APP_HANDLE.get()
            && let Some(win) = app.get_webview_window("log")
        {
            let _ = win.emit("log-entry", &entry);
        }
    }

    fn flush(&self) {
        self.writer.flush();
    }
}

fn daily_path(dir: &Path, date: NaiveDate, part: Option<u32>) -> PathBuf {
    let stem = date.format("%Y-%m-%d");
    match part {
        Some(n) => dir.join(format!("{FILE_PREFIX}{stem}.{n}{FILE_SUFFIX}")),
        None => dir.join(format!("{FILE_PREFIX}{stem}{FILE_SUFFIX}")),
    }
}

fn daily_gz_path(dir: &Path, date: NaiveDate, part: Option<u32>) -> PathBuf {
    let stem = date.format("%Y-%m-%d");
    match part {
        Some(n) => dir.join(format!("{FILE_PREFIX}{stem}.{n}{GZ_SUFFIX}")),
        None => dir.join(format!("{FILE_PREFIX}{stem}{GZ_SUFFIX}")),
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
    compressed: bool,
    path: PathBuf,
}

fn parse_log_filename(path: &Path) -> Option<ParsedLogFile> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix(FILE_PREFIX)?;
    let (body, compressed) = if let Some(b) = rest.strip_suffix(GZ_SUFFIX) {
        (b, true)
    } else if let Some(b) = rest.strip_suffix(FILE_SUFFIX) {
        (b, false)
    } else {
        return None;
    };
    if let Some((date_str, part_str)) = body.split_once('.') {
        let date = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()?;
        let part: u32 = part_str.parse().ok()?;
        if part == 0 {
            return None;
        }
        Some(ParsedLogFile {
            date,
            order_in_day: part,
            compressed,
            path: path.to_path_buf(),
        })
    } else {
        let date = NaiveDate::parse_from_str(body, "%Y-%m-%d").ok()?;
        Some(ParsedLogFile {
            date,
            order_in_day: u32::MAX,
            compressed,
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

/// Gzip-compresses any uncompressed log files strictly older than `today`.
/// Writes to a temporary `.tmp` sibling and renames atomically before removing
/// the original `.log` so crashes never lose or corrupt archived logs.
fn compress_past_days(dir: &Path, today: NaiveDate) {
    let candidates: Vec<ParsedLogFile> = list_log_files(dir)
        .into_iter()
        .filter(|entry| entry.date < today && !entry.compressed)
        .collect();
    for entry in candidates {
        let mut target = append_extension(&entry.path, ".gz");
        if target.exists() {
            let next_part = next_part_index(dir, entry.date);
            target = daily_gz_path(dir, entry.date, Some(next_part));
        }
        if compress_file_atomic(&entry.path, &target).is_ok() {
            let _ = fs::remove_file(&entry.path);
        }
    }
}

fn append_extension(path: &Path, suffix: &str) -> PathBuf {
    let mut raw: OsString = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

fn compress_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    let tmp = append_extension(dst, ".tmp");
    let result = (|| -> io::Result<()> {
        let mut input = File::open(src)?;
        let out_file = File::create(&tmp)?;
        let mut encoder = GzEncoder::new(BufWriter::new(out_file), Compression::default());
        io::copy(&mut input, &mut encoder)?;
        let mut inner = encoder.finish()?;
        inner.flush()?;
        Ok(())
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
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
    use flate2::read::GzDecoder;
    use std::io::Read;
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

    fn read_gz_string(path: &Path) -> String {
        let file = File::open(path).unwrap();
        let mut decoder = GzDecoder::new(file);
        let mut out = String::new();
        decoder.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn default_policy_retains_seven_days() {
        assert_eq!(RotationPolicy::default().max_days, 7);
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
    fn rotates_and_gzips_yesterday_when_date_advances() {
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

        assert!(!dir.join("quakeneko-2026-12-13.log").exists());
        let gz1 = dir.join("quakeneko-2026-12-13.log.gz");
        assert!(gz1.exists(), "yesterday's log should be gzip-compressed");
        let body1 = read_gz_string(&gz1);
        let body2 = fs::read_to_string(dir.join("quakeneko-2026-12-14.log")).unwrap();
        assert!(body1.contains("before midnight"));
        assert!(!body1.contains("after midnight"));
        assert!(body2.contains("after midnight"));
        assert!(!body2.contains("before midnight"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compresses_existing_past_day_logs_on_open() {
        let dir = temp_log_dir("startup-gzip");
        fs::write(dir.join("quakeneko-2026-12-12.1.log"), "part one\n").unwrap();
        fs::write(dir.join("quakeneko-2026-12-13.log"), "yesterday\n").unwrap();

        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let _state = WriterState::open(dir.clone(), RotationPolicy::default(), today).unwrap();

        assert!(!dir.join("quakeneko-2026-12-12.1.log").exists());
        assert!(!dir.join("quakeneko-2026-12-13.log").exists());
        assert_eq!(
            read_gz_string(&dir.join("quakeneko-2026-12-12.1.log.gz")),
            "part one\n"
        );
        assert_eq!(
            read_gz_string(&dir.join("quakeneko-2026-12-13.log.gz")),
            "yesterday\n"
        );
        assert!(dir.join("quakeneko-2026-12-14.log").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_when_max_file_bytes_exceeded() {
        let dir = temp_log_dir("size-rollover");
        let t = local_ts(2026, 12, 13, 12, 0, 0);
        let policy = RotationPolicy {
            max_file_bytes: 120,
            max_days: 7,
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
        fs::write(dir.join("quakeneko-2026-12-05.log.gz"), "old gz").unwrap();
        fs::write(dir.join("quakeneko-2026-12-05.1.log"), "old part").unwrap();
        fs::write(dir.join("quakeneko-2026-12-10.log"), "recent").unwrap();
        fs::write(dir.join("README.txt"), "keep me").unwrap();

        let today = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        let _state = WriterState::open(dir.clone(), RotationPolicy::default(), today).unwrap();

        assert!(!dir.join("quakeneko-2026-12-05.log.gz").exists());
        assert!(!dir.join("quakeneko-2026-12-05.1.log").exists());
        assert!(!dir.join("quakeneko-2026-12-05.1.log.gz").exists());
        assert!(dir.join("quakeneko-2026-12-10.log.gz").exists());
        assert!(dir.join("quakeneko-2026-12-13.log").exists());
        assert!(dir.join("README.txt").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_oldest_files_when_exceeding_max_files() {
        let dir = temp_log_dir("prune-count");
        fs::write(dir.join("quakeneko-2026-12-10.1.log.gz"), "1").unwrap();
        fs::write(dir.join("quakeneko-2026-12-10.log.gz"), "2").unwrap();
        fs::write(dir.join("quakeneko-2026-12-11.log.gz"), "3").unwrap();
        fs::write(dir.join("quakeneko-2026-12-12.log.gz"), "4").unwrap();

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
                "quakeneko-2026-12-11.log.gz",
                "quakeneko-2026-12-12.log.gz",
                "quakeneko-2026-12-13.log",
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn periodic_writer_defers_disk_io_until_timer_or_flush() {
        let dir = temp_log_dir("periodic");
        let today = Local::now().date_naive();
        let path = daily_path(&dir, today, None);
        // Use a long interval first to verify push() does NOT immediately flush.
        let writer = PeriodicWriter::spawn(
            dir.clone(),
            RotationPolicy::default(),
            Duration::from_secs(60),
        )
        .unwrap();

        writer.push(
            today,
            "2026-12-14T10:00:00.000+08:00 [INFO ] [test] buffered\n".into(),
        );
        thread::sleep(Duration::from_millis(30));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "",
            "log writes must be buffered for the timer, not written immediately"
        );

        writer.flush();
        assert!(fs::read_to_string(&path).unwrap().contains("buffered"));
        writer.shutdown();

        // Now verify a short periodic interval flushes automatically without explicit flush().
        let writer2 = PeriodicWriter::spawn(
            dir.clone(),
            RotationPolicy::default(),
            Duration::from_millis(40),
        )
        .unwrap();
        writer2.push(
            today,
            "2026-12-14T10:00:01.000+08:00 [INFO ] [test] timed\n".into(),
        );
        thread::sleep(Duration::from_millis(120));
        assert!(fs::read_to_string(&path).unwrap().contains("timed"));
        writer2.shutdown();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_log_filenames_strictly() {
        let active = parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.log")).unwrap();
        assert_eq!(active.order_in_day, u32::MAX);
        assert!(!active.compressed);

        let active_gz = parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.log.gz")).unwrap();
        assert_eq!(active_gz.order_in_day, u32::MAX);
        assert!(active_gz.compressed);

        let part = parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.2.log")).unwrap();
        assert_eq!(part.order_in_day, 2);
        assert!(!part.compressed);

        let part_gz = parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.2.log.gz")).unwrap();
        assert_eq!(part_gz.order_in_day, 2);
        assert!(part_gz.compressed);

        assert!(parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.log.gz.tmp")).is_none());
        assert!(parse_log_filename(Path::new("/tmp/quakeneko-2026-12-13.0.log")).is_none());
        assert!(parse_log_filename(Path::new("/tmp/other-2026-12-13.log")).is_none());
        assert!(parse_log_filename(Path::new("/tmp/quakeneko-not-a-date.log")).is_none());
    }
}
