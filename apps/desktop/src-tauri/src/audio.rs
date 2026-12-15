//! Native Rust alert sound playback via `rodio` (modeled after TREM-Lite).
//!
//! All sound playback runs on a dedicated audio thread in the Rust process
//! rather than inside the WebView, so:
//! - macOS WKWebView autoplay / user-gesture suspension never mutes background alerts;
//! - OBS window capture and background/minimized playback work reliably;
//! - system default output device switches (e.g. headphones plugged/unplugged)
//!   reopen the stream automatically.
//!
//! The output opens on the first sound and closes after [`IDLE_CLOSE`] with
//! nothing played, so CoreAudio does not keep mixing silence for an app that
//! chimes a few times a day. The next sound opens it again.

use std::error::Error as _;
use std::num::NonZero;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rodio::buffer::SamplesBuffer;
use rodio::mixer::Mixer;
use rodio::{
    CpalError, CpalErrorKind, DeviceSinkBuilder, DeviceSinkError, MixerDeviceSink, Player,
};

const SAMPLE_RATE: u32 = 48_000;
const REOPEN_GAP: Duration = Duration::from_millis(500);
const RETRY_GAP: Duration = Duration::from_secs(1);
/// How long the output stays open after the last sound (or open) before it closes.
const IDLE_CLOSE: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundKind {
    /// Alert chime for earthquakes at or above the notification threshold (or test button).
    Alert,
    /// Softer chime for newly located live automatic events below the threshold.
    Detected,
}

impl SoundKind {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("detected") => Self::Detected,
            _ => Self::Alert,
        }
    }
}

enum AudioCommand {
    Play(SoundKind),
    OutputLost { generation: u64, error: String },
}

/// Handle stored in Tauri state; forwards playback requests to the dedicated audio thread.
#[derive(Clone)]
pub struct AudioEngine {
    tx: Arc<Sender<AudioCommand>>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<AudioCommand>();
        let tx = Arc::new(tx);
        let lost = Arc::downgrade(&tx);
        thread::Builder::new()
            .name("qn-audio".into())
            .spawn(move || run_audio_thread(rx, lost))
            .expect("failed to spawn qn-audio thread");
        Self { tx }
    }

    pub fn play(&self, kind: SoundKind) {
        let _ = self.tx.send(AudioCommand::Play(kind));
    }
}

/// Opens the default output device. The app's is [`Rodio`]; tests count opens.
trait Device {
    type Output: Playback;
    /// `generation` tags the stream's errors, so a loss reported by an old
    /// stream is ignored.
    fn open(&mut self, generation: u64) -> Result<Self::Output, String>;
}

/// An open output. Dropping it closes the device.
trait Playback {
    fn play(&mut self, kind: SoundKind);
    /// Whether a sound is still playing.
    fn busy(&mut self) -> bool;
}

/// The system default output through `rodio`.
struct Rodio {
    lost: Weak<Sender<AudioCommand>>,
}

impl Device for Rodio {
    type Output = Output;

    fn open(&mut self, generation: u64) -> Result<Output, String> {
        let stream = open_default_output(generation, self.lost.clone())?;
        let config = stream.config();
        log::info!(
            "audio: opened default output ({} Hz, {} ch)",
            config.sample_rate(),
            config.channel_count()
        );
        let mixer = stream.mixer().clone();
        Ok(Output::new(mixer, stream))
    }
}

struct Output {
    players: Vec<Player>,
    mixer: Mixer,
    /// Declared last so players drop before the audio stream closes.
    _stream: MixerDeviceSink,
}

impl Output {
    fn new(mixer: Mixer, stream: MixerDeviceSink) -> Self {
        Self {
            players: Vec::new(),
            mixer,
            _stream: stream,
        }
    }
}

impl Playback for Output {
    fn play(&mut self, kind: SoundKind) {
        self.players.retain(|p| !p.empty());
        let player = Player::connect_new(&self.mixer);
        let pcm = synthesize_chime(kind);
        let source = SamplesBuffer::new(
            NonZero::new(1).expect("mono channel"),
            NonZero::new(SAMPLE_RATE).expect("sample rate"),
            pcm,
        );
        player.append(source);
        self.players.push(player);
    }

    fn busy(&mut self) -> bool {
        self.players.retain(|p| !p.empty());
        !self.players.is_empty()
    }
}

/// The audio thread's state. Every method takes the time it runs at, so
/// tests drive it without waiting.
struct AudioWorker<D: Device> {
    device: D,
    output: Option<D::Output>,
    pending: Option<SoundKind>,
    generation: u64,
    last_open: Option<Instant>,
    /// When the last open failed. Another try waits [`RETRY_GAP`].
    failed_at: Option<Instant>,
    reopen_at: Option<Instant>,
    /// When the open output closes unless another sound plays first.
    close_at: Option<Instant>,
}

impl<D: Device> AudioWorker<D> {
    fn new(device: D) -> Self {
        Self {
            device,
            output: None,
            pending: None,
            generation: 0,
            last_open: None,
            failed_at: None,
            reopen_at: None,
            close_at: None,
        }
    }

    fn open(&mut self, now: Instant) -> bool {
        self.generation += 1;
        self.last_open = Some(now);
        self.reopen_at = None;
        match self.device.open(self.generation) {
            Ok(output) => {
                self.output = Some(output);
                self.failed_at = None;
                // A reopen after a lost device keeps the idle time it had.
                self.close_at.get_or_insert(now + IDLE_CLOSE);
                if let Some(kind) = self.pending.take() {
                    self.play_now(kind, now);
                }
                true
            }
            Err(err) => {
                log::warn!("audio: failed to open default output: {err}");
                self.pending = None;
                self.failed_at = Some(now);
                false
            }
        }
    }

    fn play_now(&mut self, kind: SoundKind, now: Instant) {
        if let Some(out) = self.output.as_mut() {
            out.play(kind);
            self.close_at = Some(now + IDLE_CLOSE);
        }
    }

    fn handle(&mut self, cmd: AudioCommand, now: Instant) {
        match cmd {
            AudioCommand::Play(kind) => {
                if self.output.is_none() && self.reopen_at.is_none() {
                    let can_retry = self
                        .failed_at
                        .is_none_or(|at| now.saturating_duration_since(at) >= RETRY_GAP);
                    if !can_retry || !self.open(now) {
                        return;
                    }
                }
                if self.output.is_some() {
                    self.play_now(kind, now);
                } else {
                    self.pending = Some(kind);
                }
            }
            AudioCommand::OutputLost { generation, error } => {
                if generation != self.generation || self.output.is_none() {
                    return;
                }
                log::warn!("audio: output lost ({error}); reopening default device");
                self.output = None;
                self.reopen_at = Some(self.last_open.map_or(now, |at| (at + REOPEN_GAP).max(now)));
            }
        }
    }

    /// Reopens a lost output that is due, and closes one idle for [`IDLE_CLOSE`].
    fn poll(&mut self, now: Instant) {
        if let Some(at) = self.reopen_at
            && now >= at
        {
            // A device that went away after its idle time is not worth
            // reopening; the next sound opens one.
            if self.pending.is_some() || self.close_at.is_some_and(|close| now < close) {
                self.open(now);
            } else {
                self.reopen_at = None;
                self.close_at = None;
            }
        }
        if let Some(at) = self.close_at
            && now >= at
            && let Some(out) = self.output.as_mut()
        {
            if out.busy() {
                self.close_at = Some(now + IDLE_CLOSE);
            } else {
                self.output = None;
                self.close_at = None;
                log::info!("audio: closed idle output");
            }
        }
    }

    /// The next time [`Self::poll`] has work: a reopen, or closing the open output.
    fn deadline(&self) -> Option<Instant> {
        let close = self.close_at.filter(|_| self.output.is_some());
        match (self.reopen_at, close) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

fn run_audio_thread(rx: Receiver<AudioCommand>, lost: Weak<Sender<AudioCommand>>) {
    let mut worker = AudioWorker::new(Rodio { lost });
    // Lazily open on first play so headless/test startup never touches audio hardware unnecessarily.
    loop {
        let cmd = match worker.deadline() {
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(cmd) => Some(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => return,
            },
        };
        let now = Instant::now();
        if let Some(cmd) = cmd {
            worker.handle(cmd, now);
        }
        worker.poll(now);
    }
}

fn open_default_output(
    generation: u64,
    lost: Weak<Sender<AudioCommand>>,
) -> Result<MixerDeviceSink, String> {
    let on_error = move |err: CpalError| match err.kind() {
        CpalErrorKind::DeviceChanged => {
            log::info!("audio: system default output changed, stream followed");
        }
        CpalErrorKind::Xrun | CpalErrorKind::RealtimeDenied => {}
        _ => {
            if let Some(tx) = lost.upgrade() {
                let _ = tx.send(AudioCommand::OutputLost {
                    generation,
                    error: err.to_string(),
                });
            }
        }
    };
    let mut stream = DeviceSinkBuilder::from_default_device()
        .and_then(|builder| {
            builder
                .with_error_callback(on_error)
                .open_sink_or_fallback()
        })
        .map_err(|e| describe_sink_error(&e))?;
    stream.log_on_drop(false);
    Ok(stream)
}

fn describe_sink_error(e: &DeviceSinkError) -> String {
    match e.source() {
        Some(inner) => format!("{e}: {inner}"),
        None => e.to_string(),
    }
}

/// Synthesizes a crisp, warm harmonic chime into 48 kHz mono PCM samples.
fn synthesize_chime(kind: SoundKind) -> Vec<f32> {
    let (notes, total_s): (&[(f32, f32, f32, f32)], f32) = match kind {
        // Alert: bright ascending two-tone bell chime (A5 -> E6), ~0.46 s
        SoundKind::Alert => (
            &[(880.0, 0.00, 0.22, 0.34), (1318.51, 0.14, 0.30, 0.36)],
            0.46,
        ),
        // Detected: softer notification ping (E5 -> A5), ~0.34 s
        SoundKind::Detected => (
            &[(659.25, 0.00, 0.16, 0.20), (880.0, 0.10, 0.22, 0.22)],
            0.34,
        ),
    };

    let len = (total_s * SAMPLE_RATE as f32).ceil() as usize;
    let mut pcm = vec![0.0_f32; len];
    let tau = std::f32::consts::TAU;
    for &(hz, start_s, dur_s, amp) in notes {
        let i0 = (start_s * SAMPLE_RATE as f32).round() as usize;
        let count = (dur_s * SAMPLE_RATE as f32).round() as usize;
        for k in 0..count {
            let idx = i0 + k;
            if idx >= len {
                break;
            }
            let t = k as f32 / SAMPLE_RATE as f32;
            let attack = (t / 0.008).min(1.0);
            let decay = (-t * (4.8 / dur_s)).exp();
            let release = ((dur_s - t) / 0.02).clamp(0.0, 1.0);
            let env = attack * decay * release;
            // Fundamental + soft 2nd harmonic gives a clean bell timbre.
            let wave = (tau * hz * t).sin() + 0.18 * (tau * hz * 2.0 * t).sin();
            pcm[idx] = (pcm[idx] + wave * amp * env).clamp(-0.95, 0.95);
        }
    }
    pcm
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct DeviceLog {
        opens: usize,
        closes: usize,
        plays: Vec<SoundKind>,
        busy: bool,
        fail: bool,
    }

    /// A device that records what the worker does with it.
    struct FakeDevice(Arc<Mutex<DeviceLog>>);

    struct FakeOutput(Arc<Mutex<DeviceLog>>);

    impl Device for FakeDevice {
        type Output = FakeOutput;

        fn open(&mut self, _generation: u64) -> Result<FakeOutput, String> {
            let mut log = self.0.lock().unwrap();
            log.opens += 1;
            if log.fail {
                return Err("no device".into());
            }
            Ok(FakeOutput(Arc::clone(&self.0)))
        }
    }

    impl Playback for FakeOutput {
        fn play(&mut self, kind: SoundKind) {
            self.0.lock().unwrap().plays.push(kind);
        }

        fn busy(&mut self) -> bool {
            self.0.lock().unwrap().busy
        }
    }

    impl Drop for FakeOutput {
        fn drop(&mut self) {
            self.0.lock().unwrap().closes += 1;
        }
    }

    fn worker() -> (AudioWorker<FakeDevice>, Arc<Mutex<DeviceLog>>) {
        let log = Arc::new(Mutex::new(DeviceLog::default()));
        (AudioWorker::new(FakeDevice(Arc::clone(&log))), log)
    }

    fn counts(log: &Mutex<DeviceLog>) -> (usize, usize, usize) {
        let log = log.lock().unwrap();
        (log.opens, log.closes, log.plays.len())
    }

    #[test]
    fn the_output_closes_after_idle_and_reopens_on_play() {
        let (mut worker, log) = worker();
        let t0 = Instant::now();
        assert_eq!(worker.deadline(), None, "nothing is open before a sound");
        worker.handle(AudioCommand::Play(SoundKind::Alert), t0);
        assert_eq!(
            counts(&log),
            (1, 0, 1),
            "the first sound opens and plays at once"
        );
        assert_eq!(worker.deadline(), Some(t0 + IDLE_CLOSE));

        worker.poll(t0 + IDLE_CLOSE - Duration::from_millis(1));
        assert_eq!(
            counts(&log),
            (1, 0, 1),
            "still open just before the idle time"
        );
        worker.poll(t0 + IDLE_CLOSE);
        assert_eq!(counts(&log), (1, 1, 1), "closed after the idle time");
        assert_eq!(
            worker.deadline(),
            None,
            "a closed output waits for the next sound"
        );

        let later = t0 + IDLE_CLOSE + Duration::from_millis(10);
        worker.handle(AudioCommand::Play(SoundKind::Detected), later);
        assert_eq!(
            counts(&log),
            (2, 1, 2),
            "the next sound reopens and plays at once"
        );
        assert_eq!(
            log.lock().unwrap().plays,
            vec![SoundKind::Alert, SoundKind::Detected]
        );
        assert_eq!(worker.deadline(), Some(later + IDLE_CLOSE));
    }

    #[test]
    fn each_sound_restarts_the_idle_time() {
        let (mut worker, log) = worker();
        let t0 = Instant::now();
        worker.handle(AudioCommand::Play(SoundKind::Alert), t0);
        let second = t0 + Duration::from_secs(30);
        worker.handle(AudioCommand::Play(SoundKind::Detected), second);
        worker.poll(t0 + IDLE_CLOSE);
        assert_eq!(
            counts(&log),
            (1, 0, 2),
            "one open for both sounds, still open"
        );
        worker.poll(second + IDLE_CLOSE);
        assert_eq!(counts(&log), (1, 1, 2));
    }

    #[test]
    fn a_sound_still_playing_keeps_the_output_open() {
        let (mut worker, log) = worker();
        let t0 = Instant::now();
        worker.handle(AudioCommand::Play(SoundKind::Alert), t0);
        log.lock().unwrap().busy = true;
        worker.poll(t0 + IDLE_CLOSE);
        assert_eq!(counts(&log), (1, 0, 1));
        log.lock().unwrap().busy = false;
        worker.poll(t0 + IDLE_CLOSE + IDLE_CLOSE);
        assert_eq!(counts(&log), (1, 1, 1));
    }

    #[test]
    fn a_lost_output_reopens_only_while_it_is_in_use() {
        let (mut worker, log) = worker();
        let t0 = Instant::now();
        worker.handle(AudioCommand::Play(SoundKind::Alert), t0);
        let lost = t0 + Duration::from_millis(100);
        worker.handle(
            AudioCommand::OutputLost {
                generation: 1,
                error: "unplugged".into(),
            },
            lost,
        );
        assert_eq!(counts(&log), (1, 1, 1));
        worker.poll(lost);
        assert_eq!(counts(&log), (1, 1, 1), "reopening waits out the gap");
        assert_eq!(worker.deadline(), Some(t0 + REOPEN_GAP));
        worker.poll(t0 + REOPEN_GAP);
        assert_eq!(
            counts(&log),
            (2, 1, 1),
            "reopened on the new default device"
        );
        worker.poll(t0 + IDLE_CLOSE);
        assert_eq!(counts(&log), (2, 2, 1), "and closed at the same idle time");

        // Lost again near the end of the idle time: not reopened.
        worker.handle(AudioCommand::Play(SoundKind::Alert), t0 + IDLE_CLOSE);
        let late = t0 + IDLE_CLOSE + IDLE_CLOSE - Duration::from_millis(100);
        worker.handle(
            AudioCommand::OutputLost {
                generation: 3,
                error: "unplugged".into(),
            },
            late,
        );
        worker.poll(late + REOPEN_GAP);
        assert_eq!(counts(&log), (3, 3, 2));
        assert_eq!(worker.deadline(), None);
    }

    #[test]
    fn a_failed_open_waits_before_trying_again() {
        let (mut worker, log) = worker();
        log.lock().unwrap().fail = true;
        let t0 = Instant::now();
        worker.handle(AudioCommand::Play(SoundKind::Alert), t0);
        worker.handle(
            AudioCommand::Play(SoundKind::Alert),
            t0 + Duration::from_millis(500),
        );
        assert_eq!(counts(&log), (1, 0, 0));
        log.lock().unwrap().fail = false;
        worker.handle(AudioCommand::Play(SoundKind::Alert), t0 + RETRY_GAP);
        assert_eq!(counts(&log), (2, 0, 1));
    }

    #[test]
    fn synthesized_chimes_are_non_empty_and_bounded() {
        for kind in [SoundKind::Alert, SoundKind::Detected] {
            let pcm = synthesize_chime(kind);
            assert!(pcm.len() > 10_000);
            let peak = pcm.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
            assert!(peak > 0.1 && peak <= 0.95, "unexpected peak {peak}");
        }
    }
}
