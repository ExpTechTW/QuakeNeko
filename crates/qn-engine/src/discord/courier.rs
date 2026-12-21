//! Delivery: when each routed report goes out, as what, and what Discord's
//! answer changes. One courier runs on the Discord worker thread and sends
//! one request at a time, so the reports of an event keep their order and a
//! withdrawal never overtakes the report it withdraws.
//!
//! - `new` mode: Initial, Final and Withdrawn are posted at once. Updates
//!   go out at most once per 30 s after the event's last post; within that
//!   time only the latest waits, and is posted when the time runs out,
//!   unless a Final or a Withdrawn comes first and takes its place. An
//!   update showing what the last post showed ([`ReportSnapshot::content_key`])
//!   is skipped. A withdrawal is posted, and every earlier message of the
//!   event is edited to the withdrawn style.
//! - `edit` mode: one message per event, edited for each later report
//!   (updates at most once per 10 s, coalesced the same way).
//! - 429: wait `retry_after`, then again. 5xx or no answer: three more
//!   tries, after 2, 5 and 15 s. 401, 403, 404: the webhook is broken and
//!   gets nothing until its settings change. Another 4xx: that message is
//!   dropped. Each failure is a problem naming the webhook masked.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use qn_pipeline::realtime::ReportKind;
use qn_report::LocationReportInput;
use serde_json::json;

use super::embed::{IMAGE_NAME, ReportSnapshot, Style};
use super::http::{Http, Method, Reply, UNKNOWN_MESSAGE, message_id};
use super::ledger::{Ledger, LedgerData, PostedMessage, Thread};
use super::router::Target;
use super::settings::{
    DiscordSettings, ImageTheme, UpdateMode, WebhookConfig, mask_webhook_url, scrub,
    validate_webhook_url,
};

/// Waits before the second, third and fourth try after a 5xx or no answer.
pub(crate) const BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
];
/// The most 429 waits for one message.
const MAX_RATE_LIMITED: usize = 5;
/// The longest one 429 wait.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
/// The longest 429 wait of a test message.
const MAX_TEST_RETRY_AFTER: Duration = Duration::from_secs(10);

/// Rasterises a report image: [`LocationReportInput`] to PNG bytes.
pub(crate) type Renderer =
    Arc<dyn Fn(&LocationReportInput, qn_report::Theme) -> Result<Vec<u8>, String> + Send + Sync>;

/// One issued report and the webhooks it goes to.
pub(crate) struct ReportJob {
    pub snapshot: ReportSnapshot,
    /// The report image's input; `None` posts the embed alone.
    pub image: Option<LocationReportInput>,
    pub theme: ImageTheme,
    pub targets: Vec<Target>,
    /// The image, rasterised once for every webhook.
    png: OnceLock<Option<Arc<Vec<u8>>>>,
}

impl ReportJob {
    pub(crate) fn new(
        snapshot: ReportSnapshot,
        image: Option<LocationReportInput>,
        theme: ImageTheme,
        targets: Vec<Target>,
    ) -> Arc<ReportJob> {
        Arc::new(ReportJob {
            snapshot,
            image,
            theme,
            targets,
            png: OnceLock::new(),
        })
    }
}

/// A test message for one URL.
pub(crate) struct TestJob {
    pub url: String,
    pub snapshot: ReportSnapshot,
    pub image: Option<LocationReportInput>,
    pub theme: ImageTheme,
}

/// When an event last went to a webhook, and the update waiting.
#[derive(Default)]
struct Pace {
    /// Courier time of the last post or edit, s.
    last_at: Option<f64>,
    pending: Option<(Arc<ReportJob>, Target)>,
}

/// Why a request did not go through.
enum Failure {
    /// The edited message no longer exists (Discord code 10008).
    MessageGone,
    /// Anything else; a problem was raised, or the courier stops.
    Failed,
}

/// The delivery state machine. Time is the caller's (`now`, s, monotonic).
pub(crate) struct Courier {
    http: Http,
    settings: DiscordSettings,
    /// Every webhook's messages of every event.
    data: LedgerData,
    ledger: Option<Ledger>,
    /// `(webhook id, event id)` → pace.
    pace: HashMap<(String, String), Pace>,
    /// Broken webhooks, with their settings when they broke.
    broken: HashMap<String, WebhookConfig>,
    render: Option<Renderer>,
    sleep: Box<dyn FnMut(Duration) + Send>,
    problems: Box<dyn FnMut(String) + Send>,
    stop: Arc<AtomicBool>,
}

impl Courier {
    pub(crate) fn new(http: Http, settings: DiscordSettings) -> Courier {
        Courier {
            http,
            settings,
            data: LedgerData::default(),
            ledger: None,
            pace: HashMap::new(),
            broken: HashMap::new(),
            render: None,
            sleep: Box::new(std::thread::sleep),
            problems: Box::new(|_| {}),
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Keeps the messages in `ledger`, starting from `data`.
    pub(crate) fn with_ledger(mut self, ledger: Ledger, data: LedgerData) -> Courier {
        self.ledger = Some(ledger);
        self.data = data;
        self
    }

    pub(crate) fn with_renderer(mut self, render: Renderer) -> Courier {
        self.render = Some(render);
        self
    }

    /// How the waits before a retry are spent.
    pub(crate) fn with_sleep(mut self, sleep: impl FnMut(Duration) + Send + 'static) -> Courier {
        self.sleep = Box::new(sleep);
        self
    }

    /// Where the problems go (their URLs masked).
    pub(crate) fn with_problems(
        mut self,
        problems: impl FnMut(String) + Send + 'static,
    ) -> Courier {
        self.problems = Box::new(problems);
        self
    }

    /// Set: no more retries.
    pub(crate) fn with_stop(mut self, stop: Arc<AtomicBool>) -> Courier {
        self.stop = stop;
        self
    }

    /// New settings. A broken webhook whose settings changed (or that is
    /// gone) gets reports again.
    pub(crate) fn set_settings(&mut self, settings: DiscordSettings) {
        self.broken
            .retain(|key, old| settings.webhook(key) == Some(&*old));
        self.settings = settings;
    }

    #[cfg(test)]
    pub(crate) fn is_broken(&self, key: &str) -> bool {
        self.broken.contains_key(key)
    }

    /// A routed report at `now`: sent to each of its webhooks, or held as
    /// the event's pending update.
    pub(crate) fn submit(&mut self, now: f64, job: Arc<ReportJob>) {
        for target in job.targets.clone() {
            if self.broken.contains_key(&target.key) {
                continue;
            }
            let slot = (target.key.clone(), job.snapshot.event_id.clone());
            let pace = self.pace.entry(slot.clone()).or_default();
            if job.snapshot.kind == ReportKind::Update {
                let throttle = target.mode.throttle_s();
                if pace.last_at.is_some_and(|at| now - at < throttle) {
                    pace.pending = Some((job.clone(), target));
                    continue;
                }
                pace.pending = None;
                if self.shows_the_same(&slot, &job.snapshot) {
                    continue;
                }
            } else {
                // A Final or a Withdrawn takes the pending update's place.
                pace.pending = None;
            }
            self.deliver(now, &target, &job);
        }
    }

    /// Sends the pending updates whose wait is over at `now`.
    pub(crate) fn flush_due(&mut self, now: f64) {
        let mut due: Vec<(f64, (String, String))> = self
            .pace
            .iter()
            .filter_map(|(slot, p)| p.pending.as_ref().map(|(_, t)| (slot, p.last_at, t)))
            .map(|(slot, last, t)| {
                (
                    last.map_or(now, |at| at + t.mode.throttle_s()),
                    slot.clone(),
                )
            })
            .filter(|(at, _)| *at <= now)
            .collect();
        due.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (_, slot) in due {
            let Some((job, target)) = self.pace.get_mut(&slot).and_then(|p| p.pending.take())
            else {
                continue;
            };
            if self.broken.contains_key(&target.key) || self.shows_the_same(&slot, &job.snapshot) {
                continue;
            }
            self.deliver(now, &target, &job);
        }
    }

    /// When the next pending update is due, if one waits.
    pub(crate) fn next_due(&self) -> Option<f64> {
        self.pace
            .values()
            .filter_map(|p| {
                let (_, target) = p.pending.as_ref()?;
                Some(p.last_at.map_or(0.0, |at| at + target.mode.throttle_s()))
            })
            .min_by(f64::total_cmp)
    }

    /// Whether the last report posted for `slot` showed what `snapshot` shows.
    fn shows_the_same(&self, slot: &(String, String), snapshot: &ReportSnapshot) -> bool {
        let (key, event) = slot;
        self.data
            .events
            .get(event)
            .and_then(|hooks| hooks.get(key))
            .and_then(|t| t.last_key.as_deref())
            .is_some_and(|last| last == snapshot.content_key())
    }

    fn thread_mut(&mut self, key: &str, event: &str) -> &mut Thread {
        self.data
            .events
            .entry(event.to_owned())
            .or_default()
            .entry(key.to_owned())
            .or_default()
    }

    /// The report image of `job`, rasterised on first use; `None` without
    /// an input, a renderer, or when it fails (the embed then goes alone).
    fn png(&self, job: &ReportJob) -> Option<Arc<Vec<u8>>> {
        job.png
            .get_or_init(|| {
                let input = job.image.as_ref()?;
                let render = self.render.as_ref()?;
                match render(input, job.theme.report_theme()) {
                    Ok(bytes) => Some(Arc::new(bytes)),
                    Err(err) => {
                        log::warn!(
                            "discord: no report image for {}: {err}",
                            job.snapshot.event_id
                        );
                        None
                    }
                }
            })
            .clone()
    }

    /// Sends `job` to `target` now, records what it posted, and on a
    /// withdrawal edits the event's earlier messages.
    fn deliver(&mut self, now: f64, target: &Target, job: &ReportJob) {
        let png = self.png(job);
        let image = png.as_deref().map(Vec::as_slice);
        let snapshot = &job.snapshot;
        let event = snapshot.event_id.as_str();
        let edit_of = match target.mode {
            UpdateMode::New => None,
            UpdateMode::Edit => self
                .data
                .events
                .get(event)
                .and_then(|hooks| hooks.get(&target.key))
                .and_then(|t| t.messages.last())
                .map(|m| m.id.clone()),
        };
        let mut shown = None;
        if let Some(id) = edit_of {
            match self.edit(target, &id, snapshot, Style::Report, image) {
                Ok(()) => shown = Some((id, true)),
                Err(Failure::MessageGone) => {
                    // Deleted in Discord: a new message takes its place.
                    self.thread_mut(&target.key, event)
                        .messages
                        .retain(|m| m.id != id);
                    shown = self.post(target, snapshot, image).map(|id| (id, false));
                }
                Err(Failure::Failed) => {}
            }
        } else {
            shown = self.post(target, snapshot, image).map(|id| (id, false));
        }
        if let Some((id, edited)) = &shown {
            let message = PostedMessage {
                id: id.clone(),
                snapshot: snapshot.clone(),
                voided: false,
            };
            let thread = self.thread_mut(&target.key, event);
            match thread.messages.iter_mut().find(|m| m.id == *id) {
                Some(slot) if *edited => *slot = message,
                _ => thread.messages.push(message),
            }
            thread.last_key = Some(snapshot.content_key());
            self.pace
                .entry((target.key.clone(), event.to_owned()))
                .or_default()
                .last_at = Some(now);
        }
        if snapshot.kind == ReportKind::Withdrawn {
            let showing = shown.as_ref().map(|(id, _)| id.as_str());
            self.void_earlier(target, event, showing, image);
        }
        self.save();
    }

    /// Edits every message of `event` at `target` but `showing` (the one
    /// that now shows the withdrawal) to the withdrawn style, with the
    /// withdrawal's image, or none: no earlier report stays as if valid.
    fn void_earlier(
        &mut self,
        target: &Target,
        event: &str,
        showing: Option<&str>,
        image: Option<&[u8]>,
    ) {
        let earlier: Vec<PostedMessage> = self
            .data
            .events
            .get(event)
            .and_then(|hooks| hooks.get(&target.key))
            .map(|t| {
                t.messages
                    .iter()
                    .filter(|m| !m.voided && Some(m.id.as_str()) != showing)
                    .filter(|m| m.snapshot.kind != ReportKind::Withdrawn)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        for message in earlier {
            if self.broken.contains_key(&target.key) || self.stop.load(Ordering::Relaxed) {
                return;
            }
            let done = match self.edit(target, &message.id, &message.snapshot, Style::Voided, image)
            {
                Ok(()) | Err(Failure::MessageGone) => true,
                Err(Failure::Failed) => false,
            };
            if done
                && let Some(m) = self
                    .thread_mut(&target.key, event)
                    .messages
                    .iter_mut()
                    .find(|m| m.id == message.id)
            {
                m.voided = true;
            }
        }
    }

    /// Posts `snapshot` as a new message; its id.
    fn post(
        &mut self,
        target: &Target,
        snapshot: &ReportSnapshot,
        image: Option<&[u8]>,
    ) -> Option<String> {
        let payload = snapshot.payload(Style::Report, image.is_some());
        let body = self
            .request(target, Method::Post, None, &payload, image)
            .ok()?;
        let id = message_id(&body);
        if id.is_none() {
            self.problem(format!(
                "discord: webhook {} posted report {} of {} but named no message; it cannot be edited",
                target.name, snapshot.number, snapshot.event_id
            ));
        }
        id
    }

    /// Edits message `id` to show `snapshot` in `style`, its attachment
    /// replaced by `image` (or removed).
    fn edit(
        &mut self,
        target: &Target,
        id: &str,
        snapshot: &ReportSnapshot,
        style: Style,
        image: Option<&[u8]>,
    ) -> Result<(), Failure> {
        let mut payload = snapshot.payload(style, image.is_some());
        payload["attachments"] = if image.is_some() {
            json!([{ "id": 0, "filename": IMAGE_NAME }])
        } else {
            json!([])
        };
        self.request(target, Method::Patch, Some(id), &payload, image)
            .map(|_| ())
    }

    /// One request, with the waits and retries of the module's rules.
    fn request(
        &mut self,
        target: &Target,
        method: Method,
        message: Option<&str>,
        payload: &serde_json::Value,
        image: Option<&[u8]>,
    ) -> Result<String, Failure> {
        let mut retries = 0;
        let mut limited = 0;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(Failure::Failed);
            }
            match self.http.send(method, &target.url, message, payload, image) {
                Reply::Ok(body) => return Ok(body),
                Reply::RateLimited(after) => {
                    if limited >= MAX_RATE_LIMITED {
                        self.problem(format!(
                            "discord: webhook {} is still rate limited after {limited} waits; a message was dropped",
                            target.name
                        ));
                        return Err(Failure::Failed);
                    }
                    limited += 1;
                    (self.sleep)(Duration::from_secs_f64(after).min(MAX_RETRY_AFTER));
                }
                Reply::Retry(text) => {
                    let Some(wait) = BACKOFF.get(retries) else {
                        let text = scrub(&text, &target.url);
                        self.problem(format!(
                            "discord: webhook {} could not be reached after {} tries ({text}); a message was dropped",
                            target.name,
                            retries + 1
                        ));
                        return Err(Failure::Failed);
                    };
                    retries += 1;
                    (self.sleep)(*wait);
                }
                Reply::Gone {
                    status,
                    code,
                    message: text,
                } => {
                    if method == Method::Patch && code == Some(UNKNOWN_MESSAGE) {
                        return Err(Failure::MessageGone);
                    }
                    self.break_webhook(target, status, &scrub(&text, &target.url));
                    return Err(Failure::Failed);
                }
                Reply::Refused {
                    status,
                    message: text,
                } => {
                    let text = scrub(&text, &target.url);
                    self.problem(format!(
                        "discord: webhook {} refused a message ({status} {text}); it was dropped",
                        target.name
                    ));
                    return Err(Failure::Failed);
                }
            }
        }
    }

    /// Marks the webhook of `target` broken: nothing more goes to it until
    /// its settings change.
    fn break_webhook(&mut self, target: &Target, status: u16, text: &str) {
        let config = self
            .settings
            .webhook(&target.key)
            .cloned()
            .unwrap_or_else(|| WebhookConfig {
                url: target.url.clone(),
                ..WebhookConfig::default()
            });
        self.broken.insert(target.key.clone(), config);
        for (slot, pace) in &mut self.pace {
            if slot.0 == target.key {
                pace.pending = None;
            }
        }
        self.problem(format!(
            "discord: webhook {} answered {status} {text}; nothing more is sent to it until its settings change",
            target.name
        ));
    }

    /// Raises a problem, with every known token masked.
    fn problem(&mut self, text: String) {
        let mut text = text;
        for hook in &self.settings.webhooks {
            text = scrub(&text, &hook.url);
        }
        (self.problems)(text);
    }

    fn save(&mut self) {
        let live: std::collections::HashSet<(String, String)> = self
            .data
            .events
            .iter()
            .flat_map(|(event, hooks)| hooks.keys().map(move |key| (key.clone(), event.clone())))
            .collect();
        if let Some(ledger) = &self.ledger {
            if let Err(err) = ledger.save(&mut self.data) {
                self.problem(format!(
                    "discord: the message ledger cannot be written: {err}"
                ));
            }
        } else {
            self.data.prune();
        }
        // Paces of events gone from the ledger, with nothing waiting.
        self.pace
            .retain(|slot, p| p.pending.is_some() || live.contains(slot));
    }

    /// Posts a test message to `job.url`: one try (and one 429 wait). The
    /// error is the text for the user, the URL masked.
    pub(crate) fn test(&mut self, job: TestJob) -> Result<(), String> {
        validate_webhook_url(&job.url)?;
        let masked = mask_webhook_url(&job.url);
        let render_job = ReportJob {
            snapshot: job.snapshot.clone(),
            image: job.image,
            theme: job.theme,
            targets: Vec::new(),
            png: OnceLock::new(),
        };
        let png = self.png(&render_job);
        let image = png.as_deref().map(Vec::as_slice);
        let payload = job.snapshot.payload(Style::Report, image.is_some());
        let mut waited = false;
        loop {
            match self
                .http
                .send(Method::Post, &job.url, None, &payload, image)
            {
                Reply::Ok(_) => return Ok(()),
                Reply::RateLimited(after) if !waited => {
                    waited = true;
                    (self.sleep)(Duration::from_secs_f64(after).min(MAX_TEST_RETRY_AFTER));
                }
                Reply::RateLimited(after) => {
                    return Err(format!(
                        "Discord is rate limiting webhook {masked}; try again in {after:.0} s"
                    ));
                }
                Reply::Retry(text) => {
                    return Err(format!(
                        "Discord could not be reached for webhook {masked}: {}",
                        scrub(&text, &job.url)
                    ));
                }
                Reply::Gone {
                    status,
                    message: text,
                    ..
                } => {
                    return Err(format!(
                        "Discord answered {status} {} for webhook {masked}: it does not exist or the URL is wrong",
                        scrub(&text, &job.url)
                    ));
                }
                Reply::Refused {
                    status,
                    message: text,
                } => {
                    return Err(format!(
                        "Discord refused the test message for webhook {masked} ({status} {})",
                        scrub(&text, &job.url)
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::discord::embed::tests::snapshot;
    use crate::discord::mock::{Answer, MockDiscord, Recorded};

    const TOKEN: &str = "Tok3n-SECRET_xyz";
    const KEY: &str = "424242";

    fn url() -> String {
        format!("https://discord.com/api/webhooks/{KEY}/{TOKEN}")
    }

    fn settings(mode: UpdateMode) -> DiscordSettings {
        DiscordSettings {
            webhooks: vec![WebhookConfig {
                label: "主頻道".into(),
                url: url(),
                ..WebhookConfig::default()
            }],
            update_mode: mode,
            ..DiscordSettings::default()
        }
    }

    fn target(mode: UpdateMode) -> Target {
        Target {
            key: KEY.into(),
            url: url(),
            name: settings(mode).webhooks[0].name(),
            mode,
        }
    }

    /// A courier at `mock`; its sleeps and problems recorded.
    struct Rig {
        mock: MockDiscord,
        courier: Courier,
        slept: Arc<Mutex<Vec<Duration>>>,
        problems: Arc<Mutex<Vec<String>>>,
        mode: UpdateMode,
    }

    impl Rig {
        fn new(mode: UpdateMode) -> Rig {
            let mock = MockDiscord::start();
            let slept = Arc::new(Mutex::new(Vec::new()));
            let problems = Arc::new(Mutex::new(Vec::new()));
            let (s, p) = (slept.clone(), problems.clone());
            let courier = Courier::new(Http::new(Some(mock.base.clone())), settings(mode))
                .with_sleep(move |d| s.lock().unwrap().push(d))
                .with_problems(move |text| p.lock().unwrap().push(text));
            Rig {
                mock,
                courier,
                slept,
                problems,
                mode,
            }
        }

        fn job(&self, kind: ReportKind, number: usize, value: f64) -> Arc<ReportJob> {
            ReportJob::new(
                snapshot(kind, number, value),
                None,
                ImageTheme::Dark,
                vec![target(self.mode)],
            )
        }

        fn submit(&mut self, now: f64, kind: ReportKind, number: usize, value: f64) {
            let job = self.job(kind, number, value);
            self.courier.submit(now, job);
        }

        fn requests(&self) -> Vec<Recorded> {
            self.mock.requests()
        }

        fn problems(&self) -> Vec<String> {
            self.problems.lock().unwrap().clone()
        }

        fn slept(&self) -> Vec<Duration> {
            self.slept.lock().unwrap().clone()
        }
    }

    fn summary(requests: &[Recorded]) -> Vec<(String, String)> {
        requests
            .iter()
            .map(|r| {
                let what = match r.edited() {
                    Some(id) => format!("{id} {}", r.title()),
                    None => r.title(),
                };
                (r.method.clone(), what)
            })
            .collect()
    }

    fn s(method: &str, what: &str) -> (String, String) {
        (method.to_owned(), what.to_owned())
    }

    /// A report image's input; the renderers of these tests ignore it.
    fn image_input() -> LocationReportInput {
        serde_json::from_value(json!({
            "source_label": "自動定位", "revision_label": null, "place_override": null,
            "origin_time_str": "x", "lat": 24.0, "lon": 121.6, "depth_km": 10.0,
            "rms_s": 0.2, "erh_km": null, "erz_km": null, "gap_deg": 60.0, "dmin_km": 5.0,
            "p_phases": 5, "s_phases": 3, "used_stations": 5, "quality": "B",
            "model_name": "m", "preferred_mag_label": null, "preferred_mag_value": null,
            "preferred_mag_err": null, "preferred_mag_stations": null, "magnitudes": [],
            "cmt": null, "stations": [], "arrivals": [], "waveforms": [], "app_version": "v"
        }))
        .expect("input")
    }

    #[test]
    fn five_updates_within_the_throttle_post_once_with_the_latest() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        for (i, t) in [5.0, 10.0, 15.0, 20.0, 25.0].into_iter().enumerate() {
            rig.submit(t, ReportKind::Update, i + 2, 4.1 + 0.1 * i as f64);
        }
        assert_eq!(rig.courier.next_due(), Some(30.0));
        rig.courier.flush_due(29.9);
        assert_eq!(rig.requests().len(), 1, "still waiting");
        rig.courier.flush_due(30.0);
        assert_eq!(rig.courier.next_due(), None);
        assert_eq!(
            summary(&rig.requests()),
            [
                s("POST", "第 1 報｜M 4.0 花蓮縣秀林鄉"),
                s("POST", "第 6 報｜M 4.5 花蓮縣秀林鄉"),
            ]
        );
        let posted = &rig.requests()[1];
        assert_eq!(posted.query, "wait=true");
        assert_eq!(posted.path, format!("/api/webhooks/{KEY}/{TOKEN}"));
        assert!(rig.problems().is_empty());
    }

    #[test]
    fn a_final_supersedes_the_pending_update() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        rig.submit(5.0, ReportKind::Update, 2, 4.4);
        rig.submit(10.0, ReportKind::Final, 3, 4.4);
        assert_eq!(rig.courier.next_due(), None);
        rig.courier.flush_due(100.0);
        assert_eq!(
            summary(&rig.requests()),
            [
                s("POST", "第 1 報｜M 4.0 花蓮縣秀林鄉"),
                s("POST", "最終報｜M 4.4 花蓮縣秀林鄉"),
            ]
        );
    }

    #[test]
    fn an_update_showing_the_same_values_is_skipped() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.submit(0.0, ReportKind::Initial, 1, 4.04);
        rig.submit(40.0, ReportKind::Update, 2, 3.96);
        rig.submit(45.0, ReportKind::Update, 3, 4.31);
        rig.courier.flush_due(75.0);
        assert_eq!(
            summary(&rig.requests()),
            [
                s("POST", "第 1 報｜M 4.0 花蓮縣秀林鄉"),
                s("POST", "第 3 報｜M 4.3 花蓮縣秀林鄉"),
            ]
        );
    }

    #[test]
    fn a_withdrawal_in_new_mode_posts_and_voids_every_earlier_message() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        rig.submit(40.0, ReportKind::Update, 2, 4.4);
        rig.submit(50.0, ReportKind::Withdrawn, 3, 4.4);
        let requests = rig.requests();
        assert_eq!(
            summary(&requests),
            [
                s("POST", "第 1 報｜M 4.0 花蓮縣秀林鄉"),
                s("POST", "第 2 報｜M 4.4 花蓮縣秀林鄉"),
                s("POST", "已撤銷｜~~M 4.4 花蓮縣秀林鄉~~"),
                s("PATCH", "1001 已撤銷｜~~M 4.0 花蓮縣秀林鄉~~"),
                s("PATCH", "1002 已撤銷｜~~M 4.4 花蓮縣秀林鄉~~"),
            ]
        );
        for patch in &requests[3..] {
            let payload = patch.payload();
            assert_eq!(payload["attachments"], json!([]));
            assert_eq!(payload["embeds"][0]["color"], json!(0x6B7280));
            assert!(payload["embeds"][0].get("image").is_none());
        }
        // A second withdrawal (after reopening) does not edit them again.
        rig.submit(90.0, ReportKind::Update, 4, 4.6);
        rig.submit(100.0, ReportKind::Withdrawn, 5, 4.6);
        let after = rig.requests();
        assert_eq!(after.len(), 8, "{:?}", summary(&after));
        assert_eq!(after[7].edited().as_deref(), Some("1004"));
    }

    #[test]
    fn a_withdrawal_in_edit_mode_edits_the_one_message() {
        let mut rig = Rig::new(UpdateMode::Edit);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        rig.submit(5.0, ReportKind::Update, 2, 4.4);
        rig.courier.flush_due(10.0);
        rig.submit(12.0, ReportKind::Withdrawn, 3, 4.4);
        assert_eq!(
            summary(&rig.requests()),
            [
                s("POST", "第 1 報｜M 4.0 花蓮縣秀林鄉"),
                s("PATCH", "1001 第 2 報｜M 4.4 花蓮縣秀林鄉"),
                s("PATCH", "1001 已撤銷｜~~M 4.4 花蓮縣秀林鄉~~"),
            ]
        );
    }

    #[test]
    fn edit_mode_throttles_to_ten_seconds_and_finals_edit_at_once() {
        let mut rig = Rig::new(UpdateMode::Edit);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        rig.submit(3.0, ReportKind::Update, 2, 4.1);
        rig.submit(6.0, ReportKind::Update, 3, 4.2);
        assert_eq!(rig.courier.next_due(), Some(10.0));
        rig.courier.flush_due(10.0);
        rig.submit(11.0, ReportKind::Final, 4, 4.2);
        assert_eq!(
            summary(&rig.requests()),
            [
                s("POST", "第 1 報｜M 4.0 花蓮縣秀林鄉"),
                s("PATCH", "1001 第 3 報｜M 4.2 花蓮縣秀林鄉"),
                s("PATCH", "1001 最終報｜M 4.2 花蓮縣秀林鄉"),
            ]
        );
    }

    #[test]
    fn a_deleted_message_in_edit_mode_is_posted_again() {
        let mut rig = Rig::new(UpdateMode::Edit);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        rig.mock.script([Answer::new(
            404,
            r#"{"message": "Unknown Message", "code": 10008}"#,
        )]);
        rig.submit(20.0, ReportKind::Update, 2, 4.4);
        rig.submit(40.0, ReportKind::Update, 3, 4.6);
        assert_eq!(
            summary(&rig.requests()),
            [
                s("POST", "第 1 報｜M 4.0 花蓮縣秀林鄉"),
                s("PATCH", "1001 第 2 報｜M 4.4 花蓮縣秀林鄉"),
                s("POST", "第 2 報｜M 4.4 花蓮縣秀林鄉"),
                s("PATCH", "1002 第 3 報｜M 4.6 花蓮縣秀林鄉"),
            ]
        );
        assert!(!rig.courier.is_broken(KEY));
        assert!(rig.problems().is_empty());
    }

    #[test]
    fn a_429_waits_its_retry_after() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.mock.script([
            Answer::new(429, r#"{"message": "You are being rate limited.", "retry_after": 1.5, "global": false}"#),
            Answer::new(429, "").header("Retry-After", "3"),
        ]);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        assert_eq!(
            rig.slept(),
            [Duration::from_millis(1500), Duration::from_secs(3)]
        );
        assert_eq!(rig.requests().len(), 3);
        assert!(rig.problems().is_empty());
        // Posted: the next update is throttled from it.
        rig.submit(5.0, ReportKind::Update, 2, 4.4);
        assert_eq!(rig.courier.next_due(), Some(30.0));
    }

    #[test]
    fn a_5xx_is_tried_three_more_times_then_dropped() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.mock
            .script([Answer::new(500, "oops"), Answer::new(502, "")]);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        assert_eq!(rig.slept(), [BACKOFF[0], BACKOFF[1]]);
        assert_eq!(rig.requests().len(), 3);
        assert!(rig.problems().is_empty());

        rig.mock.script((0..4).map(|_| Answer::new(503, "")));
        rig.submit(1.0, ReportKind::Final, 2, 4.0);
        assert_eq!(rig.requests().len(), 7);
        assert_eq!(rig.slept()[2..], BACKOFF);
        let problems = rig.problems();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("4 tries"), "{problems:?}");
        assert!(
            problems[0].contains("…/webhooks/424242/****"),
            "{problems:?}"
        );
        assert!(!rig.courier.is_broken(KEY));
    }

    #[test]
    fn a_404_breaks_the_webhook_until_its_settings_change() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.mock.script([Answer::new(
            404,
            r#"{"message": "Unknown Webhook", "code": 10015}"#,
        )]);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        assert!(rig.courier.is_broken(KEY));
        let problems = rig.problems();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("404 Unknown Webhook"), "{problems:?}");
        assert!(problems[0].contains("\"主頻道\" (…/webhooks/424242/****)"));
        // Nothing more goes, pending or not.
        rig.submit(40.0, ReportKind::Update, 2, 4.4);
        rig.submit(50.0, ReportKind::Final, 3, 4.4);
        rig.courier.flush_due(200.0);
        assert_eq!(rig.requests().len(), 1);
        // The same settings again: still broken. A changed label: back.
        rig.courier.set_settings(settings(UpdateMode::New));
        assert!(rig.courier.is_broken(KEY));
        let mut fixed = settings(UpdateMode::New);
        fixed.webhooks[0].label = "新頻道".into();
        rig.courier.set_settings(fixed);
        assert!(!rig.courier.is_broken(KEY));
        rig.submit(60.0, ReportKind::Final, 3, 4.4);
        assert_eq!(rig.requests().len(), 2);
    }

    #[test]
    fn other_4xx_drop_the_one_message() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.mock.script([Answer::new(
            400,
            r#"{"message": "Invalid Form Body", "code": 50035}"#,
        )]);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        rig.submit(1.0, ReportKind::Update, 2, 4.4);
        assert_eq!(rig.requests().len(), 2, "not throttled: nothing was posted");
        assert!(!rig.courier.is_broken(KEY));
        let problems = rig.problems();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("400 Invalid Form Body"));
    }

    #[test]
    fn no_problem_or_error_shows_the_token() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.mock.script([
            Answer::new(400, &format!(r#"{{"message": "bad {TOKEN}"}}"#)),
            Answer::new(401, &format!(r#"{{"message": "who is {TOKEN}"}}"#)),
        ]);
        rig.submit(0.0, ReportKind::Initial, 1, 4.0);
        rig.submit(1.0, ReportKind::Final, 2, 4.0);
        let mut texts = rig.problems();
        assert_eq!(texts.len(), 2);
        // A dead port: the transport error, then a test message's errors.
        let mut dead = Courier::new(
            Http::new(Some("http://127.0.0.1:9".into())),
            settings(UpdateMode::New),
        )
        .with_sleep(|_| {});
        let p = Arc::new(Mutex::new(Vec::new()));
        let sink = p.clone();
        dead = dead.with_problems(move |t| sink.lock().unwrap().push(t));
        dead.submit(
            0.0,
            ReportJob::new(
                snapshot(ReportKind::Initial, 1, 4.0),
                None,
                ImageTheme::Dark,
                vec![target(UpdateMode::New)],
            ),
        );
        texts.extend(p.lock().unwrap().clone());
        let test = |courier: &mut Courier| {
            courier
                .test(TestJob {
                    url: url(),
                    snapshot: snapshot(ReportKind::Initial, 1, 4.0).into_test(0.0),
                    image: None,
                    theme: ImageTheme::Dark,
                })
                .expect_err("refused")
        };
        texts.push(test(&mut dead));
        rig.mock
            .script([Answer::new(404, r#"{"message": "Unknown Webhook"}"#)]);
        texts.push(test(&mut rig.courier));
        assert!(texts.len() >= 5, "{texts:?}");
        for text in &texts {
            assert!(!text.contains(TOKEN), "{text}");
        }
        assert!(texts.last().unwrap().contains("…/webhooks/424242/****"));
    }

    #[test]
    fn the_image_goes_as_files_0_and_an_edit_replaces_it() {
        let mut rig = Rig::new(UpdateMode::Edit);
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let bytes = png.clone();
        let themes = Arc::new(Mutex::new(Vec::new()));
        let seen = themes.clone();
        rig.courier = std::mem::replace(
            &mut rig.courier,
            Courier::new(Http::new(None), DiscordSettings::default()),
        )
        .with_renderer(Arc::new(move |_input, theme| {
            seen.lock().unwrap().push(theme);
            Ok(bytes.clone())
        }));
        let input = image_input();
        let job = |kind, number| {
            ReportJob::new(
                snapshot(kind, number, 4.2),
                Some(input.clone()),
                ImageTheme::Light,
                vec![target(UpdateMode::Edit)],
            )
        };
        rig.courier.submit(0.0, job(ReportKind::Initial, 1));
        rig.courier.submit(20.0, job(ReportKind::Final, 2));
        let requests = rig.requests();
        assert_eq!(requests.len(), 2);
        for r in &requests {
            let file = r.file().expect("files[0]");
            assert_eq!(file.filename.as_deref(), Some("report.png"));
            assert_eq!(file.content_type.as_deref(), Some("image/png"));
            assert_eq!(file.data, png);
            assert_eq!(
                r.payload()["embeds"][0]["image"]["url"],
                "attachment://report.png"
            );
        }
        assert!(requests[0].payload().get("attachments").is_none());
        assert_eq!(
            requests[1].payload()["attachments"],
            json!([{ "id": 0, "filename": "report.png" }])
        );
        assert_eq!(
            *themes.lock().unwrap(),
            [qn_report::Theme::Light, qn_report::Theme::Light],
            "rasterised once per report"
        );
    }

    #[test]
    fn a_failed_image_posts_the_embed_alone() {
        let mut rig = Rig::new(UpdateMode::New);
        rig.courier = std::mem::replace(
            &mut rig.courier,
            Courier::new(Http::new(None), DiscordSettings::default()),
        )
        .with_renderer(Arc::new(|_, _| Err("no fonts".into())));
        let job = ReportJob::new(
            snapshot(ReportKind::Initial, 1, 4.2),
            Some(image_input()),
            ImageTheme::Dark,
            vec![target(UpdateMode::New)],
        );
        rig.courier.submit(0.0, job);
        let requests = rig.requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].file().is_none());
        assert!(requests[0].payload()["embeds"][0].get("image").is_none());
    }

    #[test]
    fn the_ledger_lets_a_restart_withdraw_earlier_messages() {
        let dir = std::env::temp_dir().join(format!("qn-discord-courier-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mock = MockDiscord::start();
        let make = |mock: &MockDiscord| {
            let (ledger, data, problem) = Ledger::open(&dir);
            assert!(problem.is_none());
            Courier::new(
                Http::new(Some(mock.base.clone())),
                settings(UpdateMode::New),
            )
            .with_ledger(ledger, data)
            .with_sleep(|_| {})
        };
        let mut first = make(&mock);
        let job = |kind, number, value| {
            ReportJob::new(
                snapshot(kind, number, value),
                None,
                ImageTheme::Dark,
                vec![target(UpdateMode::New)],
            )
        };
        first.submit(0.0, job(ReportKind::Initial, 1, 4.2));
        first.submit(40.0, job(ReportKind::Update, 2, 4.4));
        drop(first);
        let text = std::fs::read_to_string(dir.join(crate::discord::ledger::LEDGER_FILE))
            .expect("ledger written");
        assert!(!text.contains(TOKEN));
        let (_, data, _) = Ledger::open(&dir);
        assert_eq!(
            data.posted_pairs(),
            [(KEY.to_owned(), "20261221060305.00".to_owned())]
        );

        let mut second = make(&mock);
        second.submit(0.0, job(ReportKind::Withdrawn, 3, 4.4));
        let requests = mock.requests();
        assert_eq!(
            summary(&requests),
            [
                s("POST", "第 1 報｜M 4.2 花蓮縣秀林鄉"),
                s("POST", "第 2 報｜M 4.4 花蓮縣秀林鄉"),
                s("POST", "已撤銷｜~~M 4.4 花蓮縣秀林鄉~~"),
                s("PATCH", "1001 已撤銷｜~~M 4.2 花蓮縣秀林鄉~~"),
                s("PATCH", "1002 已撤銷｜~~M 4.4 花蓮縣秀林鄉~~"),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_test_message_posts_once() {
        let mut rig = Rig::new(UpdateMode::New);
        let job = TestJob {
            url: url(),
            snapshot: snapshot(ReportKind::Update, 2, 4.2).into_test(10.0),
            image: None,
            theme: ImageTheme::Dark,
        };
        assert_eq!(rig.courier.test(job), Ok(()));
        let requests = rig.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].title(), "測試訊息｜QuakeNeko Discord 通知");
        let bad = TestJob {
            url: "https://example.com/hook".into(),
            snapshot: snapshot(ReportKind::Update, 2, 4.2).into_test(10.0),
            image: None,
            theme: ImageTheme::Dark,
        };
        assert!(rig.courier.test(bad).is_err());
        assert_eq!(rig.requests().len(), 1, "an invalid URL is never sent to");
    }
}
