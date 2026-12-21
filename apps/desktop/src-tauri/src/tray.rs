//! The tray menu's labels, in the app's language (`general.locale`,
//! docs/SETTINGS_FORMAT.md 4.1). The menu follows each change of it, from
//! any window, an import or another process on the same store.

use std::sync::{Arc, Weak};
use std::thread;

use qn_engine::SharedState;
use qn_engine::config::Locale;

/// The section the labels follow.
const GENERAL: &str = "general";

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

/// The stored `general.locale`; the default when the store cannot be read.
pub(crate) fn stored_locale(shared: &SharedState) -> Locale {
    match shared.config.general() {
        Ok(general) => general.locale,
        Err(err) => {
            log::warn!("tray: cannot read the language: {err}");
            Locale::default()
        }
    }
}

/// Call `apply` with the labels of each new `general.locale` from now on,
/// the menu showing `current`'s now. A change made before this call, after
/// `current` was read, is applied at once. The `qn-tray` thread holds
/// `shared` weakly and ends with the store.
pub(crate) fn follow_locale<F>(shared: &Arc<SharedState>, current: Locale, apply: F)
where
    F: Fn(TrayLabels) + Send + 'static,
{
    // Subscribed before the first read in the thread, so no change falls
    // between.
    let changes = shared.config.subscribe();
    let weak: Weak<SharedState> = Arc::downgrade(shared);
    let spawned = thread::Builder::new()
        .name("qn-tray".into())
        .spawn(move || {
            let mut shown = current;
            let mut general = true;
            loop {
                if general {
                    let Some(shared) = weak.upgrade() else {
                        break;
                    };
                    let locale = stored_locale(&shared);
                    if locale != shown {
                        shown = locale;
                        apply(tray_labels(locale));
                    }
                }
                let Ok(change) = changes.recv() else {
                    break;
                };
                general = change.sections.iter().any(|s| s == GENERAL);
                // One read for a burst of commits.
                while let Ok(more) = changes.try_recv() {
                    general |= more.sections.iter().any(|s| s == GENERAL);
                }
            }
        });
    if let Err(err) = spawned {
        log::warn!("tray: cannot follow the language: {err}");
    }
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
                section: GENERAL.into(),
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
        let current = stored_locale(&shared);
        assert_eq!(current, Locale::ZhTw);
        let (tx, rx) = mpsc::channel();
        follow_locale(&shared, current, move |labels| {
            let _ = tx.send(labels);
        });

        set_general(&shared, json!({ "locale": "en" }));
        let got = rx.recv_timeout(Duration::from_secs(5)).expect("labels");
        assert_eq!(got, tray_labels(Locale::En));

        set_general(&shared, json!({ "theme": "light" }));
        set_general(&shared, json!({ "locale": "ja" }));
        let got = rx.recv_timeout(Duration::from_secs(5)).expect("labels");
        assert_eq!(got, tray_labels(Locale::Ja), "the theme alone sent none");
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }
}
