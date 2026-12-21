//! Discord notifications: the live monitor's reports for automatic events,
//! posted to the user's webhooks as an embed and the report image.
//!
//! - [`settings`]: the `discord` settings section and the webhook URL rules
//!   (a URL's token is a secret: shown masked everywhere but the settings
//!   view).
//! - `router`: which webhooks a report goes to (the magnitude threshold).
//! - `embed`: what a report says.
//! - `courier`, `http`, `worker`: delivery on a thread of its own, with the
//!   throttling, the edits of a withdrawal and the error rules.
//! - `ledger`: the posted messages, kept beside the automatic events so a
//!   restart can still edit or withdraw them.
//!
//! The engine's actor feeds it from `service::discord_glue`.

pub(crate) mod courier;
pub(crate) mod embed;
pub(crate) mod http;
pub(crate) mod ledger;
#[cfg(test)]
pub(crate) mod mock;
pub(crate) mod router;
pub mod settings;
pub(crate) mod worker;

pub use settings::{
    DEFAULT_MIN_MAGNITUDE, DISCORD_MAGNITUDE_RANGE, DiscordSettings, DiscordTarget, ImageTheme,
    MAX_LABEL_CHARS, MAX_WEBHOOKS, SettingsIssue, UpdateMode, WebhookConfig, mask_webhook_url,
    validate_webhook_url, webhook_key,
};

/// The settings section's name.
pub const DISCORD_SECTION: &str = "discord";

/// The app's version as the report image and the embed's footer show it:
/// the pre-release label (`26w50a`), else the version.
pub(crate) fn display_version() -> String {
    let version = crate::version();
    version
        .split_once('-')
        .map_or_else(|| version.to_owned(), |(_, pre)| pre.to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_display_version_is_the_pre_release_label() {
        let shown = super::display_version();
        assert!(!shown.is_empty());
        assert!(crate::version().ends_with(&shown));
        assert!(!shown.contains('-'));
    }
}
