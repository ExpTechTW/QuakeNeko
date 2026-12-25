//! The tray menu's labels, in the app's language (`general.locale`,
//! docs/SETTINGS_FORMAT.md 4.1). The menu follows each change of it, from
//! any window, an import or another process on the same store.

use std::cell::Cell;
use std::sync::Arc;

use qn_engine::SharedState;
use qn_engine::config::Locale;

use crate::window::follow_general;

/// The tray menu's item labels in one language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TrayLabels {
    pub(crate) show: &'static str,
    pub(crate) restart: &'static str,
    pub(crate) quit: &'static str,
}

/// The labels for `locale`.
pub(crate) fn tray_labels(locale: Locale) -> TrayLabels {
    match locale {
        Locale::ZhTw => TrayLabels {
            show: "顯示視窗",
            restart: "重新啟動",
            quit: "結束程式",
        },
        Locale::ZhCn => TrayLabels {
            show: "显示窗口",
            restart: "重新启动",
            quit: "退出程序",
        },
        Locale::En => TrayLabels {
            show: "Show Window",
            restart: "Restart",
            quit: "Quit",
        },
        Locale::Ja => TrayLabels {
            show: "ウィンドウを表示",
            restart: "再起動",
            quit: "終了",
        },
        Locale::Ko => TrayLabels {
            show: "창 표시",
            restart: "다시 시작",
            quit: "종료",
        },
    }
}

/// Calls `apply` with the labels of the stored `general.locale` now, unless
/// it is the default one, which the menu is made with, and of each new one
/// from then on.
pub(crate) fn follow_locale(
    shared: &Arc<SharedState>,
    apply: impl Fn(TrayLabels) + Send + 'static,
) {
    let shown = Cell::new(Locale::default());
    follow_general("tray", "the language", shared, move |general| {
        if shown.replace(general.locale) != general.locale {
            apply(tray_labels(general.locale));
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use qn_engine::{ClockSpec, ConfigCommand};
    use serde_json::json;

    use super::*;

    #[test]
    fn labels_follow_the_locale() {
        assert_eq!(
            tray_labels(Locale::ZhTw),
            TrayLabels {
                show: "顯示視窗",
                restart: "重新啟動",
                quit: "結束程式",
            }
        );
        assert_eq!(tray_labels(Locale::ZhCn).show, "显示窗口");
        assert_eq!(tray_labels(Locale::ZhCn).quit, "退出程序");
        assert_eq!(
            tray_labels(Locale::En),
            TrayLabels {
                show: "Show Window",
                restart: "Restart",
                quit: "Quit",
            }
        );
        assert_eq!(tray_labels(Locale::Ja).restart, "再起動");
        assert_eq!(tray_labels(Locale::Ko).restart, "다시 시작");
        // The default language is the default menu.
        assert_eq!(tray_labels(Locale::default()), tray_labels(Locale::ZhTw));
    }

    fn set_general(shared: &SharedState, patch: serde_json::Value) {
        shared
            .config
            .apply(ConfigCommand::Set {
                section: "general".into(),
                patch: patch.as_object().cloned().expect("object"),
                base_revision: None,
            })
            .expect("set general");
    }

    /// A change of `general.locale` gives the new labels once; another
    /// change of `general`, or of another section, gives none.
    #[test]
    fn follow_locale_sends_the_labels_of_each_new_language() {
        let shared = SharedState::in_memory(ClockSpec::System).expect("shared");
        let (tx, rx) = mpsc::channel();
        let follow = |tx: mpsc::Sender<TrayLabels>| {
            follow_locale(&shared, move |labels| {
                let _ = tx.send(labels);
            });
        };
        follow(tx);
        assert!(rx.try_recv().is_err(), "the menu starts in this language");

        set_general(&shared, json!({ "locale": "en" }));
        let got = rx.recv_timeout(Duration::from_secs(5)).expect("labels");
        assert_eq!(got, tray_labels(Locale::En));

        set_general(&shared, json!({ "theme": "light" }));
        set_general(&shared, json!({ "locale": "ja" }));
        let got = rx.recv_timeout(Duration::from_secs(5)).expect("labels");
        assert_eq!(got, tray_labels(Locale::Ja), "the theme alone sent none");
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        // The next launch starts in the stored language.
        let (tx, rx) = mpsc::channel();
        follow(tx);
        assert_eq!(rx.try_recv(), Ok(tray_labels(Locale::Ja)));
    }
}
