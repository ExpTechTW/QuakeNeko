//! The memory the app takes, followed from its start: for the memory page of
//! the log window and for the log (docs/ARCHITECTURE.md, "Memory").
//!
//! Once a second the watch reads what the system counts for the process and
//! what the program itself holds. The difference is freed memory the
//! allocator keeps, and what the system's libraries use. A new high is
//! broken down by purpose at once, so the page can still show later what the
//! memory went to.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qn_engine::{EngineMemory, TableMemory};
use serde::Serialize;

use crate::hub::ShellHub;
use crate::lock;
use crate::process_memory::{
    give_back, live_bytes, machine_bytes, process_bytes, web_view_processes,
};

const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;

/// Seconds a point of the timeline stands for, and how many are kept: three
/// hours.
const POINT_S: f64 = 10.0;
const POINTS: usize = 1080;

/// A high counts as new once it is this much above the last one, so a slow
/// rise is not broken down every second.
const NEW_HIGH: f64 = 1.05;

/// Freed memory is given back once it is more than this, and the program has
/// held about the same for [`STEADY_S`] seconds.
const KEPT_LIMIT: u64 = 256 * MB;
const STEADY_S: u32 = 5;
const STEADY_BYTES: u64 = 32 * MB;

/// What the memory goes to at one moment, in bytes.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Breakdown {
    /// Unix time.
    at: f64,
    /// What the system counts for the process.
    process: u64,
    /// What the program holds from its allocator, everything below included.
    live: u64,
    engines: Vec<EngineShare>,
    tables: TableMemory,
    /// The processes that draw the pages, beside this one.
    pages: u64,
}

/// One window's engine: `main`, or `manual-<n>`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct EngineShare {
    window: String,
    /// `None` when the engine was too busy to say.
    memory: Option<EngineMemory>,
}

/// What the page shows.
#[derive(Debug, Serialize)]
pub(crate) struct MemoryReport {
    now: Breakdown,
    /// The highest since the app started, broken down when it was reached.
    peak: Breakdown,
    /// The machine's memory.
    machine: Option<u64>,
    /// `(Unix time, process, live)` every [`POINT_S`] seconds, oldest first:
    /// the highest of those seconds.
    timeline: Vec<(f64, u64, u64)>,
}

/// Follows the process's memory.
pub(crate) struct MemoryWatch {
    hub: Weak<ShellHub>,
    past: Mutex<Past>,
}

/// What the watch remembers.
#[derive(Default)]
struct Past {
    timeline: VecDeque<(f64, u64, u64)>,
    peak: Option<Breakdown>,
    /// The highest number of whole GB written to the log.
    logged_gb: u64,
    /// What the program held a second ago, and for how many seconds it has
    /// held about that.
    live: u64,
    steady: u32,
    /// What the allocator kept after it last gave memory back: asking again
    /// before there is more would change nothing.
    kept: u64,
}

impl Past {
    /// Takes one reading into the timeline.
    fn note(&mut self, at: f64, process: u64, live: u64) {
        match self.timeline.back_mut() {
            // A clock set back starts a new point too.
            Some(last) if (0.0..POINT_S).contains(&(at - last.0)) => {
                if process > last.1 {
                    (last.1, last.2) = (process, live);
                }
            }
            _ => {
                self.timeline.push_back((at, process, live));
                if self.timeline.len() > POINTS {
                    self.timeline.pop_front();
                }
            }
        }
        self.steady = if live.abs_diff(self.live) <= STEADY_BYTES {
            self.steady + 1
        } else {
            0
        };
        self.live = live;
        self.kept = self.kept.min(process.saturating_sub(live));
    }

    fn is_new_high(&self, process: u64) -> bool {
        self.peak
            .as_ref()
            .is_none_or(|peak| process as f64 > peak.process as f64 * NEW_HIGH)
    }

    /// Whether to ask the allocator for the memory it keeps.
    fn should_give_back(&self, process: u64, live: u64) -> bool {
        self.steady >= STEADY_S && process.saturating_sub(live) > self.kept + KEPT_LIMIT
    }

    /// Keeps `high` as the highest, and says whether it belongs in the log:
    /// each whole GB does once.
    fn set_high(&mut self, high: Breakdown) -> bool {
        let gb = high.process / GB;
        let log = gb > self.logged_gb;
        self.logged_gb = self.logged_gb.max(gb);
        self.peak = Some(high);
        log
    }
}

impl MemoryWatch {
    pub(crate) fn new(hub: &Arc<ShellHub>) -> Arc<Self> {
        Arc::new(Self {
            hub: Arc::downgrade(hub),
            past: Mutex::default(),
        })
    }

    /// Reads the memory once a second until the app's engines are gone.
    pub(crate) fn start(self: &Arc<Self>) {
        let watch = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("qn-memory".into())
            .spawn(move || {
                while watch.hub.strong_count() > 0 {
                    watch.read();
                    thread::sleep(Duration::from_secs(1));
                }
            });
        if let Err(err) = spawned {
            log::warn!("memory: cannot follow it: {err}");
        }
    }

    fn read(&self) {
        let Some(process) = process_bytes(std::process::id()) else {
            return;
        };
        let live = live_bytes();
        let (new_high, give) = {
            let mut past = lock(&self.past);
            past.note(unix_now(), process, live);
            (
                past.is_new_high(process),
                past.should_give_back(process, live),
            )
        };
        // The engines are asked without the lock: they may be busy.
        if new_high && let Some(high) = self.breakdown() {
            let line = high.to_string();
            if lock(&self.past).set_high(high) {
                log::info!("memory: {line}");
            }
        }
        if give {
            give_back();
            let after = process_bytes(std::process::id()).unwrap_or(process);
            let kept = after.saturating_sub(live_bytes());
            lock(&self.past).kept = kept;
            let given = process.saturating_sub(after);
            if given >= 64 * MB {
                log::info!(
                    "memory: gave {} of freed memory back to the system",
                    Size(given)
                );
            }
        }
    }

    /// What the memory goes to now.
    fn breakdown(&self) -> Option<Breakdown> {
        let hub = self.hub.upgrade()?;
        let engines = hub
            .engines()
            .into_iter()
            .map(|(window, shell)| EngineShare {
                window,
                memory: shell.memory(),
            })
            .collect();
        Some(Breakdown {
            at: unix_now(),
            process: process_bytes(std::process::id()).unwrap_or(0),
            live: live_bytes(),
            engines,
            tables: hub.shared.tables.memory(),
            pages: web_view_processes()
                .into_iter()
                .filter_map(process_bytes)
                .sum(),
        })
    }

    pub(crate) fn report(&self) -> Result<MemoryReport, String> {
        let now = self.breakdown().ok_or("the app is closing")?;
        let past = lock(&self.past);
        // Higher than the kept high by less than counts as a new one.
        let peak = past
            .peak
            .clone()
            .filter(|peak| peak.process >= now.process)
            .unwrap_or_else(|| now.clone());
        Ok(MemoryReport {
            now,
            peak,
            machine: machine_bytes(),
            timeline: past.timeline.iter().copied().collect(),
        })
    }
}

impl fmt::Display for Breakdown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} in use by the app", Size(self.process))?;
        let mut counted = self.tables.held as u64;
        for EngineShare { window, memory } in &self.engines {
            let Some(memory) = memory else {
                write!(f, "; {window}: busy")?;
                continue;
            };
            counted += memory.bytes() as u64;
            if memory.channels > 0 || memory.analysing {
                let drawing = memory.bytes() - memory.waveforms - memory.waveforms_spare;
                write!(
                    f,
                    "; {window}: {} channels, waveforms {} + {} spare, drawing {}{}",
                    memory.channels,
                    Size(memory.waveforms as u64),
                    Size(memory.waveforms_spare as u64),
                    Size(drawing as u64),
                    if memory.analysing { ", analysing" } else { "" }
                )?;
            }
        }
        write!(
            f,
            "; 3-D tables {} held, {} read from {} files; other data {}; \
             freed or of the system {}; beside it the pages {}",
            Size(self.tables.held as u64),
            Size(self.tables.mapped as u64),
            self.tables.stations,
            Size(self.live.saturating_sub(counted)),
            Size(self.process.saturating_sub(self.live)),
            Size(self.pages)
        )
    }
}

/// A size in the log: whole MB, or GB with a decimal.
struct Size(u64);

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 >= GB {
            write!(f, "{:.1} GB", self.0 as f64 / GB as f64)
        } else {
            write!(f, "{} MB", self.0 / MB)
        }
    }
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use qn_engine::DrawingMemory;

    use super::*;
    use crate::modes::Mode;
    use crate::notice::tests::smoke_shared;
    use crate::shell::Shell;

    fn high(process: u64) -> Breakdown {
        Breakdown {
            at: 0.0,
            process,
            live: 0,
            engines: Vec::new(),
            tables: TableMemory::default(),
            pages: 0,
        }
    }

    #[test]
    fn the_timeline_keeps_the_highest_of_every_ten_seconds() {
        let mut past = Past::default();
        for (second, process) in [(0, 5), (4, 9), (9, 7), (10, 3), (19, 2), (21, 8)] {
            past.note(f64::from(second), process, process - 1);
        }
        let points: Vec<_> = past.timeline.iter().copied().collect();
        assert_eq!(points, [(0.0, 9, 8), (10.0, 3, 2), (21.0, 8, 7)]);
        for point in 0..2 * POINTS {
            past.note(100.0 + POINT_S * point as f64, 1, 1);
        }
        assert_eq!(past.timeline.len(), POINTS);
        // The clock was set back.
        past.note(50.0, 4, 4);
        assert_eq!(past.timeline.back(), Some(&(50.0, 4, 4)));
    }

    #[test]
    fn a_new_high_is_logged_once_a_gigabyte() {
        let mut past = Past::default();
        assert!(past.is_new_high(1));
        assert!(!past.set_high(high(900 * MB)));
        assert!(!past.is_new_high(910 * MB));
        assert!(past.is_new_high(1000 * MB));
        assert!(past.set_high(high(GB + 10 * MB)));
        assert!(!past.set_high(high(2 * GB - MB)));
        assert!(past.set_high(high(5 * GB)));
        assert!(!past.set_high(high(5 * GB + 500 * MB)));
    }

    #[test]
    fn freed_memory_is_asked_for_once_the_work_is_over() {
        let mut past = Past::default();
        // While the program's own share moves, nothing is asked.
        for second in 0..10 {
            past.note(f64::from(second), 4 * GB, GB + second as u64 * 100 * MB);
            assert!(!past.should_give_back(4 * GB, GB));
        }
        for second in 10..15 {
            past.note(f64::from(second), 4 * GB, GB);
        }
        assert!(!past.should_give_back(4 * GB, GB), "steady for 4 s");
        past.note(15.0, 4 * GB, GB);
        assert!(past.should_give_back(4 * GB, GB));
        // The allocator kept 1 GB: it is asked again only for more.
        past.kept = GB;
        assert!(!past.should_give_back(2 * GB + 200 * MB, GB));
        assert!(past.should_give_back(2 * GB + 300 * MB, GB));
        // It let go of that by itself: less is enough to ask again.
        past.note(16.0, GB + 100 * MB, GB);
        assert!(past.should_give_back(GB + 400 * MB, GB));
    }

    /// Every window's engine is listed, by its number, and a closed one is
    /// gone.
    #[test]
    fn a_report_breaks_the_memory_down_by_window() {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        let hub = ShellHub::new(live, None, None);
        let watch = MemoryWatch::new(&hub);
        let windows = |watch: &MemoryWatch| -> Vec<String> {
            let now = watch.report().unwrap().now;
            assert!(now.engines.iter().all(|e| e.memory.is_some()));
            now.engines.into_iter().map(|e| e.window).collect()
        };
        assert_eq!(windows(&watch), ["main"]);
        for _ in 0..10 {
            hub.create_manual_shell().expect("manual starts");
        }
        for n in 3..=9 {
            hub.remove_file_shell(&format!("manual-{n}"));
        }
        assert_eq!(
            windows(&watch),
            ["main", "manual-1", "manual-2", "manual-10"]
        );

        watch.read();
        let report = watch.report().unwrap();
        assert_eq!(report.timeline.len(), 1);
        assert!(report.now.live > 0 && report.now.process > MB);
        assert!(report.peak.process >= report.now.process);
        assert!(report.machine.is_some_and(|all| all > report.now.process));

        hub.shutdown_all();
        drop(hub);
        assert!(watch.report().is_err());
    }

    #[test]
    fn the_log_line_names_every_part() {
        let engine = EngineMemory {
            channels: 1464,
            samples: 167_000_000,
            waveforms: 640 << 20,
            waveforms_spare: 50 << 20,
            drawing: DrawingMemory {
                rows: 1464,
                levels: 100 << 20,
                columns: 60 << 20,
                spectra: 40 << 20,
            },
            analysing: true,
        };
        let share = |window: &str, memory| EngineShare {
            window: window.into(),
            memory,
        };
        let line = Breakdown {
            live: 1500 * MB,
            engines: vec![
                share("main", Some(EngineMemory::default())),
                share("manual-1", Some(engine)),
                share("manual-2", None),
            ],
            tables: TableMemory {
                stations: 488,
                held: 1 << 20,
                mapped: 4_000 << 20,
            },
            pages: 300 * MB,
            ..high(2560 * MB)
        }
        .to_string();
        assert_eq!(
            line,
            "2.5 GB in use by the app; manual-1: 1464 channels, waveforms 640 MB + 50 MB spare, \
             drawing 200 MB, analysing; manual-2: busy; 3-D tables 1 MB held, 3.9 GB read from \
             488 files; other data 609 MB; freed or of the system 1.0 GB; beside it the pages \
             300 MB"
        );
    }
}
