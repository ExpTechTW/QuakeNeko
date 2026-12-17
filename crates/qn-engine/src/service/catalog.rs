//! The earthquake catalogue: polling, state and items.

use qn_core::Epoch;
use qn_net::{Area, EventQuery, EventSummary, FdsnClient, OrderBy, USGS_FDSN};

use crate::event::MessageView;

use super::Actor;
use super::api::{CatalogItem, CatalogView, EngineEvent};
use super::jobs::Job;

/// How long the catalogue looks back from now.
const CATALOG_SPAN_S: f64 = 7.0 * 86_400.0;
/// A successful catalogue is fetched again once it is this old.
const CATALOG_REFRESH_S: f64 = 300.0;
/// First retry after a failed catalogue fetch. Doubles up to [`CATALOG_BACKOFF_MAX_S`].
const CATALOG_BACKOFF_MIN_S: f64 = 30.0;
const CATALOG_BACKOFF_MAX_S: f64 = 300.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogPhase {
    Idle,
    Loading,
    Ready,
    Failed,
}

impl CatalogPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Loading => "loading",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

pub(super) struct CatalogState {
    pub(super) items: Vec<CatalogItem>,
    fetched_at: Option<Epoch>,
    phase: CatalogPhase,
    message: Option<MessageView>,
    in_flight: bool,
    request: u64,
    next_at: Option<Epoch>,
    backoff_s: f64,
}

impl CatalogState {
    pub(super) fn new() -> Self {
        Self {
            items: Vec::new(),
            fetched_at: None,
            phase: CatalogPhase::Idle,
            message: None,
            in_flight: false,
            request: 0,
            next_at: None,
            backoff_s: CATALOG_BACKOFF_MIN_S,
        }
    }

    fn view(&self) -> CatalogView {
        CatalogView {
            state: self.phase.as_str().to_string(),
            items: self.items.clone(),
            fetched_at: self.fetched_at,
            message: self.message.clone(),
        }
    }
}

impl Actor {
    pub(super) fn poll_catalog(&mut self, force: bool) {
        if self.catalog.in_flight {
            return;
        }
        let now = self.clock.now();
        if !now.is_finite() {
            return;
        }
        if !force && self.catalog.next_at.is_some_and(|next| now + 1e-6 < next) {
            return;
        }
        self.catalog.request = self.catalog.request.wrapping_add(1);
        let id = self.catalog.request;
        self.catalog.in_flight = true;
        self.catalog.phase = CatalogPhase::Loading;
        self.catalog.message = None;
        self.emit_catalog();
        let client = FdsnClient::new_with_timeout(
            self.cfg.catalog_url.as_deref().unwrap_or(USGS_FDSN),
            self.cfg.fdsn_timeout,
        );
        if self
            .jobs
            .send(Job::Catalog {
                id,
                client: Box::new(client),
                query: catalog_query(now),
            })
            .is_err()
        {
            self.on_catalog(id, Err("archive workers have stopped".into()));
        }
    }

    /// The answer to catalogue request `id`; any other than the one in
    /// flight is dropped.
    pub(super) fn on_catalog(&mut self, id: u64, result: Result<Vec<EventSummary>, String>) {
        if !self.catalog.in_flight || id != self.catalog.request {
            return;
        }
        self.catalog.in_flight = false;
        let now = self.clock.now();
        match result {
            Ok(events) => {
                self.catalog.items = catalog_items(events);
                // The live engine owns the catalogue; manual engines read it.
                if !self.cfg.offline
                    && let Some(shared) = self.cfg.shared.as_ref()
                {
                    shared.set_catalog_items(self.catalog.items.clone());
                }
                self.catalog.fetched_at = Some(now);
                self.catalog.phase = CatalogPhase::Ready;
                self.catalog.message = None;
                self.catalog.backoff_s = CATALOG_BACKOFF_MIN_S;
                self.catalog.next_at = Some(now + CATALOG_REFRESH_S);
            }
            Err(err) => {
                let wait = self.catalog.backoff_s;
                self.catalog.phase = CatalogPhase::Failed;
                self.catalog.message =
                    Some(MessageView::new("catalog.fetch_failed").arg("text", err));
                self.catalog.next_at = Some(now + wait);
                self.catalog.backoff_s = (wait * 2.0).min(CATALOG_BACKOFF_MAX_S);
            }
        }
        self.emit_catalog();
    }

    fn emit_catalog(&mut self) {
        self.emit(EngineEvent::Catalog(self.catalog.view()));
    }
}

fn catalog_query(now: Epoch) -> EventQuery {
    EventQuery {
        start: Some(now - CATALOG_SPAN_S),
        end: Some(now),
        area: Some(Area::Rect {
            min_lat: 21.0,
            max_lat: 26.5,
            min_lon: 119.0,
            max_lon: 123.0,
        }),
        min_magnitude: Some(3.0),
        order_by: Some(OrderBy::Time),
        ..Default::default()
    }
}

fn catalog_items(events: Vec<EventSummary>) -> Vec<CatalogItem> {
    let mut items: Vec<CatalogItem> = events.into_iter().map(catalog_item).collect();
    items.sort_by(|a, b| b.time.total_cmp(&a.time));
    items
}

fn catalog_item(event: EventSummary) -> CatalogItem {
    let mag_type = event.mag_type.trim();
    CatalogItem {
        id: event.id,
        time: event.time,
        lat: event.lat,
        lon: event.lon,
        depth_km: event.depth_km.is_finite().then_some(event.depth_km),
        magnitude: event.magnitude.filter(|value| value.is_finite()),
        mag_type: if mag_type.is_empty() {
            None
        } else {
            Some(mag_type.to_string())
        },
        place: event.location_name,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossbeam_channel::{Receiver, unbounded};

    use super::*;
    use crate::service::{EngineConfig, ManualClock};

    const NOW: Epoch = 100_000.0;

    /// An actor whose job queue is closed, on a hand-set clock at [`NOW`].
    fn actor() -> (Actor, Arc<ManualClock>, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let clock = Arc::new(ManualClock::new(NOW));
        let actor = Actor::new(
            EngineConfig::default(),
            clock.clone(),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, clock, rx)
    }

    fn views(rx: &Receiver<EngineEvent>) -> Vec<CatalogView> {
        rx.try_iter()
            .filter_map(|event| match event {
                EngineEvent::Catalog(view) => Some(view),
                _ => None,
            })
            .collect()
    }

    fn summary(id: &str, time: Epoch) -> EventSummary {
        EventSummary {
            id: id.into(),
            time,
            lat: 23.5,
            lon: 121.0,
            depth_km: f64::NAN,
            magnitude: Some(4.2),
            mag_type: " ML ".into(),
            location_name: "Hualien".into(),
            ..EventSummary::default()
        }
    }

    #[test]
    fn a_catalogue_that_cannot_be_sent_fails_and_backs_off() {
        let (mut actor, clock, rx) = actor();
        actor.poll_catalog(false);
        let sent = views(&rx);
        let states: Vec<&str> = sent.iter().map(|view| view.state.as_str()).collect();
        assert_eq!(states, ["loading", "failed"]);
        assert_eq!(
            sent[1].message,
            Some(
                MessageView::new("catalog.fetch_failed")
                    .arg("text", "archive workers have stopped")
            )
        );
        actor.poll_catalog(false);
        assert!(views(&rx).is_empty(), "waits out the backoff");
        clock.set(NOW + CATALOG_BACKOFF_MIN_S);
        actor.poll_catalog(false);
        assert_eq!(views(&rx).len(), 2, "tried again");
        assert_eq!(actor.catalog.backoff_s, 4.0 * CATALOG_BACKOFF_MIN_S);
    }

    #[test]
    fn only_the_answer_to_the_request_in_flight_counts() {
        let (mut actor, _clock, rx) = actor();
        actor.on_catalog(1, Ok(vec![summary("a", NOW)]));
        assert!(views(&rx).is_empty(), "nothing in flight");
        actor.catalog.in_flight = true;
        actor.catalog.request = 5;
        actor.on_catalog(4, Ok(vec![summary("a", NOW)]));
        assert!(views(&rx).is_empty(), "a stale answer");
        actor.on_catalog(
            5,
            Ok(vec![
                summary("old", NOW - 600.0),
                summary("new", NOW - 60.0),
            ]),
        );
        let sent = views(&rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].state, "ready");
        assert_eq!(sent[0].fetched_at, Some(NOW));
        assert!(sent[0].message.is_none());
        let ids: Vec<&str> = sent[0].items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["new", "old"], "newest first");
        let item = &sent[0].items[0];
        assert_eq!(item.depth_km, None);
        assert_eq!(item.mag_type.as_deref(), Some("ML"));
        assert_eq!(actor.catalog.next_at, Some(NOW + CATALOG_REFRESH_S));
        actor.on_catalog(5, Ok(Vec::new()));
        assert!(views(&rx).is_empty(), "answered already");
    }
}
