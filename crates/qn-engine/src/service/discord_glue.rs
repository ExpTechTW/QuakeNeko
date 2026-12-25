//! Discord notifications of the live monitor's reports (`crate::discord`).
//! The actor routes each report it issues for an automatic event and hands
//! it to the Discord worker thread, which delivers it; nothing here waits
//! for Discord. Only the live engine sends: never a replay, never an
//! offline (manual) engine.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use chrono::{Offset, TimeZone};
use crossbeam_channel::Sender;
use qn_core::Epoch;
use qn_pipeline::realtime::{AutoEvent, EventChange, EventStatus, ReportKind};

use super::{Actor, EngineEvent};
use crate::discord::courier::{Courier, Renderer, ReportJob, TestJob};
use crate::discord::embed::ReportSnapshot;
use crate::discord::http::Http;
use crate::discord::ledger::{Ledger, LedgerData};
use crate::discord::router::Router;
use crate::discord::worker::{Worker, WorkerMsg, interruptible_sleep};
use crate::discord::{DiscordSettings, DiscordTarget, display_version, validate_webhook_url};

/// The live engine's Discord state.
#[derive(Default)]
pub(super) struct DiscordRuntime {
    /// The live engine with shared settings: reports go out.
    started: bool,
    /// The `discord` section as last read.
    settings: DiscordSettings,
    router: Router,
    /// Each event's highest report number handed to the worker: a report
    /// is never sent twice.
    reported: HashMap<String, usize>,
    /// The message ledger, read at startup, until the worker takes it.
    ledger: Option<(Ledger, LedgerData)>,
    /// Started with the first report or test.
    worker: Option<Worker>,
}

impl Actor {
    /// Starts the notifications of a live engine with shared settings:
    /// reads the settings and the message ledger (whose events count as
    /// posted). The worker starts with the first report.
    pub(super) fn discord_startup(&mut self) {
        if self.cfg.offline || self.cfg.shared.is_none() {
            return;
        }
        self.discord.started = true;
        self.reload_discord_settings();
        // The live monitor's automatic events (`Actor::auto_dir`).
        if let Some(dir) = self.cfg.events_dir.as_ref().map(|dir| dir.join("auto")) {
            let (ledger, data, problem) = Ledger::open(&dir);
            if let Some(message) = problem {
                self.problem(message);
            }
            self.discord.router.seed(data.posted_pairs());
            self.discord.ledger = Some((ledger, data));
        }
    }

    /// Stops the worker (what waits in it is dropped).
    pub(super) fn discord_shutdown(&mut self) {
        if let Some(mut worker) = self.discord.worker.take() {
            worker.shutdown();
        }
    }

    /// The live monitor issued `changes`: each change's report (the last of
    /// its event's reports) goes to the webhooks it qualifies for.
    pub(super) fn discord_reports(&mut self, changes: &[EventChange]) {
        if !self.discord.started || self.cfg.offline || changes.is_empty() {
            return;
        }
        self.reload_discord_settings();
        if !self.discord.settings.webhooks.iter().any(|h| h.enabled) {
            return;
        }
        let version = display_version();
        let mut jobs = Vec::new();
        for change in changes {
            let auto = &change.event;
            let Some(index) = auto.revisions.len().checked_sub(1) else {
                continue;
            };
            let number = index + 1;
            if self
                .discord
                .reported
                .get(&auto.id)
                .is_some_and(|&sent| number <= sent)
            {
                continue;
            }
            let Some((snapshot, tz)) = self.discord_report(auto, index, &version) else {
                continue;
            };
            let headline = snapshot.headline.as_ref().map(|m| m.value);
            let targets = self.discord.router.route(
                &self.discord.settings,
                &auto.id,
                snapshot.kind,
                headline,
            );
            if targets.is_empty() {
                continue;
            }
            self.discord.reported.insert(auto.id.clone(), number);
            let image = self.discord_report_input(auto, index, tz, &version);
            jobs.push(ReportJob::new(
                snapshot,
                image,
                self.discord.settings.image_theme,
                targets,
            ));
        }
        let live: HashSet<String> = self
            .monitor
            .live
            .events
            .iter()
            .map(|e| e.id.clone())
            .chain(changes.iter().map(|c| c.event.id.clone()))
            .collect();
        self.discord.router.retain(|id| live.contains(id));
        self.discord.reported.retain(|id, _| live.contains(id));
        for job in jobs {
            let sent = self
                .discord_worker()
                .is_some_and(|worker| worker.send(WorkerMsg::Report(job)).is_ok());
            if !sent {
                self.problem(
                    "discord: the Discord worker has stopped; a report was not sent".into(),
                );
            }
        }
    }

    /// `discord_test`: posts a test message to `target`, built from the
    /// latest automatic event that is not withdrawn (else made-up values),
    /// and replies with the result for the user.
    pub(super) fn discord_test(
        &mut self,
        target: DiscordTarget,
        reply: Sender<Result<(), String>>,
    ) {
        if !self.discord.started {
            let _ = reply.send(Err(
                "Discord messages are sent by the live engine only".to_owned()
            ));
            return;
        }
        self.reload_discord_settings();
        let url = match target {
            DiscordTarget::Index(i) => match self.discord.settings.webhooks.get(i) {
                Some(hook) => hook.url.trim().to_owned(),
                None => {
                    let saved = self.discord.settings.webhooks.len();
                    let _ = reply.send(Err(format!(
                        "there is no webhook {i}; {saved} webhook(s) are saved"
                    )));
                    return;
                }
            },
            DiscordTarget::Url(url) => url.trim().to_owned(),
        };
        if let Err(rule) = validate_webhook_url(&url) {
            let _ = reply.send(Err(format!("the webhook URL {rule}")));
            return;
        }
        let now = self.clock.now();
        let version = display_version();
        let latest = self
            .monitor
            .live
            .events
            .iter()
            .filter(|e| e.status != EventStatus::Withdrawn)
            .max_by(|a, b| a.updated_at.total_cmp(&b.updated_at));
        let from_event = latest.and_then(|auto| {
            let index = auto.revisions.len().checked_sub(1)?;
            let (snapshot, tz) = self.discord_report(auto, index, &version)?;
            Some((
                snapshot.into_test(now),
                self.discord_report_input(auto, index, tz, &version),
            ))
        });
        let (snapshot, image) = from_event.unwrap_or_else(|| {
            let tz = self.display_offset_s(now);
            (ReportSnapshot::synthetic(now, tz, &version), None)
        });
        let job = TestJob {
            url,
            snapshot,
            image,
            theme: self.discord.settings.image_theme,
        };
        let stopped = || Err("the Discord worker has stopped".to_owned());
        match self.discord_worker() {
            Some(worker) => {
                if let Err(WorkerMsg::Test(_, reply)) =
                    worker.send(WorkerMsg::Test(Box::new(job), reply))
                {
                    let _ = reply.send(stopped());
                }
            }
            None => {
                let _ = reply.send(stopped());
            }
        }
    }

    /// Report `index` of `auto` ([`discord_snapshot`]) in the display time
    /// zone at its origin time, and that zone's offset, s east of UTC.
    fn discord_report(
        &self,
        auto: &AutoEvent,
        index: usize,
        version: &str,
    ) -> Option<(ReportSnapshot, i32)> {
        let origin = auto.revisions[index].origin.as_ref();
        let tz = self.display_offset_s(origin.map_or(auto.updated_at, |o| o.hypo.time));
        Some((discord_snapshot(auto, index, tz, version)?, tz))
    }

    /// The report image's input for report `report_index` of `auto`
    /// ([`Actor::auto_report_input`]: badged by the report's kind, stamped
    /// when withdrawn), rasterised by the worker in the `discord.image_theme`
    /// theme. The withdrawal's image also replaces the image of each
    /// earlier message it edits to the withdrawn style. `None` (no complete
    /// location) posts the embed alone.
    fn discord_report_input(
        &self,
        auto: &AutoEvent,
        report_index: usize,
        tz_offset_secs: i32,
        version: &str,
    ) -> Option<qn_report::LocationReportInput> {
        match self.auto_report_input(auto, report_index, tz_offset_secs, version.to_owned()) {
            Ok(input) => Some(input),
            Err(err) => {
                log::warn!(
                    "discord: no report image for report {} of {}: {err}",
                    report_index + 1,
                    auto.id
                );
                None
            }
        }
    }

    /// Reads the `discord` section; a change goes to the worker too (a
    /// broken webhook whose settings changed gets reports again).
    fn reload_discord_settings(&mut self) {
        let Some(shared) = self.cfg.shared.as_ref() else {
            return;
        };
        match shared.config.discord() {
            Ok(settings) if settings != self.discord.settings => {
                self.discord.settings = settings.clone();
                if let Some(worker) = &self.discord.worker {
                    let _ = worker.send(WorkerMsg::Settings(settings));
                }
            }
            Ok(_) => {}
            Err(err) => log::warn!("discord: the settings cannot be read: {err}"),
        }
    }

    /// The worker, started on first use with the ledger read at startup.
    fn discord_worker(&mut self) -> Option<&Worker> {
        if self.discord.worker.is_none() {
            let stop = Arc::new(AtomicBool::new(false));
            let data_dir = self.cfg.data_dir.clone();
            let render: Renderer = Arc::new(move |input, theme| {
                super::report::render_report_png(input, theme, data_dir.as_deref())
            });
            let events = self.events.clone();
            let mut courier = Courier::new(
                Http::new(self.cfg.discord_api_base.clone()),
                self.discord.settings.clone(),
            )
            .with_renderer(render)
            .with_stop(stop.clone())
            .with_sleep(interruptible_sleep(stop.clone()))
            .with_problems(move |message| {
                let _ = events.send(EngineEvent::Problem { message });
            });
            if let Some((ledger, data)) = self.discord.ledger.take() {
                courier = courier.with_ledger(ledger, data);
            }
            match Worker::spawn(courier, stop) {
                Ok(worker) => self.discord.worker = Some(worker),
                Err(err) => {
                    self.problem(format!("discord: the Discord worker cannot start: {err}"));
                    return None;
                }
            }
        }
        self.discord.worker.as_ref()
    }

    /// The display time zone's offset at `at`, s east of UTC: the app's
    /// (`general.timezone`), else the system's.
    fn display_offset_s(&self, at: Epoch) -> i32 {
        if let Some(general) = self
            .cfg
            .shared
            .as_ref()
            .and_then(|shared| shared.config.general().ok())
        {
            return general.timezone.utc_offset_s();
        }
        let secs = if at.is_finite() { at.floor() as i64 } else { 0 };
        chrono::Local
            .timestamp_opt(secs, 0)
            .earliest()
            .map_or(0, |t| t.offset().fix().local_minus_utc())
    }
}

/// The snapshot of report `index` of `auto`. A withdrawal without an origin
/// of its own shows the last report that had one.
fn discord_snapshot(
    auto: &AutoEvent,
    index: usize,
    tz_offset_s: i32,
    version: &str,
) -> Option<ReportSnapshot> {
    if let Some(snapshot) = ReportSnapshot::from_auto(auto, index, tz_offset_s, version) {
        return Some(snapshot);
    }
    let record = auto.revisions.get(index)?;
    if record.kind != ReportKind::Withdrawn {
        return None;
    }
    let mut snapshot = (0..index)
        .rev()
        .find_map(|i| ReportSnapshot::from_auto(auto, i, tz_offset_s, version))?;
    snapshot.kind = ReportKind::Withdrawn;
    snapshot.number = index + 1;
    snapshot.reported_at = record.reported_at;
    Some(snapshot)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crossbeam_channel::{Receiver, bounded, unbounded};
    use qn_pipeline::realtime::ChangeKind;
    use serde_json::json;

    use super::*;
    use crate::config::ConfigCommand;
    use crate::discord::embed::tests::{T0, auto_event};
    use crate::discord::mock::MockDiscord;
    use crate::service::{EngineConfig, ManualClock};
    use crate::shared::{ClockSpec, SharedState};

    const TOKEN: &str = "GlueT0ken-secret_value";

    fn url(id: u64) -> String {
        format!("https://discord.com/api/webhooks/{id}/{TOKEN}")
    }

    struct Rig {
        actor: Actor,
        events: Receiver<EngineEvent>,
        mock: MockDiscord,
        dir: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.actor.discord_shutdown();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// An engine with one webhook (`min_magnitude`) posting to a mock.
    fn rig(name: &str, offline: bool, min_magnitude: f64) -> Rig {
        let mock = MockDiscord::start();
        let shared = SharedState::in_memory(ClockSpec::System).expect("shared state");
        let patch = json!({
            "webhooks": [{ "label": "主頻道", "url": url(7), "min_magnitude": min_magnitude }],
        });
        shared
            .config
            .apply(ConfigCommand::Set {
                section: "discord".into(),
                patch: patch.as_object().cloned().expect("object"),
                base_revision: None,
            })
            .expect("discord settings");
        let dir = std::env::temp_dir().join(format!(
            "qn-discord-glue-{name}-{}-{}",
            std::process::id(),
            qn_core::time::now().to_bits()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let (events, rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let actor = Actor::new(
            EngineConfig {
                shared: Some(shared),
                discord_api_base: Some(mock.base.clone()),
                events_dir: Some(dir.clone()),
                offline,
                ..EngineConfig::default()
            },
            Arc::new(ManualClock::new(T0 + 300.0)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        Rig {
            actor,
            events: rx,
            mock,
            dir,
        }
    }

    /// The change that issued report `n` (1-based) of an event whose
    /// reports have these kinds and headline (ML) magnitudes.
    fn change(reports: &[(ReportKind, f64)], n: usize) -> EventChange {
        let base = auto_event();
        let mut auto = base.clone();
        auto.revisions = reports[..n]
            .iter()
            .enumerate()
            .map(|(i, &(kind, value))| {
                let mut record = base.revisions[0].clone();
                record.kind = kind;
                record.revision = i as u32 + 1;
                record.reported_at = T0 + 20.0 + 30.0 * i as f64;
                record.magnitudes[0].value = value;
                record.magnitudes[1].value = value - 0.2;
                record
            })
            .collect();
        let (kind, last) = (reports[n - 1].0, auto.revisions[n - 1].clone());
        auto.revision = n as u32;
        auto.updated_at = last.reported_at;
        auto.status = match kind {
            ReportKind::Final => EventStatus::Final,
            ReportKind::Withdrawn => EventStatus::Withdrawn,
            _ => EventStatus::Open,
        };
        auto.event.magnitudes = last.magnitudes.clone();
        EventChange {
            kind: match kind {
                ReportKind::Initial => ChangeKind::Created,
                ReportKind::Update => ChangeKind::Updated,
                ReportKind::Final => ChangeKind::Finalized,
                ReportKind::Withdrawn => ChangeKind::Withdrawn,
            },
            event: auto,
        }
    }

    const CROSSING: [(ReportKind, f64); 4] = [
        (ReportKind::Initial, 2.5),
        (ReportKind::Update, 2.8),
        (ReportKind::Update, 3.4),
        (ReportKind::Final, 2.9),
    ];

    fn problems(events: &Receiver<EngineEvent>) -> Vec<String> {
        events
            .try_iter()
            .filter_map(|e| match e {
                EngineEvent::Problem { message } => Some(message),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_live_monitor_posts_from_the_first_report_that_qualifies() {
        let mut rig = rig("live", false, 3.0);
        rig.actor.discord_startup();
        for n in 1..=CROSSING.len() {
            rig.actor.monitor_changes(false, &[change(&CROSSING, n)]);
        }
        let requests = rig.mock.wait_for(2);
        let titles: Vec<String> = requests.iter().map(|r| r.title()).collect();
        assert!(titles[0].starts_with("第 3 報｜M 3.4 花蓮縣"), "{titles:?}");
        assert!(titles[1].starts_with("最終報｜M 2.9 花蓮縣"), "{titles:?}");
        assert!(requests.iter().all(|r| r.method == "POST"));
        assert_eq!(requests[0].path, format!("/api/webhooks/7/{TOKEN}"));
        // Each with its report image.
        for r in &requests {
            let png = r.file().expect("the report image").data;
            assert!(png.starts_with(b"\x89PNG"), "not a PNG");
            assert_eq!(
                r.payload()["embeds"][0]["image"]["url"],
                "attachment://report.png"
            );
        }
        // The same report again (a rebuild) is not sent twice.
        rig.actor.monitor_changes(false, &[change(&CROSSING, 4)]);
        rig.actor.discord_shutdown();
        assert_eq!(rig.mock.requests().len(), 2);
        // The message ledger is beside the automatic events.
        assert!(
            rig.dir
                .join("auto")
                .join(crate::discord::ledger::LEDGER_FILE)
                .is_file()
        );
        for message in problems(&rig.events) {
            assert!(!message.contains(TOKEN), "{message}");
        }
    }

    /// "new" mode: the withdrawal is a new message, and the earlier message
    /// is edited to the withdrawn style with the withdrawal's image (its
    /// badge 已撤銷, stamped).
    #[test]
    fn a_withdrawal_restyles_the_earlier_messages_with_its_image() {
        const REPORTS: [(ReportKind, f64); 2] =
            [(ReportKind::Initial, 4.1), (ReportKind::Withdrawn, 4.1)];
        let mut rig = rig("withdraw", false, 3.0);
        rig.actor.discord_startup();
        for n in 1..=REPORTS.len() {
            rig.actor.monitor_changes(false, &[change(&REPORTS, n)]);
        }
        let requests = rig.mock.wait_for(3);
        let methods: Vec<&str> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["POST", "POST", "PATCH"]);
        assert!(requests[0].title().starts_with("第 1 報｜M 4.1"));
        assert!(requests[1].title().starts_with("已撤銷｜~~M 4.1"));
        assert_eq!(requests[2].edited().as_deref(), Some("1001"));
        assert!(requests[2].title().starts_with("已撤銷｜~~M 4.1"));
        let first = requests[0].file().expect("the first report's image").data;
        let withdrawal = requests[1].file().expect("the withdrawal's image").data;
        let edited = requests[2].file().expect("the edited message's image").data;
        assert_ne!(
            first, withdrawal,
            "the withdrawal's image has its own badge"
        );
        assert_eq!(edited, withdrawal);
        assert_eq!(
            requests[2].payload()["attachments"],
            json!([{ "id": 0, "filename": "report.png" }])
        );
    }

    #[test]
    fn below_the_threshold_nothing_is_sent() {
        let mut rig = rig("below", false, 5.0);
        rig.actor.discord_startup();
        for n in 1..=CROSSING.len() {
            rig.actor.monitor_changes(false, &[change(&CROSSING, n)]);
        }
        assert!(rig.actor.discord.worker.is_none(), "no worker was needed");
        assert!(rig.mock.requests().is_empty());
    }

    #[test]
    fn a_replay_never_sends() {
        let mut rig = rig("replay", false, 0.0);
        rig.actor.discord_startup();
        let settings = rig.actor.monitor.settings.clone();
        rig.actor.monitor.replay = Some(crate::monitor::new_replay(
            1,
            &settings,
            Vec::new(),
            (T0, T0 + 600.0, 1.0),
        ));
        for n in 1..=CROSSING.len() {
            rig.actor.monitor_changes(true, &[change(&CROSSING, n)]);
        }
        // The replay took the changes: it wrote the event.
        let written = std::fs::read_dir(rig.dir.join("auto").join("replay"))
            .expect("the replay's folder")
            .count();
        assert_eq!(written, 1);
        assert!(rig.actor.discord.worker.is_none());
        assert!(rig.mock.requests().is_empty());
    }

    #[test]
    fn an_offline_engine_never_sends() {
        let mut rig = rig("offline", true, 0.0);
        rig.actor.discord_startup();
        assert!(!rig.actor.discord.started);
        for n in 1..=CROSSING.len() {
            rig.actor.monitor_changes(false, &[change(&CROSSING, n)]);
        }
        let (reply, answer) = bounded(1);
        rig.actor.discord_test(DiscordTarget::Index(0), reply);
        assert!(answer.recv().expect("answer").is_err());
        assert!(rig.actor.discord.worker.is_none());
        assert!(rig.mock.requests().is_empty());
    }

    #[test]
    fn a_test_message_goes_to_a_saved_webhook_or_a_typed_url() {
        let mut rig = rig("test", false, 3.0);
        rig.actor.discord_startup();
        let ask = |actor: &mut Actor, target: DiscordTarget| {
            let (reply, answer) = bounded(1);
            actor.discord_test(target, reply);
            answer
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("answer")
        };
        // No automatic event yet: made-up values.
        assert_eq!(ask(&mut rig.actor, DiscordTarget::Index(0)), Ok(()));
        let first = rig.mock.wait_for(1);
        assert!(
            first[0].title().starts_with("測試訊息"),
            "{}",
            first[0].title()
        );
        assert_eq!(first[0].path, format!("/api/webhooks/7/{TOKEN}"));
        // From the latest automatic event, to a URL not saved. (The track
        // copies its events from the live monitor, which these tests do
        // not run.)
        rig.actor
            .monitor
            .live
            .events
            .push(change(&CROSSING, 1).event);
        assert_eq!(ask(&mut rig.actor, DiscordTarget::Url(url(99))), Ok(()));
        let second = rig.mock.wait_for(2);
        assert_eq!(second[1].path, format!("/api/webhooks/99/{TOKEN}"));
        let embed = &second[1].payload()["embeds"][0];
        assert!(embed.to_string().contains("20261221060305.00"), "{embed}");
        // Errors are text for the user, the token never in them.
        for (target, wants) in [
            (DiscordTarget::Index(3), "no webhook 3"),
            (
                DiscordTarget::Url(format!("https://example.com/api/webhooks/1/{TOKEN}")),
                "Discord webhook URL",
            ),
        ] {
            let err = ask(&mut rig.actor, target).expect_err("refused");
            assert!(err.contains(wants), "{err}");
            assert!(!err.contains(TOKEN), "{err}");
        }
        rig.mock.script(vec![crate::discord::mock::Answer::new(
            404,
            r#"{"message": "Unknown Webhook", "code": 10015}"#,
        )]);
        let err = ask(&mut rig.actor, DiscordTarget::Index(0)).expect_err("gone");
        assert!(
            err.contains("404") && err.contains("…/webhooks/7/****"),
            "{err}"
        );
        assert!(!err.contains(TOKEN), "{err}");
        assert_eq!(rig.mock.requests().len(), 3);
    }
}
