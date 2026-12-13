//! The `Picker` enum and `PhasePicker` trait over both pickers.

mod common;

use common::*;
use qn_core::{Phase, PickSource};
use qn_picker::{
    PhaseNet, PhaseNetConfig, PhasePicker, Picker, PickerError, StaLtaConfig, StaLtaPicker,
};

fn pickers() -> Vec<Picker> {
    vec![
        Picker::from(
            PhaseNet::from_onnx_bytes(model_bytes(), PhaseNetConfig::default()).expect("model"),
        ),
        Picker::from(StaLtaPicker::new(StaLtaConfig::default()).expect("picker")),
    ]
}

#[test]
fn both_pickers_behind_one_interface() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Picker>();
    let ev = synth(&Synth {
        rate: 100.0,
        secs: 90.0,
        noise: 30.0,
        p: Some((40.0, 2000.0)),
        s: Some((46.0, 2500.0)),
        seed: 11,
    });
    for picker in pickers() {
        let picks = picker.pick(&ev).expect("pick");
        let p = picks
            .iter()
            .find(|p| p.phase == Phase::P)
            .unwrap_or_else(|| panic!("{}: no P", picker.name()));
        assert!(
            (p.time - T0 - 40.0).abs() < 0.1,
            "{}: {}",
            picker.name(),
            p.time - T0 - 40.0
        );
        assert!(
            picks
                .iter()
                .any(|p| p.phase == Phase::S && (p.time - T0 - 46.0).abs() < 0.15),
            "{}: {picks:?}",
            picker.name()
        );
        match &picker {
            Picker::PhaseNet(_) => {
                assert_eq!(picker.name(), "PhaseNet ETHZ");
                assert!(matches!(p.source, PickSource::Ml(_)));
            }
            Picker::StaLta(_) => {
                assert_eq!(picker.name(), "STA/LTA+AIC");
                assert_eq!(p.source, PickSource::StaLta);
            }
        }
        // the trait object gives the same answer
        let dynamic: &dyn PhasePicker = &picker;
        assert_eq!(dynamic.name(), picker.name());
        assert_eq!(dynamic.pick(&ev).expect("pick"), picks);
    }
}

#[test]
fn concrete_types_implement_the_trait() {
    let net = PhaseNet::from_onnx_bytes(model_bytes(), PhaseNetConfig::default()).expect("model");
    let cls = StaLtaPicker::new(StaLtaConfig::default()).expect("picker");
    let all: Vec<Box<dyn PhasePicker>> = vec![Box::new(net), Box::new(cls)];
    let quiet = synth(&Synth {
        rate: 100.0,
        secs: 60.0,
        noise: 30.0,
        p: None,
        s: None,
        seed: 12,
    });
    for p in &all {
        assert!(p.pick(&quiet).expect("pick").is_empty(), "{}", p.name());
    }
}

#[test]
fn pick_all_keeps_going_past_a_bad_station() {
    let good = synth(&Synth {
        rate: 100.0,
        secs: 90.0,
        noise: 30.0,
        p: Some((40.0, 2000.0)),
        s: None,
        seed: 13,
    });
    let mut bad = good.clone();
    bad.z.rate = 0.0;
    for picker in pickers() {
        let res = picker.pick_all([&good, &bad, &good]);
        assert_eq!(res.len(), 3);
        assert!(res[0].as_ref().is_ok_and(|p| !p.is_empty()));
        assert!(matches!(res[1], Err(PickerError::UnsupportedRate { .. })));
        assert_eq!(res[0].as_ref().ok(), res[2].as_ref().ok());
    }
}

#[test]
fn only_phasenet_reports_a_read_position() {
    let ev = synth(&Synth {
        rate: 100.0,
        secs: 90.0,
        noise: 30.0,
        p: Some((40.0, 2000.0)),
        s: None,
        seed: 14,
    });
    for picker in pickers() {
        let seen = std::cell::RefCell::new(Vec::new());
        let picks = picker
            .pick_with_progress(&ev, &|t| seen.borrow_mut().push(t))
            .expect("pick");
        assert_eq!(picks, picker.pick(&ev).expect("pick"), "{}", picker.name());
        let seen = seen.into_inner();
        match picker {
            Picker::PhaseNet(_) => {
                assert_eq!(seen.len(), 5, "{seen:?}");
                assert!(seen.windows(2).all(|w| w[0] < w[1]));
                assert!((seen[4] - (T0 + 89.99)).abs() < 1e-9);
            }
            Picker::StaLta(_) => assert!(seen.is_empty(), "{seen:?}"),
        }
    }
}
