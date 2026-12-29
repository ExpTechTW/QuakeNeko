//! Fills in a tsunami simulation from an event the engine thread holds
//! (`crate::tsunami`).

use qn_tsunami::Request;

use crate::tsunami::{TsunamiPrefill, UNKNOWN_EVENT, request_of};

use super::Actor;

impl Actor {
    pub(super) fn tsunami_request(&self, prefill: &TsunamiPrefill) -> Result<Request, String> {
        match prefill {
            TsunamiPrefill::Open => request_of(
                &self.session.event(),
                self.session.magnitude_qualifiers(),
                self.session.reference(),
            ),
            TsunamiPrefill::Auto { id } => {
                let auto = self.monitor.find(id).ok_or(UNKNOWN_EVENT)?;
                request_of(&auto.event, &[], None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crossbeam_channel::unbounded;
    use qn_core::{Event, Hypocenter, Origin};
    use qn_tsunami::setup::{Area, Detail, Entry, Giver};

    use super::*;
    use crate::service::{Engine, EngineConfig, ManualClock};
    use crate::tsunami::{TsunamiField, TsunamiState};

    fn located(lat: f64) -> Event {
        let origin: Origin = serde_json::from_value(serde_json::json!({
            "hypo": Hypocenter { time: 1.7e9, lat, lon: 121.8, depth_km: 17.0 },
            "quality": "B", "quality_fit": "B", "quality_geometry": "B",
            "n_stations": 12, "n_p": 12, "n_s": 8, "iterations": 5, "converged": true,
            "depth_fixed": false, "arrivals": [], "velocity_model": "test", "method": "test",
        }))
        .expect("an origin");
        Event {
            id: "e".into(),
            origin: Some(origin),
            ..Event::default()
        }
    }

    fn actor() -> Actor {
        Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(1.7e9)),
            unbounded().0,
            unbounded().0,
            Vec::new(),
            unbounded().0,
            std::thread::spawn(|| {}),
        )
    }

    #[test]
    fn the_open_event_fills_in_a_request() {
        let mut actor = actor();
        let ask = |actor: &Actor| actor.tsunami_request(&TsunamiPrefill::Open);
        assert_eq!(ask(&actor), Err("no_location".to_string()));
        actor.session.add_auto("auto-1", located(23.9));
        let source = ask(&actor).unwrap().source;
        let lat = Entry {
            value: 23.9,
            from: Giver::Hypocentre,
        };
        assert_eq!(source.lat, Some(lat));
    }

    #[test]
    fn an_automatic_event_that_is_not_there_is_refused() {
        let id = "20251229T010203".to_string();
        let asked = actor().tsunami_request(&TsunamiPrefill::Auto { id });
        assert_eq!(asked, Err("unknown_event".to_string()));
    }

    /// The whole way with the real solver: a small sea, six minutes.
    #[test]
    fn an_engine_runs_a_small_simulation() {
        let dir = std::env::temp_dir().join(format!("qn-tsunami-{}", std::process::id()));
        let config = EngineConfig {
            offline: true,
            // Refused at once: never the real catalogue.
            catalog_url: Some("http://127.0.0.1:1".into()),
            data_dir: Some(dir.clone()),
            ..EngineConfig::default()
        };
        let engine = Engine::spawn(config, Arc::new(ManualClock::new(1.7e9)));
        let mut request = Request::default();
        let value = |v| Some(Entry::user(v));
        request.source.lat = value(38.0);
        request.source.lon = value(144.5);
        request.source.mw = value(7.5);
        request.run.detail = Some(Entry::user(Detail::Fast));
        request.run.hours = value(0.1);
        request.run.area = Some(Entry::user(Area {
            west: 143.0,
            east: 146.0,
            south: 36.5,
            north: 39.5,
        }));
        let id = engine.tsunami().start(request).unwrap();
        let began = Instant::now();
        let run = loop {
            let run = engine.tsunami().view().runs[0].clone();
            let over = !matches!(run.state, TsunamiState::Queued | TsunamiState::Running);
            if over || began.elapsed() > Duration::from_secs(60) {
                break run;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(run.state, TsunamiState::Done, "{:?}", run.error);
        assert_eq!(run.id, id);
        for field in [TsunamiField::Surface, TsunamiField::MaxEta] {
            let bytes = engine.tsunami().field(id, field, 0, None).unwrap();
            assert!(bytes.len() > 64);
        }
        let memory = engine.memory().unwrap();
        assert!(memory.simulations > 0 && memory.bytes() >= memory.simulations);
        engine.tsunami().close(id);
        assert_eq!(engine.memory().unwrap().simulations, 0);
        engine.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
