//! The engine's clock: [`EngineClock`] and the hand-set [`ManualClock`].

use std::sync::Mutex;

use qn_core::Epoch;

use super::lock;

/// Something the engine can ask for the current time. No sockets.
pub trait EngineClock: Send + Sync {
    fn now(&self) -> Epoch;
}

impl EngineClock for qn_net::NetClock {
    fn now(&self) -> Epoch {
        qn_net::NetClock::now(self)
    }
}

/// A clock tests set by hand. It never reads the wall clock.
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<Epoch>,
}

impl ManualClock {
    pub fn new(now: Epoch) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    pub fn set(&self, now: Epoch) {
        *lock(&self.now) = now;
    }

    pub fn get(&self) -> Epoch {
        *lock(&self.now)
    }
}

impl EngineClock for ManualClock {
    fn now(&self) -> Epoch {
        self.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_stays_where_it_is_set() {
        let clock = ManualClock::new(10.0);
        assert_eq!(clock.now(), 10.0);
        clock.set(12.5);
        assert_eq!(EngineClock::now(&clock), 12.5);
    }
}
