//! Scripted backend for UI tests. It lives under `tests/` so the shipped binary
//! has no fake data source.

use std::sync::Arc;

use parking_lot::Mutex;
use quakeneko::backend::{Backend, Command, Message};

/// Records commands and returns messages the test queues.
#[derive(Clone, Default)]
pub struct NullBackend {
    sent: Arc<Mutex<Vec<Command>>>,
    queued: Arc<Mutex<Vec<Message>>>,
}

impl NullBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sent(&self) -> Vec<Command> {
        self.sent.lock().clone()
    }

    pub fn take_sent(&self) -> Vec<Command> {
        std::mem::take(&mut *self.sent.lock())
    }

    pub fn push(&self, msg: Message) {
        self.queued.lock().push(msg);
    }
}

impl Backend for NullBackend {
    fn send(&self, cmd: Command) {
        self.sent.lock().push(cmd);
    }

    fn poll(&self) -> Vec<Message> {
        std::mem::take(&mut *self.queued.lock())
    }
}
