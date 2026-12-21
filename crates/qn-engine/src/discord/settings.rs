//! The `discord` settings: up to [`MAX_WEBHOOKS`] webhooks, how later
//! reports reach them, and the report image's theme.
//!
//! A webhook URL carries its token, a secret: it is never written into a
//! log, a problem, a message or an event except masked by
//! [`mask_webhook_url`] (`…/webhooks/{id}/****`). The settings view sent to
//! the windows does carry it, because the user edits it there.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The most webhooks the settings hold.
pub const MAX_WEBHOOKS: usize = 5;
/// A new webhook's `min_magnitude`.
pub const DEFAULT_MIN_MAGNITUDE: f64 = 3.0;
/// `webhooks[].min_magnitude` range (the monitor threshold's).
pub const DISCORD_MAGNITUDE_RANGE: (f64, f64) = (-5.0, 10.0);
/// Longest `webhooks[].label`, in characters.
pub const MAX_LABEL_CHARS: usize = 100;

/// The hosts a webhook URL may name: Discord's, the legacy domain, and the
/// public test builds of both.
const HOSTS: &[&str] = &[
    "discord.com",
    "ptb.discord.com",
    "canary.discord.com",
    "discordapp.com",
    "ptb.discordapp.com",
    "canary.discordapp.com",
];

/// What [`validate_webhook_url`] refuses with. It never repeats the URL.
pub const URL_RULE: &str = "must be a Discord webhook URL, https://discord.com/api/webhooks/{id}/{token} \
     (discordapp.com and the ptb. and canary. hosts too)";

/// One webhook.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhookConfig {
    /// The user's name for it; may be empty.
    pub label: String,
    /// `https://discord.com/api/webhooks/{id}/{token}` ([`validate_webhook_url`]).
    pub url: String,
    pub enabled: bool,
    /// An automatic event is posted here once its headline magnitude reaches this.
    pub min_magnitude: f64,
}

impl Default for WebhookConfig {
    fn default() -> Self {
        WebhookConfig {
            label: String::new(),
            url: String::new(),
            enabled: true,
            min_magnitude: DEFAULT_MIN_MAGNITUDE,
        }
    }
}

/// The URL masked: a `Debug` print never shows the token.
impl fmt::Debug for WebhookConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookConfig")
            .field("label", &self.label)
            .field("url", &mask_webhook_url(&self.url))
            .field("enabled", &self.enabled)
            .field("min_magnitude", &self.min_magnitude)
            .finish()
    }
}

impl WebhookConfig {
    /// The webhook's id (the URL's `{id}`), which names it in memory and in
    /// the message ledger; `None` for an invalid URL.
    pub fn key(&self) -> Option<String> {
        webhook_key(&self.url)
    }

    /// The label, else the masked URL: how problems name the webhook.
    pub fn name(&self) -> String {
        let label = self.label.trim();
        let masked = mask_webhook_url(&self.url);
        if label.is_empty() {
            masked
        } else {
            format!("\"{label}\" ({masked})")
        }
    }
}

/// How the later reports of an event reach a webhook.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateMode {
    /// Each report is a new message (updates at most one per 30 s).
    #[default]
    New,
    /// One message per event, edited for each later report (at most once per 10 s).
    Edit,
}

impl UpdateMode {
    /// The shortest time between two posts of one event's updates, s.
    pub fn throttle_s(self) -> f64 {
        match self {
            UpdateMode::New => 30.0,
            UpdateMode::Edit => 10.0,
        }
    }
}

/// The report image's look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageTheme {
    #[default]
    Dark,
    Light,
}

impl ImageTheme {
    pub fn report_theme(self) -> qn_report::Theme {
        match self {
            ImageTheme::Dark => qn_report::Theme::Dark,
            ImageTheme::Light => qn_report::Theme::Light,
        }
    }
}

/// The `discord` settings section.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordSettings {
    pub webhooks: Vec<WebhookConfig>,
    pub update_mode: UpdateMode,
    pub image_theme: ImageTheme,
}

/// One broken rule of [`DiscordSettings::issues`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsIssue {
    /// Where, e.g. `webhooks[2].url`.
    pub path: String,
    /// Why; never the URL itself.
    pub message: String,
    /// The same webhook is listed twice.
    pub duplicate: bool,
}

impl DiscordSettings {
    /// Every broken rule: at most [`MAX_WEBHOOKS`] webhooks, each with a
    /// valid URL ([`validate_webhook_url`]), a label of at most
    /// [`MAX_LABEL_CHARS`] characters and a `min_magnitude` within
    /// [`DISCORD_MAGNITUDE_RANGE`]; no webhook twice. Leading and trailing
    /// spaces do not count ([`Self::normalize`] removes them).
    pub fn issues(&self) -> Vec<SettingsIssue> {
        let issue = |path: String, message: String| SettingsIssue {
            path,
            message,
            duplicate: false,
        };
        let mut out = Vec::new();
        if self.webhooks.len() > MAX_WEBHOOKS {
            out.push(issue(
                "webhooks".into(),
                format!(
                    "at most {MAX_WEBHOOKS} webhooks, got {}",
                    self.webhooks.len()
                ),
            ));
        }
        let mut seen: Vec<String> = Vec::new();
        for (i, hook) in self.webhooks.iter().enumerate() {
            let at = |field: &str| format!("webhooks[{i}].{field}");
            match validate_webhook_url(hook.url.trim()) {
                Ok(()) => {
                    let key = webhook_key(hook.url.trim()).unwrap_or_default();
                    if seen.contains(&key) {
                        out.push(SettingsIssue {
                            path: at("url"),
                            message: format!(
                                "webhook {} is listed twice",
                                mask_webhook_url(hook.url.trim())
                            ),
                            duplicate: true,
                        });
                    } else {
                        seen.push(key);
                    }
                }
                Err(message) => out.push(issue(at("url"), message)),
            }
            let label = hook.label.trim().chars().count();
            if label > MAX_LABEL_CHARS {
                out.push(issue(
                    at("label"),
                    format!("must be at most {MAX_LABEL_CHARS} characters, got {label}"),
                ));
            }
            let (lo, hi) = DISCORD_MAGNITUDE_RANGE;
            let m = hook.min_magnitude;
            if !(m.is_finite() && (lo..=hi).contains(&m)) {
                out.push(issue(
                    at("min_magnitude"),
                    format!("must be between {lo} and {hi}, got {m}"),
                ));
            }
        }
        out
    }

    /// Labels and URLs trimmed. Idempotent.
    pub fn normalize(&mut self) {
        for hook in &mut self.webhooks {
            hook.label = hook.label.trim().to_owned();
            hook.url = hook.url.trim().to_owned();
        }
    }

    /// The webhook whose id is `key`.
    pub fn webhook(&self, key: &str) -> Option<&WebhookConfig> {
        self.webhooks
            .iter()
            .find(|h| h.key().as_deref() == Some(key))
    }
}

/// The parts of a valid webhook URL.
struct WebhookUrl<'a> {
    id: &'a str,
    token: &'a str,
}

fn parse_webhook_url(url: &str) -> Option<WebhookUrl<'_>> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if !HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        return None;
    }
    let (id, token) = path.strip_prefix("api/webhooks/")?.split_once('/')?;
    let id_ok = (1..=25).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
    let token_ok = (1..=200).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    (id_ok && token_ok).then_some(WebhookUrl { id, token })
}

/// `Ok` for `https://{host}/api/webhooks/{id}/{token}`, `host` one of
/// discord.com, discordapp.com and their `ptb.` and `canary.` hosts, `id`
/// digits and `token` letters, digits, `-` and `_`. Nothing else: no other
/// scheme, host, port, path, query or fragment. The error never repeats
/// the URL.
pub fn validate_webhook_url(url: &str) -> Result<(), String> {
    match parse_webhook_url(url) {
        Some(_) => Ok(()),
        None => Err(URL_RULE.to_owned()),
    }
}

/// The URL as problems and logs may show it: `…/webhooks/{id}/****`, or
/// `…/webhooks/****` when it is not a webhook URL.
pub fn mask_webhook_url(url: &str) -> String {
    match parse_webhook_url(url.trim()) {
        Some(parts) => format!("…/webhooks/{}/****", parts.id),
        None => "…/webhooks/****".to_owned(),
    }
}

/// The webhook's id, `None` for an invalid URL.
pub fn webhook_key(url: &str) -> Option<String> {
    parse_webhook_url(url.trim()).map(|parts| parts.id.to_owned())
}

/// The URL's token, `None` for an invalid URL: what [`scrub`] removes.
pub(crate) fn webhook_token(url: &str) -> Option<&str> {
    parse_webhook_url(url.trim()).map(|parts| parts.token)
}

/// `text` with the token of `url` (if any) replaced by `****`, for text
/// that may quote a URL (a transport error).
pub(crate) fn scrub(text: &str, url: &str) -> String {
    match webhook_token(url) {
        Some(token) if !token.is_empty() => text.replace(token, "****"),
        _ => text.to_owned(),
    }
}

/// Where a test message goes: a stored webhook (by its index in
/// `webhooks`) or a URL the user typed and has not saved.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscordTarget {
    Index(usize),
    Url(String),
}

/// The URL masked.
impl fmt::Debug for DiscordTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiscordTarget::Index(i) => f.debug_tuple("Index").field(i).finish(),
            DiscordTarget::Url(url) => f.debug_tuple("Url").field(&mask_webhook_url(url)).finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "s3cr3t-TOKEN_value";

    fn url(host: &str) -> String {
        format!("https://{host}/api/webhooks/123456789012345678/{TOKEN}")
    }

    #[test]
    fn every_discord_host_is_accepted() {
        for host in HOSTS {
            assert_eq!(validate_webhook_url(&url(host)), Ok(()), "{host}");
        }
        assert_eq!(validate_webhook_url(&url("Discord.com")), Ok(()));
    }

    #[test]
    fn anything_else_is_refused_without_repeating_the_url() {
        let bad = [
            String::new(),
            format!("http://discord.com/api/webhooks/1/{TOKEN}"),
            format!("https://discord.com.evil.example/api/webhooks/1/{TOKEN}"),
            format!("https://evil.example/api/webhooks/1/{TOKEN}"),
            format!("https://discord.com:443/api/webhooks/1/{TOKEN}"),
            format!("https://user@discord.com/api/webhooks/1/{TOKEN}"),
            format!("https://discord.com/api/v10/webhooks/1/{TOKEN}"),
            format!("https://discord.com/api/webhooks/1/{TOKEN}/"),
            format!("https://discord.com/api/webhooks/1/{TOKEN}?wait=true"),
            format!("https://discord.com/api/webhooks/1/{TOKEN}#x"),
            format!("https://discord.com/api/webhooks/abc/{TOKEN}"),
            format!("https://discord.com/api/webhooks/1/{TOKEN}/slack"),
            "https://discord.com/api/webhooks/1/".into(),
            "https://discord.com/api/webhooks/1".into(),
            format!(" https://discord.com/api/webhooks/1/{TOKEN}"),
            format!("https://discord.com/api/webhooks/1/{TOKEN} x"),
        ];
        for url in &bad {
            let err = validate_webhook_url(url).expect_err(url);
            assert!(!err.contains(TOKEN), "{err}");
            assert_eq!(err, URL_RULE);
        }
    }

    #[test]
    fn masks_never_show_the_token() {
        assert_eq!(
            mask_webhook_url(&url("discord.com")),
            "…/webhooks/123456789012345678/****"
        );
        assert_eq!(
            mask_webhook_url(&format!("  {}  ", url("canary.discord.com"))),
            "…/webhooks/123456789012345678/****"
        );
        assert_eq!(
            mask_webhook_url(&format!("https://x.example/{TOKEN}")),
            "…/webhooks/****"
        );
        assert_eq!(
            webhook_key(&url("ptb.discordapp.com")).as_deref(),
            Some("123456789012345678")
        );
        assert_eq!(webhook_key("nope"), None);
        let hook = WebhookConfig {
            label: "主頻道".into(),
            url: url("discord.com"),
            ..WebhookConfig::default()
        };
        let printed = format!("{hook:?} {:?}", DiscordTarget::Url(url("discord.com")));
        assert!(!printed.contains(TOKEN), "{printed}");
        assert!(printed.contains("…/webhooks/123456789012345678/****"));
        assert_eq!(
            hook.name(),
            "\"主頻道\" (…/webhooks/123456789012345678/****)"
        );
        assert_eq!(
            scrub(&format!("io error for {}", url("discord.com")), &hook.url),
            "io error for https://discord.com/api/webhooks/123456789012345678/****"
        );
    }

    #[test]
    fn defaults_and_wire_names() {
        let s = DiscordSettings::default();
        assert!(s.webhooks.is_empty());
        let v = serde_json::to_value(&s).expect("json");
        assert_eq!(
            v,
            serde_json::json!({"webhooks": [], "update_mode": "new", "image_theme": "dark"})
        );
        let hook: WebhookConfig =
            serde_json::from_value(serde_json::json!({"url": url("discord.com")})).expect("hook");
        assert!(hook.enabled);
        assert_eq!(hook.min_magnitude, DEFAULT_MIN_MAGNITUDE);
        assert_eq!(hook.label, "");
        let edit: UpdateMode = serde_json::from_value(serde_json::json!("edit")).expect("mode");
        assert_eq!(edit, UpdateMode::Edit);
        assert_eq!(UpdateMode::New.throttle_s(), 30.0);
        assert_eq!(UpdateMode::Edit.throttle_s(), 10.0);
        let light: ImageTheme = serde_json::from_value(serde_json::json!("light")).expect("theme");
        assert_eq!(light.report_theme(), qn_report::Theme::Light);
        let target: DiscordTarget =
            serde_json::from_value(serde_json::json!({"index": 2})).expect("target");
        assert_eq!(target, DiscordTarget::Index(2));
    }

    #[test]
    fn issues_name_each_broken_rule() {
        let good = WebhookConfig {
            url: url("discord.com"),
            ..WebhookConfig::default()
        };
        let ok = DiscordSettings {
            webhooks: vec![good.clone()],
            ..DiscordSettings::default()
        };
        assert!(ok.issues().is_empty());

        let six = DiscordSettings {
            webhooks: (0..6)
                .map(|i| WebhookConfig {
                    url: format!("https://discord.com/api/webhooks/{i}/{TOKEN}"),
                    ..WebhookConfig::default()
                })
                .collect(),
            ..DiscordSettings::default()
        };
        let issues = six.issues();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "webhooks");

        let bad = DiscordSettings {
            webhooks: vec![
                good.clone(),
                WebhookConfig {
                    label: "x".repeat(MAX_LABEL_CHARS + 1),
                    url: format!("https://example.com/{TOKEN}"),
                    enabled: true,
                    min_magnitude: f64::NAN,
                },
                WebhookConfig {
                    min_magnitude: 10.5,
                    ..good.clone()
                },
            ],
            ..DiscordSettings::default()
        };
        let issues = bad.issues();
        let paths: Vec<&str> = issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "webhooks[1].url",
                "webhooks[1].label",
                "webhooks[1].min_magnitude",
                "webhooks[2].url",
                "webhooks[2].min_magnitude",
            ]
        );
        assert!(issues[3].duplicate);
        for issue in &issues {
            assert!(!issue.message.contains(TOKEN), "{issue:?}");
        }
    }

    #[test]
    fn normalize_trims() {
        let mut s = DiscordSettings {
            webhooks: vec![WebhookConfig {
                label: "  主頻道 ".into(),
                url: format!(" {} ", url("discord.com")),
                ..WebhookConfig::default()
            }],
            ..DiscordSettings::default()
        };
        s.normalize();
        assert_eq!(s.webhooks[0].label, "主頻道");
        assert_eq!(s.webhooks[0].url, url("discord.com"));
        assert!(s.issues().is_empty());
        let again = s.clone();
        s.normalize();
        assert_eq!(s, again);
        assert_eq!(
            s.webhook("123456789012345678").map(|h| h.label.as_str()),
            Some("主頻道")
        );
    }
}
