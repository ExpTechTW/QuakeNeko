//! Native Rust alert sound playback via `rodio` (modeled after TREM-Lite).
//!
//! All sound playback runs on a dedicated audio thread in the Rust process
//! rather than inside the WebView, so:
//! - macOS WKWebView autoplay / user-gesture suspension never mutes background alerts;
//! - OBS window capture and background/minimized playback work reliably;
//! - system default output device switches (e.g. headphones plugged/unplugged)
//!   reopen the stream automatically.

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
}

struct AudioWorker {
    output: Option<Output>,
    pending: Option<SoundKind>,
    generation: u64,
    last_open: Option<Instant>,
    reopen_at: Option<Instant>,
    lost: Weak<Sender<AudioCommand>>,
}

impl AudioWorker {
    fn new(lost: Weak<Sender<AudioCommand>>) -> Self {
        Self {
            output: None,
            pending: None,
            generation: 0,
            last_open: None,
            reopen_at: None,
            lost,
        }
    }

    fn open(&mut self) -> bool {
        self.generation += 1;
        self.last_open = Some(Instant::now());
        self.reopen_at = None;
        match open_default_output(self.generation, self.lost.clone()) {
            Ok(stream) => {
                let config = stream.config();
                log::info!(
                    "audio: opened default output ({} Hz, {} ch)",
                    config.sample_rate(),
                    config.channel_count()
                );
                let mixer = stream.mixer().clone();
                self.output = Some(Output::new(mixer, stream));
                if let Some(kind) = self.pending.take()
                    && let Some(out) = self.output.as_mut()
                {
                    out.play(kind);
                }
                true
            }
            Err(err) => {
                log::warn!("audio: failed to open default output: {err}");
                self.pending = None;
                false
            }
        }
    }

    fn handle(&mut self, cmd: AudioCommand) {
        match cmd {
            AudioCommand::Play(kind) => {
                if self.output.is_none() && self.reopen_at.is_none() {
                    let can_retry = self.last_open.is_none_or(|at| at.elapsed() >= RETRY_GAP);
                    if !can_retry || !self.open() {
                        return;
                    }
                }
                if let Some(out) = self.output.as_mut() {
                    out.play(kind);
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
                let now = Instant::now();
                self.reopen_at = Some(self.last_open.map_or(now, |at| (at + REOPEN_GAP).max(now)));
            }
        }
    }

    fn reopen_if_due(&mut self) {
        if let Some(at) = self.reopen_at
            && Instant::now() >= at
        {
            self.open();
        }
    }
}

fn run_audio_thread(rx: Receiver<AudioCommand>, lost: Weak<Sender<AudioCommand>>) {
    let mut worker = AudioWorker::new(lost);
    // Lazily open on first play so headless/test startup never touches audio hardware unnecessarily.
    loop {
        let cmd = match worker.reopen_at {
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
        if let Some(cmd) = cmd {
            worker.handle(cmd);
        }
        worker.reopen_if_due();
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
