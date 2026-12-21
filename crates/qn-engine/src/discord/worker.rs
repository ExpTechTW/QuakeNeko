//! The Discord worker thread: a queue in front of the [`Courier`], so the
//! engine's actor never waits for Discord.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, Sender, unbounded};

use super::courier::{Courier, ReportJob, TestJob};
use super::settings::DiscordSettings;

/// What the actor hands the worker.
pub(crate) enum WorkerMsg {
    Settings(DiscordSettings),
    Report(Arc<ReportJob>),
    /// A test message; the reply is the result for the user.
    Test(Box<TestJob>, Sender<Result<(), String>>),
}

/// The running worker. [`Worker::shutdown`] stops it.
pub(crate) struct Worker {
    tx: Option<Sender<WorkerMsg>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// A sleep that ends early once `stop` is set.
pub(crate) fn interruptible_sleep(stop: Arc<AtomicBool>) -> impl FnMut(Duration) + Send + 'static {
    move |wait| {
        let end = Instant::now() + wait;
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now >= end {
                return;
            }
            std::thread::sleep((end - now).min(Duration::from_millis(100)));
        }
    }
}

impl Worker {
    /// Starts the thread around `courier`, which stops retrying once `stop`
    /// is set ([`Courier::with_stop`]).
    pub(crate) fn spawn(courier: Courier, stop: Arc<AtomicBool>) -> std::io::Result<Worker> {
        let (tx, rx) = unbounded::<WorkerMsg>();
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("qn-discord".into())
            .spawn(move || run(courier, rx, flag))?;
        Ok(Worker {
            tx: Some(tx),
            stop,
            thread: Some(thread),
        })
    }

    /// Queues `msg`; gives it back when the thread has ended.
    pub(crate) fn send(&self, msg: WorkerMsg) -> Result<(), WorkerMsg> {
        match &self.tx {
            Some(tx) => tx.send(msg).map_err(|err| err.into_inner()),
            None => Err(msg),
        }
    }

    /// Stops the thread: what waits is dropped. Joins it when it ends
    /// within 2 s (a request under way may take longer; it is then left to
    /// end by itself).
    pub(crate) fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.tx = None;
        let Some(thread) = self.thread.take() else {
            return;
        };
        let start = Instant::now();
        while !thread.is_finished() && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(mut courier: Courier, rx: crossbeam_channel::Receiver<WorkerMsg>, stop: Arc<AtomicBool>) {
    let start = Instant::now();
    let now = || start.elapsed().as_secs_f64();
    while !stop.load(Ordering::Relaxed) {
        let msg = match courier.next_due() {
            Some(due) => {
                let wait = Duration::from_secs_f64((due - now()).max(0.0));
                match rx.recv_timeout(wait) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(msg) => Some(msg),
                Err(_) => break,
            },
        };
        match msg {
            Some(WorkerMsg::Settings(settings)) => courier.set_settings(settings),
            Some(WorkerMsg::Report(job)) => courier.submit(now(), job),
            Some(WorkerMsg::Test(job, reply)) => {
                let _ = reply.send(courier.test(*job));
            }
            None => {}
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        courier.flush_due(now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::embed::tests::snapshot;
    use crate::discord::http::Http;
    use crate::discord::mock::MockDiscord;
    use crate::discord::router::Target;
    use crate::discord::settings::{ImageTheme, UpdateMode};
    use qn_pipeline::realtime::ReportKind;

    #[test]
    fn the_worker_delivers_in_order_and_answers_tests() {
        let mock = MockDiscord::start();
        let stop = Arc::new(AtomicBool::new(false));
        let courier = Courier::new(
            Http::new(Some(mock.base.clone())),
            DiscordSettings::default(),
        )
        .with_stop(stop.clone())
        .with_sleep(interruptible_sleep(stop.clone()));
        let mut worker = Worker::spawn(courier, stop).expect("thread");
        let url = "https://discord.com/api/webhooks/7/tok".to_owned();
        let target = Target {
            key: "7".into(),
            url: url.clone(),
            name: "x".into(),
            mode: UpdateMode::New,
        };
        for (kind, n) in [(ReportKind::Initial, 1), (ReportKind::Withdrawn, 2)] {
            assert!(
                worker
                    .send(WorkerMsg::Report(ReportJob::new(
                        snapshot(kind, n, 4.0),
                        None,
                        ImageTheme::Dark,
                        vec![target.clone()],
                    )))
                    .is_ok()
            );
        }
        let (reply, answer) = crossbeam_channel::bounded(1);
        let test = TestJob {
            url,
            snapshot: snapshot(ReportKind::Initial, 1, 4.0).into_test(0.0),
            image: None,
            theme: ImageTheme::Dark,
        };
        assert!(worker.send(WorkerMsg::Test(Box::new(test), reply)).is_ok());
        assert_eq!(
            answer
                .recv_timeout(Duration::from_secs(10))
                .expect("answer"),
            Ok(())
        );
        let methods: Vec<String> = mock.wait_for(4).iter().map(|r| r.method.clone()).collect();
        assert_eq!(methods, ["POST", "POST", "PATCH", "POST"]);
        worker.shutdown();
        assert!(
            worker
                .send(WorkerMsg::Settings(DiscordSettings::default()))
                .is_err()
        );
    }

    #[test]
    fn a_stopped_sleep_ends_at_once() {
        let stop = Arc::new(AtomicBool::new(true));
        let mut sleep = interruptible_sleep(stop);
        let start = Instant::now();
        sleep(Duration::from_secs(30));
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
