//! The app's use of `qn-pipeline`: one shared, thread-safe [`Pipeline`] holding the
//! velocity-model registry (with background 3-D table builds), the station index the
//! locator and magnitudes read, instrument responses, and the PhaseNet model; plus the
//! mapping between the app's command types and the pipeline's.
//!
//! Every method is synchronous and may take a while: the real backend calls them on its
//! worker pool.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use qn_core::{Event, Hypocenter, MagType, Magnitude, Origin, Pick, Station, StationId, Trace};
use qn_locate::LocateConfig;
use qn_magnitude::{MagnitudeConfig, MlConfig};
use qn_picker::{PhaseNet, PhaseNetConfig, Picker, StaLtaConfig, StaLtaPicker};
use qn_pipeline::assoc::{AssocConfig, AssocStation};
use qn_pipeline::autopick::{AutoPickConfig, StationCurves, auto_pick};
use qn_pipeline::grouping::{GroupConfig, group_traces};
use qn_pipeline::locate::{RescanConfig, RescanSource, locate_with_model, locate_with_rescan};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::resp::RespSet;
use qn_pipeline::stations::{StationIndex, parse_station_csv, receiver_id};
use qn_pipeline::workflow::{AutoLocateConfig, WindowConfig, process_window};
use qn_velocity::{BuildParams, BundledModel};

use super::{
    ExportFormat, LocateOptions, PickAssociation, PickMethod, PickParams, RescanInput, TableStatus,
    TheoreticalArrival, TimeWindow, VelocityModelChoice,
};

/// The pipeline's velocity model for the app's choice.
pub fn model_choice(m: &VelocityModelChoice, station_terms: bool) -> ModelChoice {
    let b = match m {
        VelocityModelChoice::ThreeDH14 => BundledModel::TwPsH14_3D,
        VelocityModelChoice::OneD(name) => match name.as_str() {
            "taiwan_1d" => BundledModel::Taiwan1D,
            "swarm_default" => BundledModel::SwarmDefault,
            "taiwan_h14_1d" => BundledModel::TaiwanH14_1D,
            other => BundledModel::from_name(other).unwrap_or(BundledModel::TaiwanH14_1D),
        },
    };
    ModelChoice::new(b).with_terms(station_terms)
}

/// The magnitude settings for the wanted kinds (gdms-eq's service settings: CWA borehole
/// sensors get +0.5 on ML).
pub fn magnitude_config(kinds: &[MagType]) -> MagnitudeConfig {
    let d = MagnitudeConfig {
        ml: Some(MlConfig {
            borehole_corr: 0.5,
            ..MlConfig::default()
        }),
        ..MagnitudeConfig::default()
    };
    let want = |k: MagType| kinds.is_empty() || kinds.contains(&k);
    MagnitudeConfig {
        ml: d.ml.filter(|_| want(MagType::ML)),
        mpd: d.mpd.filter(|_| want(MagType::Mpd)),
        mw: d.mw.filter(|_| want(MagType::Mw)),
        md: d.md.filter(|_| want(MagType::Md)),
        ..d
    }
}

/// Whether the default (Taiwan) association grid covers every station.
pub fn inside_taiwan_grid(stations: &[AssocStation]) -> bool {
    let g = AssocConfig::default();
    stations
        .iter()
        .filter(|s| s.lat.is_finite() && s.lon.is_finite())
        .all(|s| {
            s.lat >= g.lat_min && s.lat <= g.lat_max && s.lon >= g.lon_min && s.lon <= g.lon_max
        })
}

/// Writes `event` in `format` (with `traces` for miniSEED).
pub fn export_bytes(
    format: ExportFormat,
    event: &Event,
    traces: &[Trace],
) -> Result<Vec<u8>, String> {
    let s = |e: qn_pipeline::PipelineError| e.to_string();
    Ok(match format {
        ExportFormat::Hypo71Phase => qn_pipeline::hypo71::hypo71_phase_file(
            std::slice::from_ref(event),
            &qn_pipeline::hypo71::Hypo71Options {
                truncate_codes: true,
            },
        )
        .map_err(s)?
        .into_bytes(),
        ExportFormat::EventJson => qn_pipeline::event_json::event_to_json(event)
            .map_err(s)?
            .into_bytes(),
        ExportFormat::PicksCsv => super::io::picks_csv(event).into_bytes(),
        ExportFormat::QuakeMl => {
            qn_pipeline::quakeml::quakeml(std::slice::from_ref(event)).into_bytes()
        }
        ExportFormat::MiniSeed => qn_pipeline::mseed_export::export_event_mseed(
            event,
            traces,
            30.0,
            60.0,
            false,
            &qn_pipeline::mseed_export::MseedOptions::default(),
        )
        .map_err(s)?,
    })
}

/// What a location run produced.
#[derive(Clone, Debug, PartialEq)]
pub struct LocateOutcome {
    /// The origin.
    pub origin: Origin,
    /// The event's picks after a rescan (`None` without one).
    pub picks: Option<Vec<Pick>>,
}

/// The last automatic picking result: the sources a rescan works on.
#[derive(Clone, Debug, Default)]
struct AutoCache {
    picks: Vec<Pick>,
    curves: Vec<StationCurves>,
    /// The window that was picked.
    window: Option<TimeWindow>,
}

impl AutoCache {
    /// Whether the cache holds a result for the event (its window holds the first pick).
    fn covers(&self, event: &Event) -> bool {
        let first = event
            .picks
            .iter()
            .map(|p| p.time)
            .fold(f64::INFINITY, f64::min);
        (!self.picks.is_empty() || !self.curves.is_empty())
            && self
                .window
                .is_some_and(|w| first.is_finite() && w.start <= first && first <= w.end)
    }
}

/// Shared pipeline state. `Send + Sync`.
pub struct Pipeline {
    registry: ModelRegistry,
    /// Whether the registry builds 3-D tables (a table cache is configured and usable).
    tables_enabled: bool,
    stations: RwLock<StationIndex>,
    resp: RwLock<Option<(PathBuf, Arc<RespSet>)>>,
    pickers: Mutex<Option<(PickerKey, Arc<Picker>)>>,
    /// The last automatic picks and PhaseNet curves (sources for rescans).
    last_auto: Mutex<AutoCache>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PickerKey {
    PhaseNet(f32, f32),
    StaLta(PickParams),
}

impl Pipeline {
    /// A pipeline reading models from `assets/velocity`; with `table_cache`, 3-D tables are
    /// built there in the background (else the 3-D model uses its 1-D fallback). The GDMS
    /// stations (network `TW`) are known from the start.
    pub fn new(assets: &Path, table_cache: Option<&Path>) -> Self {
        Self::with_params(assets, table_cache, BuildParams::default())
    }

    /// [`Self::new`] with the 3-D tables' grid and domain.
    pub fn with_params(assets: &Path, table_cache: Option<&Path>, params: BuildParams) -> Self {
        let vel = assets.join("velocity");
        let (registry, tables_enabled) = match table_cache {
            Some(c) => match ModelRegistry::with_table_cache(&vel, c, params, 2) {
                Ok(r) => (r, true),
                Err(e) => {
                    log::warn!("3-D tables unavailable ({e}); using the 1-D fallback");
                    (ModelRegistry::new(&vel), false)
                }
            },
            None => (ModelRegistry::new(&vel), false),
        };
        let gdms =
            parse_station_csv(super::assets::GDMS_STATIONS_CSV, Some("TW")).unwrap_or_default();
        Self {
            registry,
            tables_enabled,
            stations: RwLock::new(StationIndex::new(gdms)),
            resp: RwLock::new(None),
            pickers: Mutex::new(None),
            last_auto: Mutex::new(AutoCache::default()),
        }
    }

    /// The model registry.
    pub fn registry(&self) -> &ModelRegistry {
        &self.registry
    }

    /// How many stations the index knows.
    pub fn station_count(&self) -> usize {
        self.stations.read().len()
    }

    /// A station from the index.
    pub fn station(&self, id: &StationId) -> Option<Station> {
        self.stations.read().get(id).cloned()
    }

    /// Learns stations (only those with coordinates): new ones are added, known ones keep
    /// what the newcomer lacks (see [`crate::state::merge_station`]).
    pub fn add_stations(&self, stations: &[Station]) {
        let mut idx = self.stations.write();
        for s in stations {
            let merged = crate::state::merge_station(idx.get(&s.id), s.clone());
            if merged.lat.is_finite() && merged.lon.is_finite() {
                idx.insert(merged);
            }
        }
    }

    /// Uses the RESP files in `dir` for instrument responses (`None` forgets them).
    /// Returns how many response epochs were read.
    pub fn set_resp_dir(&self, dir: Option<&Path>) -> Result<usize, String> {
        let mut r = self.resp.write();
        match dir {
            None => {
                *r = None;
                Ok(0)
            }
            Some(d) if r.as_ref().is_some_and(|(p, _)| p == d) => {
                Ok(r.as_ref().map_or(0, |(_, s)| s.len()))
            }
            Some(d) => {
                let set = RespSet::load_dir(d).map_err(|e| e.to_string())?;
                let n = set.len();
                *r = Some((d.to_path_buf(), Arc::new(set)));
                Ok(n)
            }
        }
    }

    /// The channels among `nslcs` without poles and zeros (neither from StationXML nor
    /// from RESP files).
    pub fn missing_responses(&self, nslcs: &[qn_core::Nslc]) -> Vec<qn_core::Nslc> {
        let idx = self.stations.read();
        let resp = self.resp.read();
        let mut out: Vec<qn_core::Nslc> = nslcs
            .iter()
            .filter(|n| {
                let in_resp = resp
                    .as_ref()
                    .is_some_and(|(_, s)| !s.for_station(&n.net, &n.sta).is_empty());
                // A scalar sensitivity (FDSN text) is not enough: Wood-Anderson needs poles
                // and zeros.
                let has = idx.get(&n.station_id()).is_some_and(|st| {
                    st.channels
                        .iter()
                        .any(|c| c.loc == n.loc && c.cha == n.cha && c.paz.is_some())
                });
                !in_resp && !has
            })
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The stations with responses attached (StationXML ones kept, RESP ones added).
    fn stations_with_responses(&self) -> Vec<Station> {
        let all = self.stations.read().stations().to_vec();
        match self.resp.read().as_ref() {
            Some((_, set)) => qn_pipeline::magnitude::with_responses(&all, set),
            None => all,
        }
    }

    /// The picker for a method and its parameters (PhaseNet is built once per threshold
    /// pair and shared).
    pub fn picker(&self, method: PickMethod, p: &PickParams) -> Result<Arc<Picker>, String> {
        let key = match method {
            PickMethod::PhaseNet => PickerKey::PhaseNet(p.p_threshold, p.s_threshold),
            PickMethod::StaLta => PickerKey::StaLta(*p),
        };
        let mut cache = self.pickers.lock();
        if let Some((k, picker)) = cache.as_ref()
            && *k == key
        {
            return Ok(picker.clone());
        }
        let picker = Arc::new(match method {
            PickMethod::PhaseNet => Picker::from(
                PhaseNet::from_onnx_bytes(
                    super::assets::PHASENET_ONNX,
                    PhaseNetConfig {
                        p_threshold: p.p_threshold as f64,
                        s_threshold: p.s_threshold as f64,
                        ..PhaseNetConfig::default()
                    },
                )
                .map_err(|e| e.to_string())?,
            ),
            PickMethod::StaLta => Picker::from(
                StaLtaPicker::new(StaLtaConfig {
                    sta_s: p.sta_s,
                    lta_s: p.lta_s,
                    trigger_on: p.trigger_ratio,
                    ..StaLtaConfig::default()
                })
                .map_err(|e| e.to_string())?,
            ),
        });
        // PhaseNet is the expensive one to build: keep it in preference.
        if matches!(key, PickerKey::PhaseNet(..)) || cache.is_none() {
            *cache = Some((key, picker.clone()));
        }
        Ok(picker)
    }

    /// Automatic picks on the window (one instrument per station, picked in parallel).
    /// The picks (and PhaseNet's curves) are kept as sources for later rescans.
    pub fn auto_pick(
        &self,
        method: PickMethod,
        params: &PickParams,
        window: TimeWindow,
        traces: &[Trace],
    ) -> Result<Vec<Pick>, String> {
        let picker = self.picker(method, params)?;
        let insts = group_traces(
            traces,
            Some((window.start, window.end)),
            &GroupConfig::default(),
        )
        .map_err(|e| e.to_string())?;
        if insts.is_empty() {
            return Err("no station has data in the window".into());
        }
        let cfg = AutoPickConfig {
            keep_curves: method == PickMethod::PhaseNet,
            ..AutoPickConfig::default()
        };
        let idx = self.stations.read();
        let r = auto_pick(&picker, &insts, Some(&idx), None, &cfg);
        drop(idx);
        for f in r.failures() {
            log::warn!(
                "auto-pick {}: {}",
                f.instrument,
                f.error.as_deref().unwrap_or("?")
            );
        }
        let curves = r.curves();
        *self.last_auto.lock() = AutoCache {
            picks: r.picks.clone(),
            curves,
            window: Some(window),
        };
        Ok(r.picks)
    }

    /// Keeps the picks of the best associated event and the grid hypocentre a location
    /// should start from. The full pick pool stays in the rescan cache: this only chooses
    /// what the UI keeps. No event means every pick is rejected.
    ///
    /// Travel times are Taiwan H14 1-D. The grid is [`AssocConfig::around_stations`] (the
    /// Taiwan default extents, pulled in around the stations that have picks).
    pub fn associate_best(&self, picks: &[Pick]) -> Result<(Vec<Pick>, PickAssociation), String> {
        let total = picks.len();
        let none = |rejected: usize| {
            (
                Vec::new(),
                PickAssociation {
                    rejected,
                    events: 0,
                    start: None,
                },
            )
        };
        if total == 0 {
            return Ok(none(0));
        }
        let model = self.resolve(&model_choice(
            &VelocityModelChoice::OneD("taiwan_h14_1d".into()),
            false,
        ))?;
        let idx = self.stations.read();
        let (list, _) = qn_pipeline::assoc::assoc_stations(picks, &idx);
        let cfg = AssocConfig::default().around_stations(&list, 1.0);
        let found = qn_pipeline::assoc::associate(picks, &idx, &model.layered, None, &cfg)
            .map_err(|e| e.to_string())?;
        let events = found.len();
        let Some(best) = found.into_iter().max_by(|a, b| {
            a.score
                .total_cmp(&b.score)
                .then(a.picks.len().cmp(&b.picks.len()))
        }) else {
            return Ok(none(total));
        };
        let start = Hypocenter {
            time: best.origin_time,
            lat: best.lat,
            lon: best.lon,
            depth_km: best.depth_km,
        };
        let rejected = total.saturating_sub(best.picks.len());
        Ok((
            best.picks,
            PickAssociation {
                rejected,
                events,
                start: Some(start),
            },
        ))
    }

    fn resolve(&self, choice: &ModelChoice) -> Result<ResolvedModel, String> {
        self.registry.resolve(choice).map_err(|e| e.to_string())
    }

    /// Queues 3-D table builds for these stations (when the choice is the 3-D model).
    pub fn request_tables(&self, choice: &ModelChoice, ids: &[StationId]) -> usize {
        if !choice.is_3d() {
            return 0;
        }
        let idx = self.stations.read();
        let st: Vec<Station> = ids.iter().filter_map(|i| idx.get(i).cloned()).collect();
        drop(idx);
        self.registry.request_tables(&st)
    }

    /// Whether 3-D tables can be built (a table cache is configured).
    pub fn tables_enabled(&self) -> bool {
        self.tables_enabled
    }

    /// Queues the 3-D tables of these stations now (those the index knows with
    /// coordinates; tables already built or queued are kept). Returns how many stations
    /// were asked for, or why nothing can be built.
    pub fn build_tables(&self, ids: &[StationId]) -> Result<usize, String> {
        if !self.tables_enabled {
            return Err("3-D travel-time tables are unavailable (no table cache)".into());
        }
        let known = {
            let idx = self.stations.read();
            ids.iter().filter(|i| idx.get(i).is_some()).count()
        };
        if known == 0 {
            return Err("none of these stations has known coordinates".into());
        }
        self.request_tables(&model_choice(&VelocityModelChoice::ThreeDH14, false), ids);
        Ok(known)
    }

    /// Progress of the 3-D table builds.
    pub fn table_status(&self) -> TableStatus {
        let p = self.registry.table_progress();
        TableStatus {
            requested: p.requested,
            ready: p.ready,
            building: p.building,
            pending: p.pending,
            failed: p.failed,
        }
    }

    /// Locates the event from its picks; with `options.rescan`, rescans the other stations
    /// on the last automatic picks/curves and relocates. When those are missing or belong to
    /// another window (after a restart, say), they are recomputed from `rescan` first.
    pub fn locate(
        &self,
        event: &Event,
        options: &LocateOptions,
        rescan: Option<&RescanInput>,
        start: Option<Hypocenter>,
    ) -> Result<LocateOutcome, String> {
        let choice = model_choice(&options.model, options.station_terms);
        let ids: Vec<StationId> = event.picks.iter().map(|p| p.nslc.station_id()).collect();
        self.request_tables(&choice, &ids);
        let model = self.resolve(&choice)?;
        let cfg = LocateConfig {
            fixed_depth: options.fix_depth,
            ..LocateConfig::default()
        };
        let idx = self.stations.read();
        let known = event
            .picks
            .iter()
            .filter(|p| idx.get(&p.nslc.station_id()).is_some())
            .count();
        if known < 3 {
            return Err(format!(
                "{known} of {} picks are on stations with known coordinates (3 needed)",
                event.picks.len()
            ));
        }
        if options.rescan {
            drop(idx);
            let covered = self.last_auto.lock().covers(event);
            if !covered
                && let Some(r) = rescan
                && let Err(e) = self.auto_pick(r.method, &r.params, r.window, &r.traces)
            {
                log::warn!("rescan: cannot recompute the automatic picks: {e}");
            }
            return self.locate_cached(event, &model, &cfg, start);
        }
        let origin =
            locate_with_model(event, &idx, &model, &cfg, start).map_err(|e| e.to_string())?;
        Ok(LocateOutcome {
            origin,
            picks: None,
        })
    }

    /// Locates with a rescan on the cached automatic picks/curves (a plain location when
    /// there are none).
    fn locate_cached(
        &self,
        event: &Event,
        model: &ResolvedModel,
        cfg: &LocateConfig,
        start: Option<Hypocenter>,
    ) -> Result<LocateOutcome, String> {
        let idx = self.stations.read();
        {
            let last = self.last_auto.lock();
            let mut sources = Vec::new();
            if !last.curves.is_empty() {
                sources.push(RescanSource::Curves(&last.curves));
            } else if !last.picks.is_empty() {
                sources.push(RescanSource::Picks(&last.picks));
            }
            if !sources.is_empty() {
                let r = locate_with_rescan(
                    event,
                    &idx,
                    model,
                    cfg,
                    start,
                    &sources,
                    &RescanConfig::default(),
                )
                .map_err(|e| e.to_string())?;
                let origin = r.event.origin.clone().ok_or("no origin after the rescan")?;
                return Ok(LocateOutcome {
                    origin,
                    picks: Some(r.event.picks),
                });
            }
        }
        let origin =
            locate_with_model(event, &idx, model, cfg, start).map_err(|e| e.to_string())?;
        Ok(LocateOutcome {
            origin,
            picks: None,
        })
    }

    /// Predicted P and S arrivals at these stations (those the index knows).
    pub fn theoretical(
        &self,
        origin: &Origin,
        stations: &[StationId],
        model: &VelocityModelChoice,
    ) -> Result<Vec<TheoreticalArrival>, String> {
        let choice = model_choice(model, false);
        let idx = self.stations.read();
        let sub = StationIndex::new(stations.iter().filter_map(|i| idx.get(i).cloned()));
        drop(idx);
        let arr = self
            .registry
            .theoretical_arrivals(&choice, &origin.hypo, &sub)
            .map_err(|e| e.to_string())?;
        let by_receiver: std::collections::HashMap<String, StationId> = sub
            .stations()
            .iter()
            .map(|s| (receiver_id(&s.id), s.id.clone()))
            .collect();
        Ok(arr
            .into_iter()
            .filter(|a| a.time.is_finite())
            .filter_map(|a| {
                let station = by_receiver
                    .get(&a.receiver_id)
                    .cloned()
                    .or_else(|| StationId::parse(&a.receiver_id))?;
                Some(TheoreticalArrival {
                    station,
                    phase: a.phase,
                    time: a.time,
                })
            })
            .collect())
    }

    /// Network magnitudes of a located event from raw `traces`.
    pub fn magnitudes(
        &self,
        event: &Event,
        kinds: &[MagType],
        traces: &[Trace],
        model: &VelocityModelChoice,
    ) -> Result<Vec<Magnitude>, String> {
        if event.origin.is_none() {
            return Err("the event has no origin: locate it first".into());
        }
        let m = self.resolve(&model_choice(model, false))?;
        let stations = self.stations_with_responses();
        let mags = qn_pipeline::magnitude::compute_magnitudes(
            event,
            &stations,
            traces,
            Some(&m),
            &[],
            &magnitude_config(kinds),
        );
        if mags.is_empty() {
            return Err("no magnitude could be measured (responses or data missing?)".into());
        }
        Ok(mags)
    }

    /// The whole automatic pipeline over a window: events with picks, origins and
    /// magnitudes, by origin time.
    pub fn auto_locate(
        &self,
        method: PickMethod,
        params: &PickParams,
        options: &LocateOptions,
        window: TimeWindow,
        traces: &[Trace],
    ) -> Result<Vec<Event>, String> {
        let picker = self.picker(method, params)?;
        let choice = model_choice(&options.model, options.station_terms);
        let ids: Vec<StationId> = traces.iter().map(|t| t.nslc.station_id()).collect();
        self.request_tables(&choice, &ids);
        let model = self.resolve(&choice)?;
        let idx = StationIndex::new(self.stations_with_responses());
        let mut list: Vec<AssocStation> = ids
            .iter()
            .filter_map(|id| {
                idx.get(id).map(|s| AssocStation {
                    code: receiver_id(id),
                    lat: s.lat,
                    lon: s.lon,
                    elev_km: s.elev_km(),
                })
            })
            .collect();
        list.sort_by(|a, b| a.code.cmp(&b.code));
        list.dedup_by(|a, b| a.code == b.code);
        let mut locate = AutoLocateConfig::default();
        locate.locate.fixed_depth = options.fix_depth;
        if !inside_taiwan_grid(&list) {
            locate.assoc = AssocConfig::default().around_stations(&list, 1.0);
        }
        let cfg = WindowConfig {
            locate,
            magnitude: Some(magnitude_config(&[])),
            pick: AutoPickConfig {
                keep_curves: method == PickMethod::PhaseNet,
                ..AutoPickConfig::default()
            },
            ..WindowConfig::default()
        };
        let out = process_window(
            traces,
            (window.start, window.end),
            &idx,
            &picker,
            &model,
            &cfg,
        )
        .map_err(|e| e.to_string())?;
        *self.last_auto.lock() = AutoCache {
            picks: out.picks.picks.clone(),
            curves: out.picks.curves(),
            window: Some(window),
        };
        Ok(out.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_choices_map_to_bundled_models() {
        for (m, b) in [
            (
                VelocityModelChoice::OneD("taiwan_1d".into()),
                BundledModel::Taiwan1D,
            ),
            (
                VelocityModelChoice::OneD("taiwan_h14_1d".into()),
                BundledModel::TaiwanH14_1D,
            ),
            (
                VelocityModelChoice::OneD("swarm_default".into()),
                BundledModel::SwarmDefault,
            ),
            (VelocityModelChoice::ThreeDH14, BundledModel::TwPsH14_3D),
            (
                VelocityModelChoice::OneD("nonsense".into()),
                BundledModel::TaiwanH14_1D,
            ),
        ] {
            let c = model_choice(&m, true);
            assert_eq!(c, ModelChoice::new(b).with_terms(true), "{m:?}");
        }
        assert!(model_choice(&VelocityModelChoice::ThreeDH14, false).is_3d());
    }

    #[test]
    fn magnitude_kinds_select_the_configs() {
        let c = magnitude_config(&[MagType::ML]);
        assert!(c.ml.is_some() && c.mw.is_none() && c.mpd.is_none() && c.md.is_none());
        assert_eq!(c.ml.unwrap().borehole_corr, 0.5);
        let all = magnitude_config(&[]);
        assert!(all.ml.is_some() && all.mw.is_some() && all.mpd.is_some());
    }

    #[test]
    fn association_grid_choice() {
        let tw = AssocStation {
            code: "TW.HWA".into(),
            lat: 23.97,
            lon: 121.6,
            elev_km: 0.0,
        };
        let anmo = AssocStation {
            code: "IU.ANMO".into(),
            lat: 34.9,
            lon: -106.5,
            elev_km: 1.8,
        };
        assert!(inside_taiwan_grid(std::slice::from_ref(&tw)));
        assert!(!inside_taiwan_grid(&[tw, anmo]));
    }

    #[test]
    fn picks_without_a_known_station_associate_to_nothing() {
        let p = Pipeline::new(&super::super::assets::assets_dir(), None);
        let (kept, a) = p.associate_best(&[]).unwrap();
        assert!(kept.is_empty() && a.events == 0 && a.rejected == 0 && a.start.is_none());
        let mut pick = qn_core::Pick::manual(
            qn_core::Nslc::new("XX", "NOWHERE", "", "BHZ"),
            qn_core::Phase::P,
            1.0,
        );
        pick.source = qn_core::PickSource::StaLta;
        let (kept, a) = p.associate_best(std::slice::from_ref(&pick)).unwrap();
        assert!(kept.is_empty());
        assert!(a.start.is_none());
        assert_eq!((a.events, a.rejected), (0, 1));
    }

    #[test]
    fn stations_locate_and_theoretical_arrivals() {
        let p = Pipeline::new(&super::super::assets::assets_dir(), None);
        assert!(p.station_count() > 100, "GDMS stations are known");
        let hwa = p.station(&StationId::new("TW", "HWA")).unwrap();
        // Stations without coordinates are not learnt; with them, they are.
        let mut far = Station::new("XX", "FAR", f64::NAN, f64::NAN, 0.0);
        p.add_stations(std::slice::from_ref(&far));
        assert!(p.station(&far.id).is_none());
        far.lat = 10.0;
        far.lon = 10.0;
        p.add_stations(&[far]);
        assert!(p.station(&StationId::new("XX", "FAR")).is_some());

        // Picks from a quake near Hualien in the H14 1-D model; locate recovers it.
        let truth = qn_core::Hypocenter {
            time: 1.79e9,
            lat: 23.9,
            lon: 121.7,
            depth_km: 12.0,
        };
        let names = ["HWA", "EGC", "SHUL", "ESL", "ETM", "ECB", "TTN", "ILA"];
        let ids: Vec<StationId> = names
            .iter()
            .map(|s| StationId::new("TW", s))
            .filter(|i| p.station(i).is_some())
            .collect();
        assert!(ids.len() >= 6, "{ids:?}");
        let vm = VelocityModelChoice::OneD("taiwan_h14_1d".into());
        let origin = Origin {
            hypo: truth,
            ..Default::default()
        };
        let arr = p.theoretical(&origin, &ids, &vm).unwrap();
        assert_eq!(arr.len(), 2 * ids.len());
        let mut ev = Event::default();
        for a in &arr {
            let cha = if a.phase == qn_core::Phase::P {
                "HHZ"
            } else {
                "HHE"
            };
            ev.picks.push(Pick::manual(
                qn_core::Nslc::new(&a.station.net, &a.station.sta, "", cha),
                a.phase,
                a.time,
            ));
        }
        let opts = LocateOptions {
            model: vm.clone(),
            ..Default::default()
        };
        let out = p.locate(&ev, &opts, None, Some(truth)).unwrap();
        let h = out.origin.hypo;
        let d = qn_core::geo::distance_km(h.lat, h.lon, truth.lat, truth.lon);
        assert!(
            d < 1.0 && (h.depth_km - truth.depth_km).abs() < 2.0,
            "{h:?}"
        );
        assert!((h.time - truth.time).abs() < 0.2);
        assert!(out.picks.is_none());
        // Too few picks on known stations.
        let few = Event {
            picks: ev.picks[..2].to_vec(),
            ..Default::default()
        };
        assert!(p.locate(&few, &opts, None, None).is_err());
        let _ = hwa;
        // Magnitudes need an origin.
        assert!(p.magnitudes(&Event::default(), &[], &[], &vm).is_err());
        assert_eq!(p.table_status(), TableStatus::default());
    }

    #[test]
    fn export_formats() {
        let mut ev = Event::default();
        ev.picks.push(Pick::manual(
            qn_core::Nslc::new("TW", "HWA", "", "HHZ"),
            qn_core::Phase::P,
            1.79e9,
        ));
        for f in [
            ExportFormat::Hypo71Phase,
            ExportFormat::EventJson,
            ExportFormat::PicksCsv,
            ExportFormat::QuakeMl,
        ] {
            let b = export_bytes(f, &ev, &[]).unwrap();
            assert!(!b.is_empty(), "{f:?}");
        }
        let json =
            String::from_utf8(export_bytes(ExportFormat::EventJson, &ev, &[]).unwrap()).unwrap();
        assert_eq!(qn_pipeline::event_json::event_from_json(&json).unwrap(), ev);
        let tr = Trace::new(
            qn_core::Nslc::new("TW", "HWA", "", "HHZ"),
            1.79e9 - 10.0,
            100.0,
            vec![1.0; 3000],
        );
        let ms = export_bytes(ExportFormat::MiniSeed, &ev, &[tr]).unwrap();
        assert!(!qn_mseed::read_traces(&ms).unwrap().is_empty());
        assert!(export_bytes(ExportFormat::MiniSeed, &Event::default(), &[]).is_err());
    }

    #[test]
    fn resp_directories_and_missing_responses() {
        let p = Pipeline::new(&super::super::assets::assets_dir(), None);
        let n = qn_core::Nslc::new("TW", "HWA", "00", "HHZ");
        assert_eq!(
            p.missing_responses(std::slice::from_ref(&n)),
            vec![n.clone()]
        );
        assert!(p.set_resp_dir(Some(Path::new("/no/such/dir"))).is_err());
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../qn-pipeline/tests/fixtures/resp");
        let k = p.set_resp_dir(Some(&dir)).unwrap();
        assert!(k > 50, "{k}");
        assert_eq!(p.set_resp_dir(Some(&dir)).unwrap(), k, "cached");
        assert!(p.missing_responses(std::slice::from_ref(&n)).is_empty());
        assert_eq!(p.set_resp_dir(None).unwrap(), 0);
    }
}
