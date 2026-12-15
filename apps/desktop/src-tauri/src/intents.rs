//! Event and monitor commands from the page, checked and mapped to engine commands.

use qn_core::{Nslc, Phase, Polarity};
use qn_engine::{EngineCommand, ExportFormat, MonitorSettings, PickMethod, validate_replay};
use serde::Deserialize;

/// Event commands the page can send. Pick methods are the two the engine runs.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum EventCommand {
    NewEvent,
    LoadCatalogEvent {
        id: String,
    },
    PlacePick {
        nslc: Nslc,
        phase: Phase,
        time: f64,
    },
    MovePick {
        id: String,
        time: f64,
    },
    SetPhase {
        id: String,
        phase: Phase,
    },
    SetUncertainty {
        id: String,
        uncertainty: f64,
    },
    SetPolarity {
        id: String,
        polarity: Polarity,
    },
    SetWeight {
        id: String,
        weight: u8,
    },
    DeletePick {
        id: String,
    },
    AssociatePick {
        id: String,
    },
    UnassociatePick {
        id: String,
    },
    SelectEvent {
        id: String,
    },
    RemoveEvent {
        id: String,
        keep_picks: bool,
    },
    ClearWorkspace,
    Undo,
    Redo,
    AutoPick {
        method: String,
        channels: Vec<Nslc>,
        t0: f64,
        t1: f64,
    },
    Locate {
        model: String,
        station_terms: bool,
    },
    ComputeMagnitudes,
    CancelJob,
    BuildTables3d,
    RefreshCatalog,
    SaveEvent,
    OpenEvent {
        path: String,
    },
    ExportEvent {
        format: ExportFormat,
    },
    ListSavedEvents,
    OpenAutoEvent {
        id: String,
    },
}

pub(crate) fn to_engine(cmd: EventCommand) -> Result<EngineCommand, String> {
    let command = match cmd {
        EventCommand::NewEvent => EngineCommand::NewEvent,
        EventCommand::LoadCatalogEvent { id } => EngineCommand::LoadCatalogEvent { id },
        EventCommand::PlacePick { nslc, phase, time } => {
            EngineCommand::PlacePick { nslc, phase, time }
        }
        EventCommand::MovePick { id, time } => EngineCommand::MovePick { id, time },
        EventCommand::SetPhase { id, phase } => EngineCommand::SetPhase { id, phase },
        EventCommand::SetUncertainty { id, uncertainty } => {
            EngineCommand::SetUncertainty { id, uncertainty }
        }
        EventCommand::SetPolarity { id, polarity } => EngineCommand::SetPolarity { id, polarity },
        EventCommand::SetWeight { id, weight } => EngineCommand::SetWeight { id, weight },
        EventCommand::DeletePick { id } => EngineCommand::DeletePick { id },
        EventCommand::AssociatePick { id } => EngineCommand::AssociatePick { id },
        EventCommand::UnassociatePick { id } => EngineCommand::UnassociatePick { id },
        EventCommand::SelectEvent { id } => EngineCommand::SelectEvent { id },
        EventCommand::RemoveEvent { id, keep_picks } => {
            EngineCommand::RemoveEvent { id, keep_picks }
        }
        EventCommand::ClearWorkspace => EngineCommand::ClearWorkspace,
        EventCommand::Undo => EngineCommand::Undo,
        EventCommand::Redo => EngineCommand::Redo,
        EventCommand::AutoPick {
            method,
            channels,
            t0,
            t1,
        } => {
            let method = match method.as_str() {
                "phasenet" => PickMethod::PhaseNet,
                "sta_lta" => PickMethod::StaLta,
                _ => return Err(format!("unknown pick method {method}")),
            };
            EngineCommand::AutoPick {
                method,
                channels,
                t0,
                t1,
            }
        }
        EventCommand::Locate {
            model,
            station_terms,
        } => EngineCommand::Locate {
            model,
            station_terms,
        },
        EventCommand::ComputeMagnitudes => EngineCommand::ComputeMagnitudes,
        EventCommand::CancelJob => EngineCommand::CancelJob,
        EventCommand::BuildTables3d => EngineCommand::BuildTables3d,
        EventCommand::RefreshCatalog => EngineCommand::RefreshCatalog,
        EventCommand::SaveEvent => EngineCommand::SaveEvent,
        EventCommand::OpenEvent { path } => EngineCommand::OpenEvent { path },
        EventCommand::ExportEvent { format } => EngineCommand::ExportEvent { format },
        EventCommand::ListSavedEvents => EngineCommand::ListSavedEvents,
        EventCommand::OpenAutoEvent { id } => EngineCommand::OpenAutoEvent { id },
    };
    Ok(command)
}

/// Auto monitor commands (`MonitorCommand` in `src/engine/client.ts`).
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub(crate) enum MonitorCommand {
    #[serde(rename = "monitor_start")]
    Start,
    #[serde(rename = "monitor_stop")]
    Stop,
    #[serde(rename = "monitor_configure")]
    Configure(MonitorSettings),
    #[serde(rename = "monitor_replay")]
    Replay { t0: f64, t1: f64, speed: f64 },
    #[serde(rename = "monitor_delete")]
    Delete { id: String },
}

/// Checks the arguments the engine would refuse, so the page gets the error.
pub(crate) fn monitor_to_engine(
    cmd: MonitorCommand,
    allow_replay: bool,
) -> Result<EngineCommand, String> {
    Ok(match cmd {
        MonitorCommand::Start => EngineCommand::MonitorStart,
        MonitorCommand::Stop => EngineCommand::MonitorStop,
        MonitorCommand::Configure(settings) => {
            settings.validate()?;
            EngineCommand::MonitorConfigure(settings)
        }
        MonitorCommand::Replay { .. } if !allow_replay => {
            return Err("monitor_replay is only available from the bridge and the harness".into());
        }
        MonitorCommand::Replay { t0, t1, speed } => {
            validate_replay(t0, t1, speed)?;
            EngineCommand::MonitorReplay { t0, t1, speed }
        }
        MonitorCommand::Delete { id } => {
            let id = id.trim().to_string();
            if id.is_empty() {
                return Err("monitor_delete requires a non-empty event id".into());
            }
            EngineCommand::MonitorDeleteAutoEvent { id }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn command(value: Value) -> EngineCommand {
        let parsed: EventCommand = serde_json::from_value(value).expect("command json");
        to_engine(parsed).expect("known command")
    }

    #[test]
    fn event_commands_deserialize_and_map() {
        let nslc = || json!({"net": "TW", "sta": "NACB", "loc": "", "cha": "BHZ"});
        let channel = Nslc::new("TW", "NACB", "", "BHZ");
        assert_eq!(
            command(json!({"type": "new_event"})),
            EngineCommand::NewEvent
        );
        assert_eq!(
            command(json!({"type": "load_catalog_event", "id": "us1000"})),
            EngineCommand::LoadCatalogEvent {
                id: "us1000".into()
            }
        );
        assert_eq!(
            command(json!({"type": "place_pick", "nslc": nslc(), "phase": "P", "time": 12.5})),
            EngineCommand::PlacePick {
                nslc: channel.clone(),
                phase: Phase::P,
                time: 12.5,
            }
        );
        let id = || "p7".to_string();
        assert_eq!(
            command(json!({"type": "move_pick", "id": "p7", "time": 18.0})),
            EngineCommand::MovePick {
                id: id(),
                time: 18.0,
            }
        );
        assert_eq!(
            command(json!({"type": "set_phase", "id": "p7", "phase": "S"})),
            EngineCommand::SetPhase {
                id: id(),
                phase: Phase::S,
            }
        );
        assert_eq!(
            command(json!({"type": "set_uncertainty", "id": "p7", "uncertainty": 0.2})),
            EngineCommand::SetUncertainty {
                id: id(),
                uncertainty: 0.2,
            }
        );
        assert_eq!(
            command(json!({"type": "set_polarity", "id": "p7", "polarity": "Up"})),
            EngineCommand::SetPolarity {
                id: id(),
                polarity: Polarity::Up,
            }
        );
        assert_eq!(
            command(json!({"type": "set_weight", "id": "p7", "weight": 3})),
            EngineCommand::SetWeight {
                id: id(),
                weight: 3,
            }
        );
        assert_eq!(
            command(json!({"type": "delete_pick", "id": "p7"})),
            EngineCommand::DeletePick { id: id() }
        );
        assert_eq!(
            command(json!({"type": "associate_pick", "id": "p7"})),
            EngineCommand::AssociatePick { id: id() }
        );
        assert_eq!(
            command(json!({"type": "unassociate_pick", "id": "p7"})),
            EngineCommand::UnassociatePick { id: id() }
        );
        assert_eq!(
            command(json!({"type": "select_event", "id": "e2"})),
            EngineCommand::SelectEvent { id: "e2".into() }
        );
        assert_eq!(
            command(json!({"type": "remove_event", "id": "e2", "keep_picks": true})),
            EngineCommand::RemoveEvent {
                id: "e2".into(),
                keep_picks: true,
            }
        );
        assert_eq!(
            command(json!({"type": "clear_workspace"})),
            EngineCommand::ClearWorkspace
        );
        // The old channel-keyed form is refused.
        assert!(
            serde_json::from_value::<EventCommand>(
                json!({"type": "delete_pick", "nslc": nslc(), "phase": "P"})
            )
            .is_err()
        );
        assert_eq!(command(json!({"type": "undo"})), EngineCommand::Undo);
        assert_eq!(command(json!({"type": "redo"})), EngineCommand::Redo);
        assert_eq!(
            command(json!({
                "type": "auto_pick",
                "method": "phasenet",
                "channels": [nslc()],
                "t0": 10.0,
                "t1": 20.0
            })),
            EngineCommand::AutoPick {
                method: PickMethod::PhaseNet,
                channels: vec![channel.clone()],
                t0: 10.0,
                t1: 20.0,
            }
        );
        assert_eq!(
            command(json!({
                "type": "auto_pick",
                "method": "sta_lta",
                "channels": [],
                "t0": 1.0,
                "t1": 2.0
            })),
            EngineCommand::AutoPick {
                method: PickMethod::StaLta,
                channels: Vec::new(),
                t0: 1.0,
                t1: 2.0,
            }
        );
        let unknown: EventCommand = serde_json::from_value(json!({
            "type": "auto_pick",
            "method": "aic",
            "channels": [],
            "t0": 1.0,
            "t1": 2.0
        }))
        .unwrap();
        let err = to_engine(unknown).unwrap_err();
        assert!(err.contains("aic"), "{err}");
        assert_eq!(
            command(json!({"type": "locate", "model": "tw_h14", "station_terms": true})),
            EngineCommand::Locate {
                model: "tw_h14".into(),
                station_terms: true,
            }
        );
        assert_eq!(
            command(json!({"type": "compute_magnitudes"})),
            EngineCommand::ComputeMagnitudes
        );
        assert_eq!(
            command(json!({"type": "cancel_job"})),
            EngineCommand::CancelJob
        );
        assert_eq!(
            command(json!({"type": "build_tables3d"})),
            EngineCommand::BuildTables3d
        );
        assert_eq!(
            command(json!({"type": "refresh_catalog"})),
            EngineCommand::RefreshCatalog
        );
        assert_eq!(
            command(json!({"type": "save_event"})),
            EngineCommand::SaveEvent
        );
        assert_eq!(
            command(json!({"type": "open_event", "path": "20261108T135000Z_a.json"})),
            EngineCommand::OpenEvent {
                path: "20261108T135000Z_a.json".into()
            }
        );
        for (name, format) in [
            ("hypo71", ExportFormat::Hypo71),
            ("quakeml", ExportFormat::Quakeml),
            ("json", ExportFormat::Json),
        ] {
            assert_eq!(
                command(json!({"type": "export_event", "format": name})),
                EngineCommand::ExportEvent { format }
            );
        }
        assert!(
            serde_json::from_value::<EventCommand>(
                json!({"type": "export_event", "format": "csv"})
            )
            .is_err()
        );
        assert_eq!(
            command(json!({"type": "list_saved_events"})),
            EngineCommand::ListSavedEvents
        );
        for old in ["analyze_window", "close_event", "analyze_catalog_event"] {
            assert!(
                serde_json::from_value::<EventCommand>(json!({"type": old})).is_err(),
                "{old}"
            );
        }
    }

    fn monitor(value: Value, allow_replay: bool) -> Result<EngineCommand, String> {
        let parsed: MonitorCommand =
            serde_json::from_value(value).map_err(|err| err.to_string())?;
        monitor_to_engine(parsed, allow_replay)
    }

    #[test]
    fn monitor_commands_deserialize_and_map() {
        assert_eq!(
            monitor(json!({"type": "monitor_start"}), false),
            Ok(EngineCommand::MonitorStart)
        );
        assert_eq!(
            monitor(json!({"type": "monitor_stop"}), false),
            Ok(EngineCommand::MonitorStop)
        );
        let settings = json!({
            "type": "monitor_configure",
            "step_s": 10,
            "window_s": 300,
            "notify_magnitude": 2.5,
            "sound": true,
            "autostart": false,
            "exclude": ["TW.KMNB"],
        });
        assert_eq!(
            monitor(settings.clone(), false),
            Ok(EngineCommand::MonitorConfigure(MonitorSettings {
                step_s: 10.0,
                window_s: 300.0,
                notify_magnitude: 2.5,
                sound: true,
                popup: true,
                autostart: false,
                exclude: vec!["TW.KMNB".into()],
            }))
        );
        // Every field is required, and bad values are refused before the engine.
        let mut partial = settings.clone();
        partial.as_object_mut().unwrap().remove("exclude");
        assert!(monitor(partial, false).is_err());
        let mut bad = settings;
        bad["step_s"] = json!(0);
        assert!(monitor(bad, false).unwrap_err().contains("step_s"));
        // Replays are for the bridge and the harness.
        let replay = json!({"type": "monitor_replay", "t0": 100.0, "t1": 760.0, "speed": 20});
        let refused = monitor(replay.clone(), false).unwrap_err();
        assert!(refused.contains("monitor_replay"), "{refused}");
        assert_eq!(
            monitor(replay, true),
            Ok(EngineCommand::MonitorReplay {
                t0: 100.0,
                t1: 760.0,
                speed: 20.0
            })
        );
        assert!(
            monitor(
                json!({"type": "monitor_replay", "t0": 760.0, "t1": 100.0, "speed": 20}),
                true
            )
            .is_err()
        );
        assert!(monitor(json!({"type": "monitor_pause"}), true).is_err());
        assert_eq!(
            monitor(
                json!({"type": "monitor_delete", "id": "20260928182045.10"}),
                false
            ),
            Ok(EngineCommand::MonitorDeleteAutoEvent {
                id: "20260928182045.10".into()
            })
        );
        assert!(monitor(json!({"type": "monitor_delete", "id": "  "}), false).is_err());
        // The event command that opens an automatic event.
        assert_eq!(
            command(json!({"type": "open_auto_event", "id": "20260928182045.10"})),
            EngineCommand::OpenAutoEvent {
                id: "20260928182045.10".into()
            }
        );
    }
}
