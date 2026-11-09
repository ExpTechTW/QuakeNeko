//! Toasts, the log console's ring buffer and in-flight request progress.

use std::collections::VecDeque;

use qn_core::Epoch;

use crate::backend::LogLevel;

/// Maximum log lines kept.
pub const LOG_CAPACITY: usize = 5000;
/// Maximum toasts shown at once (older ones are dropped; the log keeps everything).
pub const MAX_TOASTS: usize = 3;
/// Seconds a toast stays at least after the pointer leaves it.
pub const HOLD_S: f64 = 1.5;

/// A transient notification.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    /// Identifier.
    pub id: u64,
    /// Severity.
    pub level: LogLevel,
    /// Text.
    pub text: String,
    /// When it appeared.
    pub created: Epoch,
    /// How long it stays, s.
    pub ttl: f64,
}

impl Toast {
    /// Remaining life in `[0, 1]` (for fading).
    pub fn remaining(&self, now: Epoch) -> f32 {
        (1.0 - (now - self.created) / self.ttl).clamp(0.0, 1.0) as f32
    }
}

/// One log line.
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    /// When.
    pub time: Epoch,
    /// Severity.
    pub level: LogLevel,
    /// Text.
    pub text: String,
    /// Still counted on the log badge. Only warnings and errors start out unread.
    pub unread: bool,
}

/// Progress of one in-flight request.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressEntry {
    /// What is happening (an i18n key or free text).
    pub label: String,
    /// 0–1, if known.
    pub fraction: Option<f32>,
    /// When the request was sent.
    pub started: Epoch,
}

/// Toasts and the log.
#[derive(Clone, Debug, Default)]
pub struct Notifications {
    toasts: Vec<Toast>,
    log: VecDeque<LogEntry>,
    next_id: u64,
    /// Incremented when a log line is added (for autoscroll).
    pub log_version: u64,
}

impl Notifications {
    /// Shows a toast (and logs it). Errors stay longer.
    pub fn toast(&mut self, level: LogLevel, text: impl Into<String>, now: Epoch) {
        let text = text.into();
        self.log(level, text.clone(), now);
        // Merge an identical visible toast instead of stacking duplicates.
        if let Some(t) = self
            .toasts
            .iter_mut()
            .find(|t| t.text == text && t.level == level)
        {
            t.created = now;
            return;
        }
        self.next_id += 1;
        let ttl = match level {
            LogLevel::Error => 8.0,
            LogLevel::Warn => 6.0,
            _ => 4.0,
        };
        self.toasts.push(Toast {
            id: self.next_id,
            level,
            text,
            created: now,
            ttl,
        });
        if self.toasts.len() > MAX_TOASTS {
            self.toasts.remove(0);
        }
    }

    /// Adds a log line. Info never counts toward the badge. A warning or error that
    /// the ring buffer later drops stops counting too.
    pub fn log(&mut self, level: LogLevel, text: impl Into<String>, now: Epoch) {
        let text = text.into();
        // Problems also go to the process log, so they can be diagnosed from a log file.
        match level {
            LogLevel::Warn => log::warn!("{text}"),
            LogLevel::Error => log::error!("{text}"),
            _ => {}
        }
        self.log.push_back(LogEntry {
            time: now,
            level,
            text,
            unread: matches!(level, LogLevel::Warn | LogLevel::Error),
        });
        while self.log.len() > LOG_CAPACITY {
            self.log.pop_front();
        }
        self.log_version += 1;
    }

    /// Removes expired toasts.
    pub fn expire(&mut self, now: Epoch) {
        self.toasts.retain(|t| now - t.created < t.ttl);
    }

    /// Keeps a toast alive (the pointer is over it): it expires no sooner than
    /// [`HOLD_S`] from `now`.
    pub fn hold(&mut self, id: u64, now: Epoch) {
        if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
            t.created = t.created.max(now - t.ttl + HOLD_S);
        }
    }

    /// Dismisses a toast.
    pub fn dismiss(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    /// Visible toasts, oldest first.
    pub fn toasts(&self) -> &[Toast] {
        &self.toasts
    }

    /// The log, oldest first.
    pub fn log_entries(&self) -> &VecDeque<LogEntry> {
        &self.log
    }

    /// Warnings and errors still in the log that have not been looked at.
    pub fn unread(&self) -> (usize, usize) {
        let mut warnings = 0;
        let mut errors = 0;
        for line in &self.log {
            if !line.unread {
                continue;
            }
            match line.level {
                LogLevel::Warn => warnings += 1,
                LogLevel::Error => errors += 1,
                LogLevel::Debug | LogLevel::Info => {}
            }
        }
        (warnings, errors)
    }

    /// The log was looked at: clears the unread counts.
    pub fn mark_read(&mut self) {
        for line in &mut self.log {
            line.unread = false;
        }
    }

    /// Clears the log.
    pub fn clear_log(&mut self) {
        self.log.clear();
        self.log_version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_expire_merge_and_cap() {
        let mut n = Notifications::default();
        n.toast(LogLevel::Info, "a", 0.0);
        n.toast(LogLevel::Error, "b", 1.0);
        n.toast(LogLevel::Info, "a", 2.0); // merged, refreshed
        assert_eq!(n.toasts().len(), 2);
        assert_eq!(n.log_entries().len(), 3);
        n.expire(5.0);
        assert_eq!(n.toasts().len(), 2); // "a" refreshed at 2.0 lives until 6.0
        n.expire(6.5);
        assert_eq!(n.toasts().len(), 1);
        assert_eq!(n.toasts()[0].text, "b");
        assert!((n.toasts()[0].remaining(5.0) - 0.5).abs() < 1e-6);
        n.dismiss(n.toasts()[0].id);
        assert!(n.toasts().is_empty());
        for i in 0..10 {
            n.toast(LogLevel::Info, format!("t{i}"), 10.0);
        }
        assert_eq!(n.toasts().len(), MAX_TOASTS);
        assert_eq!(MAX_TOASTS, 3);
        assert_eq!(n.toasts()[0].text, "t7");
    }

    #[test]
    fn hovered_toasts_are_held() {
        let mut n = Notifications::default();
        n.toast(LogLevel::Info, "a", 0.0); // ttl 4 s
        let id = n.toasts()[0].id;
        n.hold(id, 3.9);
        n.expire(4.5);
        assert_eq!(n.toasts().len(), 1, "held past its ttl");
        n.expire(3.9 + HOLD_S + 0.01);
        assert!(n.toasts().is_empty());
        n.toast(LogLevel::Info, "b", 0.0);
        let id = n.toasts()[0].id;
        n.hold(id, 0.5); // early: no change
        assert_eq!(n.toasts()[0].created, 0.0);
    }

    #[test]
    fn unread_warnings_and_errors() {
        let mut n = Notifications::default();
        n.log(LogLevel::Info, "i", 0.0);
        n.log(LogLevel::Debug, "d", 0.0);
        assert_eq!(n.unread(), (0, 0), "info and debug never count");
        n.log(LogLevel::Warn, "w", 0.0);
        n.toast(LogLevel::Error, "e", 0.0);
        assert_eq!(n.unread(), (1, 1));
        n.mark_read();
        assert_eq!(n.unread(), (0, 0));
        // A badge must not outlive the lines: warnings rotated out of the ring are gone.
        for i in 0..50 {
            n.log(LogLevel::Warn, format!("w{i}"), 0.0);
        }
        assert_eq!(n.unread().0, 50);
        for i in 0..LOG_CAPACITY {
            n.log(LogLevel::Info, format!("i{i}"), 0.0);
        }
        assert_eq!(n.unread(), (0, 0));
        n.log(LogLevel::Info, "still info", 0.0);
        assert_eq!(n.unread(), (0, 0));
        n.clear_log();
        assert_eq!(n.unread(), (0, 0));
    }

    #[test]
    fn log_is_a_ring_buffer() {
        let mut n = Notifications::default();
        for i in 0..LOG_CAPACITY + 10 {
            n.log(LogLevel::Debug, format!("{i}"), 0.0);
        }
        assert_eq!(n.log_entries().len(), LOG_CAPACITY);
        assert_eq!(n.log_entries().front().unwrap().text, "10");
        let v = n.log_version;
        n.clear_log();
        assert!(n.log_entries().is_empty());
        assert!(n.log_version > v);
    }
}
