//! The queue, the notices and the results, with solvers made up for each test.

use crossbeam_channel::{Receiver, bounded, unbounded};
use qn_tsunami::bathymetry::DepthSource;
use qn_tsunami::outcome::{CoastPoint, Diagnostics, Gauge, GridOutcome};
use qn_tsunami::setup::{Area, Entry};
use qn_tsunami::{Field, Grid};
use serde_json::json;

use super::field::tests::read;
use super::*;

const PATIENCE: Duration = Duration::from_secs(20);

/// The data of a machine that has none.
fn no_data() -> Result<World, String> {
    let dir = Path::new("/nonexistent");
    World::open(dir, dir).map_err(|err| err.to_string())
}

pub(super) fn request(name: &str) -> Request {
    let value = |value| Some(Entry::user(value));
    let mut request = Request::default();
    request.source.name = Some(Entry::user(name.into()));
    request.source.lat = value(38.0);
    request.source.lon = value(143.0);
    request.source.mw = value(8.0);
    request.run.hours = value(1.0);
    request
}

/// Four by two cells whose value is 0.1 for each cell, the last one on land
/// that stayed dry.
pub(super) fn outcome(setup: &Setup) -> Outcome {
    let grid = Grid::spherical(140.0, 144.0, 36.0, 38.0, 1).unwrap();
    let field = |dry: f32| {
        let mut f = Field::new(grid.clone(), 0.0);
        for (k, v) in f.data.iter_mut().enumerate() {
            *v = 0.1 * k as f32;
        }
        f.data[7] = dry;
        f
    };
    let mut depth = Field::new(grid.clone(), 4000.0);
    depth.data[7] = -20.0;
    let mut uplift = field(0.7);
    uplift.data[0] = -0.3;
    let mut min_eta = field(f32::INFINITY);
    min_eta.data[1] = -0.5;
    let moment = |time_s: f64| Frame {
        time_s,
        eta: Field::new(grid.clone(), time_s as f32 / 100.0),
    };
    Outcome {
        setup: setup.clone(),
        grids: vec![GridOutcome {
            source: DepthSource {
                name: "made up".into(),
                cells_per_degree: 1,
                ..DepthSource::default()
            },
            depth,
            uplift,
            initial: field(0.7),
            max_eta: field(f32::NEG_INFINITY),
            min_eta,
            arrival_s: field(f32::NAN),
            max_speed: field(0.0),
        }],
        frames: vec![moment(0.0), moment(60.0), moment(120.0)],
        gauges: vec![Gauge {
            id: String::new(),
            name: "gauge".into(),
            name_en: String::new(),
            lat: 36.5,
            lon: 140.5,
            cell_lat: 36.5,
            cell_lon: 140.5,
            distance_km: 0.0,
            depth_m: 4000.0,
            cell_km: 111.0,
            step_s: 60.0,
            eta: vec![0.0, 0.5, f32::NAN],
            arrival_s: Some(60.0),
            max_m: 0.5,
            max_time_s: 60.0,
            min_m: 0.0,
        }],
        zones: Vec::new(),
        coast: vec![CoastPoint {
            lat: 37.0,
            lon: 141.0,
            height_m: 1.5,
            arrival_s: None,
            cell_km: 111.0,
        }],
        diagnostics: Diagnostics {
            steps: 100,
            step_s: 1.2,
            cells: 8,
            ..Diagnostics::default()
        },
    }
}

fn progress(stage: Stage, done: u64, total: u64) -> Progress {
    Progress {
        stage,
        done,
        total,
        simulated_s: done as f64,
        active: 1.0,
    }
}

fn rig(
    run: impl Fn(&Setup, &mut dyn Watch, &AtomicBool) -> Result<Outcome, Error> + Send + Sync + 'static,
) -> (Tsunami, Receiver<EngineEvent>) {
    let (events, rx) = unbounded();
    let tsunami = Tsunami::with(
        None,
        Box::new(move |setup, _, watch, cancel| run(setup, watch, cancel)),
        Box::new(|_, _| no_data()),
        events,
    );
    (tsunami, rx)
}

/// A solver that says when it begins and goes on until it is let go or stopped.
fn held() -> (Tsunami, Receiver<EngineEvent>, Receiver<String>, Sender<()>) {
    let (began, begins) = unbounded();
    let (let_go, gate) = unbounded::<()>();
    let (tsunami, rx) = rig(move |setup, _, cancel| {
        let _ = began.send(setup.name.clone().unwrap_or_default());
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if gate.recv_timeout(Duration::from_millis(2)).is_ok() {
                return Ok(outcome(setup));
            }
        }
    });
    (tsunami, rx, begins, let_go)
}

/// Waits for a notice that `wanted` accepts.
fn until(rx: &Receiver<EngineEvent>, wanted: impl Fn(&TsunamiView) -> bool) -> TsunamiView {
    loop {
        match rx.recv_timeout(PATIENCE).expect("a notice") {
            EngineEvent::Tsunami(view) if wanted(&view) => return view,
            _ => {}
        }
    }
}

fn states(view: &TsunamiView) -> Vec<(u64, TsunamiState)> {
    view.runs.iter().map(|r| (r.id, r.state)).collect()
}

/// Waits until run `id` is over.
fn over(tsunami: &Tsunami, rx: &Receiver<EngineEvent>, id: u64) -> TsunamiRunView {
    let done = |view: &TsunamiView| {
        view.runs
            .iter()
            .find(|r| r.id == id)
            .filter(|r| !matches!(r.state, TsunamiState::Queued | TsunamiState::Running))
            .cloned()
    };
    done(&tsunami.view()).unwrap_or_else(|| done(&until(rx, |v| done(v).is_some())).unwrap())
}

#[test]
fn one_run_goes_at_a_time_in_the_order_of_the_queue() {
    use TsunamiState::{Done, Queued, Running};
    let (tsunami, rx, begins, let_go) = held();
    let ids: Vec<u64> = ["a", "b", "c"]
        .iter()
        .map(|name| tsunami.start(request(name)).unwrap())
        .collect();
    assert_eq!(ids, [1, 2, 3]);
    assert_eq!(begins.recv_timeout(PATIENCE).unwrap(), "a");
    assert!(begins.recv_timeout(Duration::from_millis(50)).is_err());
    assert_eq!(
        states(&tsunami.view()),
        [(1, Running), (2, Queued), (3, Queued)]
    );
    assert!(tsunami.is_busy());
    for next in ["b", "c"] {
        let_go.send(()).unwrap();
        assert_eq!(begins.recv_timeout(PATIENCE).unwrap(), next);
    }
    let_go.send(()).unwrap();
    over(&tsunami, &rx, 3);
    assert_eq!(states(&tsunami.view()), [(1, Done), (2, Done), (3, Done)]);
    assert!(!tsunami.is_busy());
    // The queue was empty: a new thread takes the next run.
    tsunami.start(request("d")).unwrap();
    assert_eq!(begins.recv_timeout(PATIENCE).unwrap(), "d");
}

#[test]
fn a_cancelled_run_ends_and_the_next_begins() {
    use TsunamiState::{Cancelled, Queued, Running};
    let (tsunami, _rx, begins, _let_go) = held();
    for name in ["a", "b", "c"] {
        tsunami.start(request(name)).unwrap();
    }
    assert_eq!(begins.recv_timeout(PATIENCE).unwrap(), "a");
    tsunami.cancel(2);
    assert_eq!(
        states(&tsunami.view()),
        [(1, Running), (2, Cancelled), (3, Queued)]
    );
    tsunami.cancel(1);
    let first = tsunami.view().runs[0].clone();
    assert_eq!(
        (first.state, first.stage, first.eta_s, first.error),
        (Cancelled, None, None, None)
    );
    assert_eq!(
        begins.recv_timeout(PATIENCE).unwrap(),
        "c",
        "b never begins"
    );
    // Over is over, and a run that is not there is no error.
    tsunami.cancel(1);
    tsunami.cancel(99);
    assert_eq!(tsunami.view().runs[0].state, Cancelled);
    assert_eq!(tsunami.outcome(1).unwrap_err(), NOT_READY);
}

#[test]
fn a_closed_run_is_forgotten_and_its_memory_given_back() {
    let (tsunami, rx) = rig(|setup, _, _| Ok(outcome(setup)));
    let id = tsunami.start(request("a")).unwrap();
    over(&tsunami, &rx, id);
    // Seven fields and three moments of eight cells, three values of a gauge,
    // and a place on the coast.
    let kept = 4 * (10 * 8 + 3) + size_of::<CoastPoint>();
    assert_eq!(tsunami.memory().0, kept);
    let kept = tsunami.outcome(id).unwrap();
    tsunami.close(id);
    assert_eq!(tsunami.memory().0, 0);
    assert_eq!(tsunami.view().runs, []);
    assert_eq!(tsunami.outcome(id).unwrap_err(), UNKNOWN_RUN);
    let field = tsunami.field(id, TsunamiField::MaxEta, 0, None);
    assert_eq!(field.unwrap_err(), UNKNOWN_RUN);
    drop(kept);
    tsunami.close(id);
}

#[test]
fn closing_all_does_not_wait_for_the_run_that_goes_on() {
    let (go, wait) = bounded::<()>(0);
    let (began, begins) = unbounded();
    // Looks at nothing until it is let go, as a long step does.
    let (tsunami, _rx) = rig(move |setup, _, _| {
        began.send(()).unwrap();
        let _ = wait.recv();
        Ok(outcome(setup))
    });
    tsunami.start(request("a")).unwrap();
    tsunami.start(request("b")).unwrap();
    begins.recv_timeout(PATIENCE).unwrap();
    tsunami.close_all();
    assert_eq!(tsunami.view().runs, []);
    assert!(!tsunami.is_busy());
    assert_eq!(tsunami.memory(), (0, true), "its arrays are still there");
    // Its result has no run any more, and the next run waits its turn.
    let next = tsunami.start(request("c")).unwrap();
    assert_eq!(next, 3);
    assert!(begins.recv_timeout(Duration::from_millis(50)).is_err());
    go.send(()).unwrap();
    begins.recv_timeout(PATIENCE).unwrap();
    assert_eq!(states(&tsunami.view()), [(3, TsunamiState::Running)]);
    go.send(()).unwrap();
}

/// The bathymetry counts anew for each of two grids; what is shown goes on.
#[test]
fn progress_never_goes_back_within_a_stage() {
    let (tsunami, rx) = rig(|setup, watch, _| {
        for bytes in [400, 100] {
            for k in 0..=4 {
                watch.progress(progress(Stage::Bathymetry, k * bytes / 4, bytes));
            }
        }
        for k in 1..=2 {
            watch.progress(progress(Stage::Source, k * 50, 100));
        }
        let mut made = outcome(setup);
        made.frames = vec![made.frames[0].clone(); 6];
        for k in 0..=50 {
            if k % 10 == 0 {
                watch.frame(&made.frames[k as usize / 10]);
            }
            std::thread::sleep(Duration::from_millis(10));
            watch.progress(progress(Stage::Solve, k, 50));
        }
        watch.progress(progress(Stage::Results, 0, 1));
        Ok(made)
    });
    tsunami.start(request("a")).unwrap();
    let mut seen: Vec<TsunamiRunView> = Vec::new();
    while seen.last().is_none_or(|r| r.state != TsunamiState::Done) {
        let view = until(&rx, |v| !v.runs.is_empty());
        seen.extend(view.runs);
    }
    let mut stages: Vec<Option<Stage>> = seen.iter().map(|r| r.stage).collect();
    stages.dedup();
    assert_eq!(
        stages,
        [
            None,
            Some(Stage::Bathymetry),
            Some(Stage::Source),
            Some(Stage::Solve),
            Some(Stage::Results),
            None
        ]
    );
    for pair in seen.windows(2) {
        assert!(pair[0].elapsed_s <= pair[1].elapsed_s);
        assert!(pair[0].frame <= pair[1].frame);
        if pair[0].stage == pair[1].stage {
            assert!(pair[0].done <= pair[1].done, "{pair:?}");
        }
    }
    let end = |stage| {
        let last = seen.iter().rfind(|r| r.stage == Some(stage)).unwrap();
        (last.done, last.total)
    };
    assert_eq!(end(Stage::Bathymetry), (500, 500));
    assert_eq!(end(Stage::Source), (100, 100));
    assert_eq!(end(Stage::Solve), (50, 50));
    for run in &seen {
        let of = match run.stage {
            Some(Stage::Bathymetry | Stage::Source) => TsunamiEtaOf::Stage,
            _ => TsunamiEtaOf::Run,
        };
        assert_eq!(run.eta_of, of);
    }
    // 51 waits of 10 ms: at most every 100 ms, and the ends of the stage.
    let told = seen
        .iter()
        .filter(|r| r.stage == Some(Stage::Solve))
        .count();
    assert!((4..=20).contains(&told), "{told}");
    // Nothing for the first quarter of a second, then a time that goes down.
    let etas: Vec<f64> = seen.iter().filter_map(|r| r.eta_s).collect();
    let first = seen
        .iter()
        .position(|r| r.stage == Some(Stage::Solve) && r.eta_s.is_some())
        .expect("a time is told");
    assert!(seen[first].elapsed_s >= 0.25, "{:?}", seen[first]);
    assert!(etas.iter().all(|t| (0.0..60.0).contains(t)), "{etas:?}");
    let last = seen.iter().rfind(|r| r.stage == Some(Stage::Solve));
    assert_eq!(last.unwrap().eta_s, Some(0.0));
}

/// Bytes of the depths as the interface shows them while `steps` are told, for
/// grids that need `download` bytes together.
fn downloaded(download: u64, steps: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let (go, wait) = bounded::<()>(0);
    let (began, begins) = unbounded();
    let (tsunami, _rx) = rig(move |setup, _, _| {
        began.send(()).unwrap();
        let _ = wait.recv();
        Ok(outcome(setup))
    });
    let id = tsunami.start(request("a")).unwrap();
    begins.recv_timeout(PATIENCE).unwrap();
    let mut watcher = Watcher::new(&tsunami.0, id, download);
    let shown = steps
        .iter()
        .map(|&(done, total)| {
            watcher.progress(progress(Stage::Bathymetry, done, total));
            let run = &tsunami.view().runs[0];
            (run.done, run.total)
        })
        .collect();
    drop(go);
    shown
}

#[test]
fn a_tile_that_begins_again_counts_back_and_adds_nothing() {
    let steps = [(0, 30), (17, 30), (7, 30), (0, 30), (30, 30)];
    assert_eq!(downloaded(30, &steps), steps);
    // The next grid needs as much: all of it is known from the start.
    let shown = downloaded(
        60,
        &[(0, 30), (17, 30), (7, 30), (30, 30), (0, 30), (12, 30)],
    );
    let whole = [(0, 60), (17, 60), (7, 60), (30, 60), (30, 60), (42, 60)];
    assert_eq!(shown, whole);
}

/// The first grid gets 5 of its 40 bytes and takes 3 from the disk instead.
#[test]
fn what_a_grid_could_not_get_is_not_waited_for() {
    let shown = downloaded(60, &[(0, 40), (5, 40), (0, 3), (3, 3), (0, 20), (20, 20)]);
    let whole = [(0, 60), (5, 60), (5, 25), (8, 25), (8, 28), (28, 28)];
    assert_eq!(shown, whole);
}

#[test]
fn a_run_has_threads_of_its_own_and_leaves_some_free() {
    let (tell, told) = unbounded();
    let (tsunami, _rx) = rig(move |setup, _, _| {
        let name = std::thread::current().name().map(str::to_string);
        tell.send((name, rayon::current_num_threads())).unwrap();
        Ok(outcome(setup))
    });
    tsunami.start(request("a")).unwrap();
    let (name, threads) = told.recv_timeout(PATIENCE).unwrap();
    assert!(name.unwrap().starts_with("qn-tsunami-"));
    assert_eq!(threads, solver_threads());
    assert!((1..=all_cores()).contains(&threads));
    assert!(threads + 2 <= all_cores() || threads == 1);
}

#[test]
fn stopping_ends_the_run_quickly_and_the_notices() {
    let (tsunami, rx, begins, _let_go) = held();
    tsunami.start(request("a")).unwrap();
    tsunami.start(request("b")).unwrap();
    begins.recv_timeout(PATIENCE).unwrap();
    let began = Instant::now();
    tsunami.shutdown();
    assert!(began.elapsed() < Duration::from_secs(2));
    assert_eq!(tsunami.memory(), (0, false));
    // The channel is closed although `tsunami` is still there.
    while rx.try_recv().is_ok() {}
    assert_eq!(
        rx.try_recv().unwrap_err(),
        crossbeam_channel::TryRecvError::Disconnected
    );
    assert_eq!(tsunami.start(request("c")).unwrap_err(), STOPPED);
    assert!(tsunami.resolve(&request("c")).setup.is_some());
}

/// Neither for a download that does not notice, nor for the run behind it.
#[test]
fn stopping_does_not_wait_for_the_data() {
    let (events, _rx) = unbounded();
    let (hold, held) = unbounded::<()>();
    let tsunami = Tsunami::with(
        None,
        Box::new(|setup, _, _, _| Ok(outcome(setup))),
        Box::new(move |_, _| {
            let _ = held.recv();
            Err("stopped".into())
        }),
        events,
    );
    tsunami.start(request("a")).unwrap();
    let began = Instant::now();
    tsunami.shutdown();
    assert!(began.elapsed() < Duration::from_secs(2));
    drop(hold);
}

#[test]
fn a_run_that_fails_says_why_and_the_next_goes_on() {
    let (tsunami, rx) = rig(|setup, _, _| match setup.name.as_deref() {
        Some("panics") => panic!("made up"),
        Some("unstable") => Err(Error::Unstable { time_s: 90.0 }),
        _ => Ok(outcome(setup)),
    });
    let ids = ["panics", "unstable", "good"].map(|n| tsunami.start(request(n)).unwrap());
    let key = |id| {
        let run = over(&tsunami, &rx, id);
        (run.state, run.error.map(|e| e.key))
    };
    assert_eq!(key(ids[0]), (TsunamiState::Failed, Some("internal")));
    assert_eq!(key(ids[1]), (TsunamiState::Failed, Some("unstable")));
    assert_eq!(key(ids[2]), (TsunamiState::Done, None));
    // Each still knows what it was started with, until it is closed.
    for (id, name) in ids.into_iter().zip(["panics", "unstable", "good"]) {
        assert_eq!(tsunami.request(id), Some(request(name)));
        tsunami.close(id);
        assert_eq!(tsunami.request(id), None);
    }
}

#[test]
fn errors_have_names() {
    let view = |err: Error| {
        let e = TsunamiErrorView::from(err);
        (e.key, e.what)
    };
    let input = |text: &str| Error::Input("mw", text.into());
    assert_eq!(view(input("missing")), ("missing", Some("mw")));
    assert_eq!(view(input("12")), ("input", Some("mw")));
    assert_eq!(view(Error::Coverage), ("coverage", None));
    assert_eq!(view(Error::Bathymetry("x".into())), ("bathymetry", None));
    assert_eq!(view(Error::Cancelled), ("cancelled", None));
    let io = std::io::Error::other("disk");
    assert_eq!(view(Error::Io(io)), ("io", None));
}

/// The first question starts the data; runs wait for them, questions do not.
/// Data that failed are tried again by the next run.
#[test]
fn runs_wait_for_the_data_and_questions_do_not() {
    let (events, rx) = unbounded();
    let (answer, answers) = unbounded::<bool>();
    let tsunami = Tsunami::with(
        None,
        Box::new(|setup, _, _, _| Ok(outcome(setup))),
        Box::new(move |progress, _| {
            progress(3, 10);
            if answers.recv().unwrap() {
                no_data()
            } else {
                Err("no connection".into())
            }
        }),
        events,
    );
    let data = |view: &TsunamiView| view.data.state;
    assert_eq!(data(&tsunami.view()), TsunamiDataState::Idle);
    assert!(tsunami.resolve(&request("a")).setup.is_some());
    assert_eq!(data(&tsunami.view()), TsunamiDataState::Loading);
    let first = tsunami.start(request("a")).unwrap();
    let waits = until(&rx, |v| {
        v.runs.iter().any(|r| r.state == TsunamiState::Running)
    });
    assert_eq!(waits.runs[0].stage, Some(Stage::Bathymetry));
    assert_eq!((waits.runs[0].total, waits.runs[0].eta_s), (0, None));

    answer.send(false).unwrap();
    let failed = over(&tsunami, &rx, first);
    assert_eq!(failed.error.map(|e| e.key), Some("data"));
    let view = tsunami.view().data;
    assert_eq!(view.state, TsunamiDataState::Failed);
    assert_eq!(view.error.as_deref(), Some("no connection"));
    assert_eq!((view.done, view.total), (3, 10));
    // Typing in the form does not ask the network again and again.
    tsunami.resolve(&request("a"));
    assert_eq!(data(&tsunami.view()), TsunamiDataState::Failed);

    let second = tsunami.start(request("a")).unwrap();
    assert_eq!(data(&tsunami.view()), TsunamiDataState::Loading);
    answer.send(true).unwrap();
    let done = over(&tsunami, &rx, second);
    assert_eq!(done.state, TsunamiState::Done);
    assert_eq!(data(&tsunami.view()), TsunamiDataState::Ready);
}

#[test]
fn a_run_can_be_cancelled_while_it_waits_for_the_data() {
    let (events, rx) = unbounded();
    let (hold, held) = unbounded::<()>();
    let tsunami = Tsunami::with(
        None,
        Box::new(|setup, _, _, _| Ok(outcome(setup))),
        Box::new(move |_, _| {
            let _ = held.recv();
            no_data()
        }),
        events,
    );
    let id = tsunami.start(request("a")).unwrap();
    until(&rx, |v| {
        v.runs.iter().any(|r| r.state == TsunamiState::Running)
    });
    tsunami.cancel(id);
    let began = Instant::now();
    while tsunami.memory().1 && began.elapsed() < PATIENCE {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!tsunami.memory().1, "the thread has gone");
    drop(hold);
}

#[test]
fn a_request_that_cannot_be_settled_says_what_is_missing() {
    let (tsunami, _rx) = rig(|setup, _, _| Ok(outcome(setup)));
    let mut blank = request("a");
    blank.source.mw = None;
    let answer = tsunami.resolve(&blank);
    assert!(answer.setup.is_none());
    let error = answer.error.unwrap();
    assert_eq!((error.key, error.what), ("missing", Some("mw")));
    assert_eq!((answer.cells, answer.estimate_s), (0, None));
    assert!(tsunami.start(blank).is_err());
    assert_eq!(tsunami.view().runs, []);
}

/// The cost comes from what the model did before, for other sizes too.
#[test]
fn the_cost_is_told_once_the_model_has_run() {
    let (tsunami, rx) = rig(|setup, watch, _| {
        // The time of the depths does not count.
        watch.progress(progress(Stage::Bathymetry, 0, 1));
        std::thread::sleep(Duration::from_millis(150));
        watch.progress(progress(Stage::Bathymetry, 1, 1));
        watch.progress(progress(Stage::Source, 1, 1));
        std::thread::sleep(Duration::from_millis(100));
        Ok(outcome(setup))
    });
    // The grids do not depend on the hours when the area is given.
    let area = Entry::user(Area {
        west: 138.0,
        east: 148.0,
        south: 33.0,
        north: 43.0,
    });
    let hours = |hours: f64| {
        let mut request = request("a");
        request.run.hours = Some(Entry::user(hours));
        request.run.area = Some(area);
        request
    };
    let first = tsunami.resolve(&hours(1.0));
    let setup = first.setup.as_ref().unwrap();
    let cells: usize = setup.grids.iter().map(|g| g.nx * g.ny).sum();
    assert_eq!(first.cells, cells as u64);
    assert_eq!(first.steps, Some(estimate_steps(setup, None) as u64));
    assert_eq!(first.estimate_s, None);
    let id = tsunami.start(hours(1.0)).unwrap();
    over(&tsunami, &rx, id);

    let known = tsunami.resolve(&hours(1.0)).estimate_s.unwrap();
    assert!((0.1..0.15).contains(&known), "{known}");
    let twice = tsunami.resolve(&hours(2.0)).estimate_s.unwrap() / known;
    assert!((twice - 2.0).abs() < 0.02, "{twice}");
    // Another model has not run yet.
    let mut other = request("a");
    other.run.model = Some(Entry::user(ModelId::HySea));
    assert_eq!(tsunami.resolve(&other).estimate_s, None);
}

#[test]
fn the_place_alone_recommends_a_model() {
    let (tsunami, _rx) = rig(|setup, _, _| Ok(outcome(setup)));
    let expected = recommend(38.0, 143.0);
    let whole = tsunami.resolve(&request("a"));
    let told = |r: &TsunamiResolution| (r.recommended, r.recommended_reason);
    assert_eq!(told(&whole), (Some(expected.0), expected.1));
    let mut blank = request("a");
    blank.source.mw = None;
    let place = tsunami.resolve(&blank);
    assert!(place.setup.is_none());
    assert_eq!(told(&place), told(&whole));
    assert_eq!(told(&tsunami.resolve(&Request::default())), (None, ""));
}

/// Files that did not come are told, and asked for again when the window opens,
/// not each time something is typed.
#[test]
fn a_part_of_the_data_that_is_not_there_is_told() {
    let (events, rx) = unbounded();
    let (loads, loaded) = unbounded();
    let tsunami = Tsunami::with(
        None,
        Box::new(|setup, _, _, _| Ok(outcome(setup))),
        Box::new(move |_, _| {
            loads.send(()).unwrap();
            no_data()
        }),
        events,
    );
    tsunami.prepare();
    until(&rx, |v| v.data.state == TsunamiDataState::Ready);
    let lacks = tsunami.view().data.error.unwrap();
    assert!(lacks.contains("stations.tsv.gz"), "{lacks}");
    tsunami.resolve(&request("a"));
    let id = tsunami.start(request("a")).unwrap();
    over(&tsunami, &rx, id);
    assert_eq!(loaded.try_iter().count(), 1);
    tsunami.prepare();
    loaded.recv_timeout(PATIENCE).unwrap();
}

#[test]
fn a_running_simulation_shows_its_last_moment() {
    let (go, wait) = bounded::<()>(0);
    let (shown, shows) = unbounded();
    let (tsunami, rx) = rig(move |setup, watch, _| {
        let made = outcome(setup);
        for frame in &made.frames[..2] {
            watch.frame(frame);
        }
        shown.send(()).unwrap();
        wait.recv().unwrap();
        Ok(made)
    });
    let id = tsunami.start(request("a")).unwrap();
    shows.recv_timeout(PATIENCE).unwrap();
    let surface = |grid, frame| tsunami.field(id, TsunamiField::Surface, grid, frame);
    let time = |bytes: Vec<u8>| read(&bytes).header[6];
    assert_eq!(tsunami.view().runs[0].frame, 2);
    assert_eq!(time(surface(0, None).unwrap()), 60.0);
    assert_eq!(time(surface(0, Some(1)).unwrap()), 60.0);
    assert_eq!(surface(0, Some(0)).unwrap_err(), NOT_READY);
    assert_eq!(surface(1, None).unwrap_err(), NOT_READY);
    let highest = tsunami.field(id, TsunamiField::MaxEta, 0, None);
    assert_eq!(highest.unwrap_err(), NOT_READY);

    go.send(()).unwrap();
    over(&tsunami, &rx, id);
    // Every moment is there now, and the count says how many.
    assert_eq!(tsunami.view().runs[0].frame, 3);
    assert_eq!(time(surface(0, Some(0)).unwrap()), 0.0);
    assert_eq!(time(surface(0, None).unwrap()), 120.0);
    assert_eq!(surface(0, Some(3)).unwrap_err(), NOT_READY);
}

/// Every field leaves out the cells that have no value: the last cell is land
/// that stayed dry.
#[test]
fn fields_have_no_value_where_there_is_none() {
    let (tsunami, rx) = rig(|setup, _, _| Ok(outcome(setup)));
    let id = tsunami.start(request("a")).unwrap();
    over(&tsunami, &rx, id);
    let picture = |field| read(&tsunami.field(id, field, 0, None).unwrap());
    for field in [
        TsunamiField::MaxEta,
        TsunamiField::MinEta,
        TsunamiField::ArrivalS,
        TsunamiField::MaxSpeed,
        TsunamiField::Initial,
    ] {
        let p = picture(field);
        assert_eq!((p.width, p.header[0], p.header[3]), (4, 140.0, 38.0));
        // Rows run from the north: the dry cell is at the end of the first.
        let dry: Vec<usize> = (0..p.values.len())
            .filter(|&k| p.values[k].is_nan())
            .collect();
        let rows = p.height / 2;
        assert!(
            !dry.is_empty() && dry.iter().all(|k| k % 4 == 3),
            "{field:?}"
        );
        assert!(dry.iter().all(|k| k / 4 <= rows), "{field:?}");
        assert!(p.header[6].is_nan());
    }
    let whole = |field| picture(field).values.iter().all(|v| v.is_finite());
    assert!(whole(TsunamiField::Depth) && whole(TsunamiField::Uplift));
    let none = tsunami.field(id, TsunamiField::Depth, 1, None);
    assert_eq!(none.unwrap_err(), NOT_READY);
}

#[test]
fn an_outcome_is_told_without_its_fields() {
    let (tsunami, rx) = rig(|setup, _, _| Ok(outcome(setup)));
    let id = tsunami.start(request("a")).unwrap();
    over(&tsunami, &rx, id);
    let told = serde_json::to_value(tsunami.outcome(id).unwrap()).unwrap();
    assert_eq!(told["id"], json!(id));
    assert_eq!(told["setup"]["name"], json!("a"));
    assert_eq!(told["grids"][0]["source"]["name"], json!("made up"));
    assert_eq!(
        told["grids"],
        json!([{
            "west": 140.0, "east": 144.0, "south": 36.0, "north": 38.0,
            "nx": 4, "ny": 2, "cells_per_degree": told["setup"]["grids"][0]["cells_per_degree"],
            "source": told["grids"][0]["source"],
        }])
    );
    assert_eq!(told["frames"], json!([0.0, 60.0, 120.0]));
    // A value that is not there is null.
    assert_eq!(told["gauges"][0]["eta"], json!([0.0, 0.5, null]));
    assert_eq!(told["coast"][0]["arrival_s"], json!(null));
    // Dry land does not count in the limits.
    let limit = |key: &str| told["limits"][key].as_f64().unwrap();
    for (key, want) in [
        ("max_eta", 0.6),
        ("min_eta", -0.5),
        ("max_speed", 0.6),
        ("uplift_min", -0.3),
        ("uplift_max", 0.7),
    ] {
        assert!((limit(key) - want).abs() < 1e-6, "{key}: {}", limit(key));
    }
}

/// As in the picture: water on land that was flooded has its own height, and the
/// outer grid does not count under a finer one.
#[test]
fn the_highest_water_is_that_of_the_sea_on_its_finest_grid() {
    let request = request("a");
    let setup = qn_tsunami::resolve(&request, None).unwrap();
    let mut outcome = outcome(&setup);
    let before = TsunamiLimits::of(&outcome);
    outcome.grids[0].max_eta.data[7] = 9.0;
    outcome.grids[0].max_speed.data[7] = 30.0;
    assert_eq!(TsunamiLimits::of(&outcome), before);

    // A finer grid over the first cell of the lower row.
    let grid = Grid::spherical(140.0, 141.0, 36.0, 37.0, 2).unwrap();
    let field = |value: f32| Field::new(grid.clone(), value);
    let inner = GridOutcome {
        source: DepthSource::default(),
        depth: field(50.0),
        uplift: field(0.0),
        initial: field(0.0),
        max_eta: field(2.0),
        min_eta: field(0.0),
        arrival_s: field(60.0),
        max_speed: field(3.0),
    };
    let plan = outcome.setup.grids[0].clone();
    outcome.setup.grids.truncate(1);
    outcome.setup.grids.push(qn_tsunami::setup::GridPlan {
        parent: Some(0),
        ..plan
    });
    outcome.grids[0].max_eta.data[0] = 5.0;
    outcome.grids.push(inner);
    let limits = TsunamiLimits::of(&outcome);
    assert_eq!((limits.max_eta, limits.max_speed), (2.0, 3.0));
}

#[test]
fn the_catalogue_lists_every_model() {
    let (tsunami, _rx) = rig(|setup, _, _| Ok(outcome(setup)));
    let told = serde_json::to_value(tsunami.catalog()).unwrap();
    assert_eq!(told["models"].as_array().unwrap().len(), 8);
    assert_eq!(told["models"][0]["id"], json!("tunami_n2"));
    assert_eq!(told["scalings"].as_array().unwrap().len(), 9);
    assert_eq!(told["scalings"][0]["id"], json!("strasser_interface"));
}
