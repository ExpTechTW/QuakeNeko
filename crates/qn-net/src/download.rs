//! Downloads of whole files that can be watched and stopped.

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::fdsn::USER_AGENT;

/// Bytes between two looks at the stop flag.
const PIECE: usize = 64 * 1024;
/// Longest server message kept in an error.
const MAX_MESSAGE: usize = 300;
/// A download ends when not a byte came for this long.
pub(crate) const SILENCE: Duration = Duration::from_secs(20);

/// Why a download failed.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub(crate) struct Failure {
    pub message: String,
    /// Another attempt may succeed.
    pub again: bool,
    /// There was no connection, or it broke off or fell silent.
    pub lost: bool,
}

/// A client that gives up when nothing comes for `silence`.
pub(crate) fn agent(silence: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(silence))
        .timeout_global(Some(Duration::from_secs(300)))
        .user_agent(USER_AGENT)
        .http_status_as_error(false)
        .build()
        .into()
}

/// The body of `url`, at most `most` bytes. `done` gets the bytes that are there;
/// `stop` is looked at between reads.
pub(crate) fn get(
    agent: &ureq::Agent,
    url: &str,
    most: u64,
    done: &mut dyn FnMut(u64),
    stop: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    let failure = |message: String, again: bool| Failure {
        message,
        again,
        lost: false,
    };
    let lost = |message: String| Failure {
        message,
        again: true,
        lost: true,
    };
    done(0);
    let response = agent.get(url).call().map_err(|e| lost(e.to_string()))?;
    let status = response.status().as_u16();
    let mut reader = response.into_body().into_reader();
    if status != 200 {
        let mut text = Vec::new();
        // The status says enough when the message cannot be read.
        let _ = reader.take(MAX_MESSAGE as u64).read_to_end(&mut text);
        let text = String::from_utf8_lossy(&text);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let again = status >= 500 || status == 429;
        return Err(failure(format!("HTTP {status}: {text}"), again));
    }
    let mut body = Vec::new();
    let mut piece = vec![0; PIECE];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(failure("stopped".into(), false));
        }
        let n = reader.read(&mut piece).map_err(|e| lost(e.to_string()))?;
        if n == 0 {
            return Ok(body);
        }
        body.extend_from_slice(&piece[..n]);
        if body.len() as u64 > most {
            return Err(failure(format!("more than {most} bytes"), false));
        }
        done(body.len() as u64);
    }
}

/// Writes a file so that it is there as a whole or not at all.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let part = path.with_extension(format!("{}-{count}.part", std::process::id()));
    let written = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path));
    if written.is_err() {
        // Nothing can be done about a part that cannot be removed either.
        let _ = std::fs::remove_file(&part);
    }
    written
}
