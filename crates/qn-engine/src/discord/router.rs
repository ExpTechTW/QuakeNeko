//! Which webhooks a report goes to.
//!
//! An event qualifies for a webhook once its headline magnitude reaches the
//! webhook's `min_magnitude`: the reports before are skipped, the first
//! that reaches it goes out (with its own number), and from then on every
//! report of the event goes there, whatever its magnitude. A withdrawn
//! event that never went to a webhook is not sent there.

use std::collections::HashSet;

use qn_pipeline::realtime::ReportKind;

use super::settings::{DiscordSettings, UpdateMode};

/// One webhook a report goes to, as the settings named it when it was
/// routed.
#[derive(Clone, PartialEq)]
pub(crate) struct Target {
    /// The webhook's id ([`super::webhook_key`]).
    pub key: String,
    pub url: String,
    /// How problems name it ([`super::WebhookConfig::name`]).
    pub name: String,
    pub mode: UpdateMode,
}

/// The URL masked.
impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("key", &self.key)
            .field("name", &self.name)
            .field("mode", &self.mode)
            .finish()
    }
}

/// The events each webhook has had: `(webhook id, event id)`.
#[derive(Debug, Default)]
pub(crate) struct Router {
    posted: HashSet<(String, String)>,
}

impl Router {
    /// Starts from the pairs already posted (the message ledger).
    pub(crate) fn seed(&mut self, pairs: impl IntoIterator<Item = (String, String)>) {
        self.posted.extend(pairs);
    }

    /// Whether `event` went to the webhook `key`.
    #[cfg(test)]
    pub(crate) fn posted(&self, key: &str, event: &str) -> bool {
        self.posted.contains(&(key.to_owned(), event.to_owned()))
    }

    /// The enabled webhooks of `settings` that report `kind` of `event`
    /// goes to, given its headline magnitude; each becomes one that had the
    /// event.
    pub(crate) fn route(
        &mut self,
        settings: &DiscordSettings,
        event: &str,
        kind: ReportKind,
        headline: Option<f64>,
    ) -> Vec<Target> {
        let mut out = Vec::new();
        for hook in settings.webhooks.iter().filter(|h| h.enabled) {
            let Some(key) = hook.key() else {
                continue;
            };
            let pair = (key.clone(), event.to_owned());
            let had = self.posted.contains(&pair);
            let reaches = kind != ReportKind::Withdrawn
                && headline.is_some_and(|m| m.is_finite() && m >= hook.min_magnitude);
            if !(had || reaches) {
                continue;
            }
            self.posted.insert(pair);
            out.push(Target {
                key,
                url: hook.url.clone(),
                name: hook.name(),
                mode: settings.update_mode,
            });
        }
        out
    }

    /// Forgets the events `keep` says no to.
    pub(crate) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.posted.retain(|(_, event)| keep(event));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::settings::WebhookConfig;

    fn settings(thresholds: &[(f64, bool)]) -> DiscordSettings {
        DiscordSettings {
            webhooks: thresholds
                .iter()
                .enumerate()
                .map(|(i, &(min, enabled))| WebhookConfig {
                    label: format!("hook {i}"),
                    url: format!("https://discord.com/api/webhooks/{}/tok{i}", 100 + i),
                    enabled,
                    min_magnitude: min,
                })
                .collect(),
            ..DiscordSettings::default()
        }
    }

    fn keys(targets: &[Target]) -> Vec<&str> {
        targets.iter().map(|t| t.key.as_str()).collect()
    }

    #[test]
    fn below_the_threshold_nothing_goes() {
        let s = settings(&[(4.0, true)]);
        let mut r = Router::default();
        assert!(r.route(&s, "e1", ReportKind::Initial, Some(3.9)).is_empty());
        assert!(r.route(&s, "e1", ReportKind::Update, None).is_empty());
        assert!(r.route(&s, "e1", ReportKind::Final, Some(3.2)).is_empty());
        assert!(!r.posted("100", "e1"));
    }

    #[test]
    fn crossing_goes_out_and_later_reports_follow_even_after_a_drop() {
        let s = settings(&[(4.0, true)]);
        let mut r = Router::default();
        assert!(r.route(&s, "e1", ReportKind::Initial, Some(3.1)).is_empty());
        assert!(r.route(&s, "e1", ReportKind::Update, Some(3.6)).is_empty());
        // Report 3 reaches it.
        assert_eq!(
            keys(&r.route(&s, "e1", ReportKind::Update, Some(4.0))),
            ["100"]
        );
        assert!(r.posted("100", "e1"));
        // A drop below, no magnitude, then the end: all still go.
        assert_eq!(
            keys(&r.route(&s, "e1", ReportKind::Update, Some(3.0))),
            ["100"]
        );
        assert_eq!(keys(&r.route(&s, "e1", ReportKind::Update, None)), ["100"]);
        assert_eq!(
            keys(&r.route(&s, "e1", ReportKind::Withdrawn, Some(2.0))),
            ["100"]
        );
    }

    #[test]
    fn a_withdrawn_event_never_posted_is_ignored() {
        let s = settings(&[(3.0, true)]);
        let mut r = Router::default();
        assert!(
            r.route(&s, "e1", ReportKind::Withdrawn, Some(5.0))
                .is_empty()
        );
        assert!(!r.posted("100", "e1"));
    }

    #[test]
    fn each_webhook_has_its_own_threshold_and_disabled_ones_get_nothing() {
        let s = settings(&[(3.0, true), (5.0, true), (1.0, false)]);
        let mut r = Router::default();
        assert_eq!(
            keys(&r.route(&s, "e1", ReportKind::Initial, Some(4.2))),
            ["100"]
        );
        assert_eq!(
            keys(&r.route(&s, "e1", ReportKind::Update, Some(5.1))),
            ["100", "101"]
        );
        assert_eq!(
            keys(&r.route(&s, "e1", ReportKind::Final, Some(4.0))),
            ["100", "101"]
        );
        let t = &r.route(&s, "e1", ReportKind::Final, Some(4.0))[0];
        assert_eq!(t.name, "\"hook 0\" (…/webhooks/100/****)");
        assert!(!format!("{t:?}").contains("tok0"));
    }

    #[test]
    fn seeded_and_retained_pairs() {
        let s = settings(&[(9.0, true)]);
        let mut r = Router::default();
        r.seed([("100".to_owned(), "old".to_owned())]);
        assert_eq!(
            keys(&r.route(&s, "old", ReportKind::Withdrawn, None)),
            ["100"]
        );
        r.retain(|event| event != "old");
        assert!(!r.posted("100", "old"));
    }
}
