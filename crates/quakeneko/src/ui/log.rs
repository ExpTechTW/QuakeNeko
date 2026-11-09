//! The log console: level filter, search, autoscroll, copy and clear.

use egui::{Color32, RichText};

use crate::app::Core;
use crate::backend::LogLevel;
use crate::i18n::tr;
use crate::state::notify::LogEntry;
use crate::theme::status;

/// Log console UI state.
#[derive(Clone, Debug)]
pub struct LogUi {
    /// Minimum level shown.
    pub level: LogLevel,
    /// Search text.
    pub search: String,
    /// Stick to the newest line.
    pub autoscroll: bool,
}

impl Default for LogUi {
    fn default() -> Self {
        Self {
            level: LogLevel::Info,
            search: String::new(),
            autoscroll: true,
        }
    }
}

/// Whether a log line passes the filters.
pub fn visible(e: &LogEntry, level: LogLevel, search: &str) -> bool {
    e.level >= level
        && (search.is_empty() || e.text.to_lowercase().contains(&search.to_lowercase()))
}

fn level_color(l: LogLevel, weak: Color32) -> Color32 {
    match l {
        LogLevel::Debug => weak,
        LogLevel::Info => status::OK,
        LogLevel::Warn => status::WARN,
        LogLevel::Error => status::ERROR,
    }
}

/// Draws the panel.
pub fn show(ui: &mut egui::Ui, core: &mut Core) {
    let tz = core.config.general.time_zone;
    let lines: Vec<&LogEntry> = core
        .state
        .notify
        .log_entries()
        .iter()
        .filter(|e| visible(e, core.ui.log.level, &core.ui.log.search))
        .collect();
    let mut copy = None;
    let mut clear = false;
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("log-level")
            .selected_text(tr(core.ui.log.level.i18n_key()))
            .width(80.0)
            .show_ui(ui, |ui| {
                for l in LogLevel::ALL {
                    ui.selectable_value(&mut core.ui.log.level, l, tr(l.i18n_key()));
                }
            })
            .response
            .on_hover_text(tr("tip.log_level"));
        ui.add(
            egui::TextEdit::singleline(&mut core.ui.log.search)
                .hint_text(tr("log.search"))
                .desired_width(160.0),
        );
        ui.checkbox(&mut core.ui.log.autoscroll, tr("log.autoscroll"))
            .on_hover_text(tr("tip.autoscroll"));
        if ui
            .button(tr("log.copy"))
            .on_hover_text(tr("tip.log_copy"))
            .clicked()
        {
            copy = Some(
                lines
                    .iter()
                    .map(|e| {
                        format!(
                            "{} {:?} {}",
                            tz.format(e.time, "%Y-%m-%d %H:%M:%S%.3f"),
                            e.level,
                            e.text
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        if ui
            .button(tr("log.clear"))
            .on_hover_text(tr("tip.log_clear"))
            .clicked()
        {
            clear = true;
        }
    });
    let weak = ui.visuals().weak_text_color();
    let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(core.ui.log.autoscroll)
        .show_rows(ui, row_h, lines.len(), |ui, range| {
            for e in &lines[range] {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tz.format(e.time, "%H:%M:%S"))
                            .monospace()
                            .color(weak),
                    );
                    ui.label(
                        RichText::new(format!("{:<5}", format!("{:?}", e.level).to_uppercase()))
                            .monospace()
                            .color(level_color(e.level, weak)),
                    );
                    ui.label(RichText::new(&e.text).monospace());
                });
            }
        });
    if let Some(text) = copy {
        ui.ctx().copy_text(text);
    }
    if clear {
        core.state.notify.clear_log();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters() {
        let e = LogEntry {
            time: 0.0,
            level: LogLevel::Warn,
            text: "Connection LOST".into(),
            unread: true,
        };
        assert!(visible(&e, LogLevel::Info, ""));
        assert!(visible(&e, LogLevel::Warn, "lost"));
        assert!(!visible(&e, LogLevel::Error, ""));
        assert!(!visible(&e, LogLevel::Debug, "found"));
    }
}
