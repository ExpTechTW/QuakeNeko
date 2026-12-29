import { Channel, invoke } from "@tauri-apps/api/core"

import { civilFromDays, preferredMagnitude } from "../event/format.ts"
import type { KeyCombo } from "../state/keybindings.ts"
import type { SpectroDbRange, SpectroPalette } from "../wave/spectro.ts"
import type { Frame } from "./frame.ts"
import {
  checkDiscordSettings,
  defaultDiscordLimits,
  defaultDiscordSettings,
  maskWebhookUrl,
  parseWebhookUrl,
  WEBHOOK_URL_RULE,
  type DiscordLimits,
  type DiscordSettings,
  type DiscordTarget,
} from "./discord.ts"
import { nslcKey, normLoc, stationKey, toNslc } from "./nslc.ts"
import { historySourcesOf } from "./sources.ts"
import type {
  DataSourceConfig,
  HistorySourceOption,
  SourceStatusView,
  SourceTestResult,
} from "./sources.ts"
import type {
  TsunamiDataView,
  TsunamiRequest,
  TsunamiRunView,
} from "./tsunami.ts"
import { tsunamiClient, type TsunamiClient } from "./tsunamiClient.ts"
import { MockTsunami } from "./tsunamiMock.ts"

export type {
  DataSourceConfig,
  HistorySourceOption,
  SourceProtocol,
  SourceStatusView,
  SourceTestResult,
} from "./sources.ts"
export type {
  DiscordLimits,
  DiscordSettings,
  DiscordTarget,
  ImageTheme,
  UpdateMode,
  WebhookConfig,
} from "./discord.ts"

export interface HistorySourceCatalog {
  id: string
  stations: Station[]
  error: string | null
}

/** One deduplicated station entry in the one-time local global catalog. */
export interface GlobalStationEntry {
  net: string
  sta: string
  lat: number
  lon: number
  elev_m: number
  name: string
  active: boolean
  end_year: number | null
}

/**
 * The channels a history fetch asks one archive for, by the id
 * `ConfigView.history_sources` lists it under. The engine resolves the
 * endpoint, protocol, filter and the fallback sources from its settings
 * (docs/STATE.md, "History sources").
 */
export interface HistoryFetchTarget {
  source_id: string
  /** `NET.STA.LOC.CHA`; `NET.STA.*.*` picks a whole station. */
  channels: string[]
}

export interface HistoryRegionProbeParams {
  /** Ids of `ConfigView.history_sources`; the engine skips any other. */
  sourceIds: string[]
  minLat: number
  maxLat: number
  minLon: number
  maxLon: number
  t0: number
  t1: number
}

/** One NSLC, in the shape `ViewportSpec` deserializes. */
export interface Nslc {
  net: string
  sta: string
  loc: string
  cha: string
}

export type RowKind = "wave" | "spectrogram" | "spectra" | "particle_motion"

export interface RowSpec {
  nslc: Nslc
  kind: RowKind
  /** Per-row spectrogram STFT window length in seconds (default 2 s). */
  spectro_window_s?: number
}

export type TimeWindow =
  { kind: "live"; span_s: number } | { kind: "fixed"; t0: number; t1: number }

/**
 * Butterworth display filter, order 4, causal (as v1, so onsets get no
 * acausal precursor). Mirrors the Rust
 * `WaveFilter` (`#[serde(tag = "kind", rename_all = "snake_case")]`).
 */
export type WaveFilter =
  | { kind: "none" }
  | { kind: "highpass"; low_hz: number; order?: number; zero_phase?: boolean }
  | { kind: "lowpass"; high_hz: number; order?: number; zero_phase?: boolean }
  | {
      kind: "bandpass"
      low_hz: number
      high_hz: number
      order?: number
      zero_phase?: boolean
    }

export interface ViewportSpec {
  id: string
  rows: RowSpec[]
  window: TimeWindow
  px_width: number
  display: {
    utc_offset_secs: number
    filter?: WaveFilter
    axis_px_width?: number
  }
}

/** `end` of null follows now. `lines` is the line count, capped at 288. */
export interface HelicorderSpec {
  id: string
  nslc: Nslc
  line_s: number
  lines: number
  end: number | null
  px_width: number
  display: {
    utc_offset_secs: number
    filter?: WaveFilter
    axis_px_width?: number
  }
  kind?: RowKind
  spectro_window_s?: number
}

export const HELICORDER_ID = "helicorder"

interface StationChannel {
  loc: string
  cha: string
  sensitivity?: number | null
  paz?: unknown | null
}

export interface Station {
  id: { net: string; sta: string }
  name: string
  lat?: number
  lon?: number
  channels: StationChannel[]
}

/**
 * Event commands. `type` strings match the Rust `EventCommand` serde names.
 * There is always exactly one current event; there is no Monitor/Analyze mode.
 * Every pick command works at any time, whatever the wave window shows.
 */
export type EventCommand =
  /** Adds an empty event to the workspace and makes it current. */
  | { type: "new_event" }
  /**
   * Adds a catalogue earthquake to the workspace as the current event (or
   * selects it when already there): sets `reference` and `scope` (the engine
   * picks the stations nearest the epicentre).
   */
  | { type: "load_catalog_event"; id: string }
  /**
   * Places a pick for the current event: moves the current event's pick of
   * that phase at that station when it has one, else creates a new pick
   * associated to the current event.
   */
  | { type: "place_pick"; nslc: Nslc; phase: "P" | "S"; time: number }
  /** Pick edits take the pick `id`. Editing an automatic pick turns it manual. */
  | { type: "move_pick"; id: string; time: number }
  | { type: "set_phase"; id: string; phase: "P" | "S" }
  | { type: "set_uncertainty"; id: string; uncertainty: number }
  | {
      type: "set_polarity"
      id: string
      polarity: "Up" | "Down" | "Unknown"
    }
  | { type: "set_weight"; id: string; weight: number }
  | { type: "delete_pick"; id: string }
  /**
   * Associates a pick with the current event. The current event's other pick
   * of that phase at that station, if any, becomes unassociated.
   */
  | { type: "associate_pick"; id: string }
  /** Makes a pick unassociated (it stays in the workspace). */
  | { type: "unassociate_pick"; id: string }
  /** Makes a workspace event the current one. */
  | { type: "select_event"; id: string }
  /**
   * Removes an event from the workspace (the page confirms first when it is
   * `dirty`). `keep_picks`: its picks become unassociated; else they are deleted.
   */
  | { type: "remove_event"; id: string; keep_picks: boolean }
  /** Removes every pick and event (the page confirms first when any is dirty). */
  | { type: "clear_workspace" }
  | { type: "undo" }
  | { type: "redo" }
  /**
   * Auto-picks `[t0, t1]` on `channels` (the wave rows on screen; the engine
   * adds the other components of each instrument) and makes that the scope.
   * Manual picks are kept; earlier automatic picks are replaced.
   */
  | {
      type: "auto_pick"
      channels: Nslc[]
      t0: number
      t1: number
    }
  | { type: "locate"; model: string; station_terms: boolean }
  /**
   * 加入全球測站: the session's FDSN station service lists the global
   * broadband stations 2°–100° from the origin, at most 30 are added to the
   * scope for azimuthal coverage (with their records and responses), then
   * the magnitudes are computed. Its progress stages are `global_query` and
   * `global_adding`; `global_stations` in the view says when it is refused.
   */
  | { type: "add_global_stations" }
  | { type: "cancel_job" }
  | { type: "build_tables3d" }
  | { type: "refresh_catalog" }
  /** Writes the event as JSON into the event folder; sets `path`, clears `dirty`. */
  | { type: "save_event" }
  /**
   * Saves these events of the workspace, also while a job runs. The current
   * event stays the current one.
   */
  | { type: "save_events"; ids: string[] }
  /** Opens a saved event (a `path` from the `saved_events` notice). */
  | { type: "open_event"; path: string }
  /** Writes the event in another format next to the saved JSON. */
  | { type: "export_event"; format: "hypo71" | "quakeml" | "json" }
  /** Asks for a fresh `saved_events` notice. */
  | { type: "list_saved_events" }
  /**
   * Adds an automatic event (an `id` from the `auto_events` notice) to the
   * workspace as the current event, or selects it when already there: its
   * picks, origin and magnitudes, its stations as the scope. Saving it writes
   * a normal saved event; the automatic file is left as it is.
   */
  | { type: "open_auto_event"; id: string }

/** One pick of the workspace (docs/DESIGN.md, "Workspace"). */
export interface PickItem {
  /** Engine-assigned, unique in the workspace, never reused. */
  id: string
  /** The event it belongs to; null = unassociated. */
  event_id: string | null
  nslc: string
  phase: string
  time: number
  uncertainty: number | null
  weight: number
  polarity: string
  /** "Manual" or "Automatic". */
  source: string
  /** "auto" (the automatic picker) or "manual". */
  method: string
  /** Model probability for automatic picks (0-1). */
  probability: number | null
}

/**
 * What decided an origin's depth (`qn_core::DepthSource`): `free` solved
 * from the arrival times, `depth_phases` from teleseismic pP/sP, or for a
 * held one (`depth_fixed`) `seismicity_prior` (the median depth of past
 * earthquakes there), `conventional` (33 km, where past seismicity gives
 * none) or `user` (fixed by hand).
 */
export type DepthSource =
  "free" | "depth_phases" | "seismicity_prior" | "conventional" | "user"

/**
 * Mirrors `DepthPhasesView`: what the teleseismic depth-phase step found
 * for an origin whose depth the arrival times could not resolve. Measured:
 * the stations stacked, the depth (km) and its reported error (km, the
 * stack's uncertainty and a 10 km systematic term combined, as `erz_km`).
 * Not measured: the step's message, `深度相位：無法判定（…）`.
 */
export type DepthPhasesSummary =
  | { n_stations: number; depth_km: number; uncertainty_km: number }
  | { reason: MessageView }

/** One event of the workspace, for the event list and the map. */
export interface WorkspaceEvent {
  id: string
  /** Display number `#n`: origin-time order, else first-pick-time order. */
  number: number
  /** Origin time, else the first pick time; null when empty. */
  time: number | null
  lat: number | null
  lon: number | null
  depth_km: number | null
  /** The origin's depth was held fixed (see `EventView.origin.depth_fixed`). */
  depth_fixed: boolean
  /** What decided the origin's depth; `free` without an origin. */
  depth_source: DepthSource
  /** The engine's headline magnitude (`EventView.magnitudes[].preferred`). */
  magnitude: HeadlineMagnitude | null
  quality: string | null
  n_picks: number
  n_stations: number
  located: boolean
  unreliable?: boolean
  origin_stale: boolean
  dirty: boolean
  /** Changed by the user, saved, or opened from a file, the catalogue or the monitor. */
  edited: boolean
  /** Catalogue id when it came from the catalogue. */
  reference: string | null
  auto_id: string | null
  path: string | null
}

export interface MessageView {
  key: string
  args: Record<string, string>
}

/**
 * Why a magnitude is only a lower bound: the Brune spectral Mw reached 6.0
 * (`spectral_saturation`), the fitted Mw corner frequency is at most twice
 * the lowest usable frequency (`corner_below_band`), the stress drop the
 * fitted Mw corner implies exceeds 100 MPa, so the corner is not the
 * source's and the plateau lies below the band (`stress_drop_implausible`),
 * the lowest fitted frequency sits at the 0.2 Hz floor at most stations and
 * the Brune corner of an event this size lies below twice that floor
 * (`plateau_below_band`), the 3 s P-window Pd
 * saturates at Mpd 6.0 (`pd_saturation`), Wood-Anderson ML / ML* saturate
 * at 6.5 (`ml_saturation`), the 5 s displacement Mj saturates at 8.0
 * (`mj_saturation`); of the IASPEI teleseismic scales, mb at 6.0
 * (`mb_saturation`), mB_BB, Ms_20 and Ms_BB at 8.0 (`mb_bb_saturation`,
 * `ms_20_saturation`, `ms_bb_saturation`); the P-wave moment magnitude Mwp
 * at 7.5 (`mwp_saturation`).
 */
export type MagnitudeBoundReason =
  | "spectral_saturation"
  | "corner_below_band"
  | "stress_drop_implausible"
  | "plateau_below_band"
  | "pd_saturation"
  | "ml_saturation"
  | "mj_saturation"
  | "mb_saturation"
  | "mb_bb_saturation"
  | "ms_20_saturation"
  | "ms_bb_saturation"
  | "mwp_saturation"

/**
 * An event's one magnitude (the engine's headline: ML, ML*, Mw, Mw*, the
 * teleseismic moment magnitude, …), as the event list, the monitor and the
 * role chip show it.
 */
export interface HeadlineMagnitude {
  value: number
  type: string
  /**
   * The method saturates here: the true magnitude may be larger (`≥6.6`).
   * Always sent by the engine; absent (false) in older payloads.
   */
  lower_bound?: boolean
  /**
   * Why the value may be inaccurate (`EventView.magnitudes[].warnings` of
   * the headline row); absent or empty when none.
   */
  warnings?: MessageView[]
}

export interface FocalPlaneView {
  strike: number
  dip: number
  rake: number
}

export interface MagnitudeDiagnosticView {
  mag_type: string
  /**
   * `no_response`, `too_few_stations`, … ; `out_of_range` (detail: the
   * distance limit, `≤150 km`), `saturated` (Md only; detail `above_limit`
   * or `record_limited`), `record_starts_late` (triggered records; detail:
   * how long before P a record must start, `22 s`), `record_ends_early`
   * (detail `coda` or `peak` when that is what was cut off),
   * `no_broadband` (only short-period sensors). The teleseismic scales
   * (mb, mB_BB, Ms_20, Ms_BB) add `too_deep` (Ms; detail `≤60 km`),
   * `wrong_band` (no vertical seismometer of a usable band),
   * `period_out_of_range` (detail: the range, `18–22 s`) and
   * `no_data_in_window` (detail: how many seconds after the origin the
   * records would have to reach, `1455`); their `out_of_range` detail is in
   * degrees (`20°–100°`). Mww (the W phase) adds `record_too_short` (detail:
   * the epoch second by which enough records will exist, `1800001215`),
   * `greens_failed` (detail: the error) and `poor_fit` (detail: the misfit,
   * `0.84`); its `out_of_range` detail is `5°–90°`, and its `no_response`
   * and `too_few_stations` detail the stations left out, by why, most
   * first: `code=count` joined with `;` (`no_poles_zeros=8;gaps=2`).
   */
  reason: string
  detail?: string | null
  n_valid: number
  min_stations: number
}

/**
 * A channel's QC finding; each has its label `qc.reason_<reason>`. Every
 * reason is a fault that excludes the channel except `teleseismic`: the
 * instrument is healthy and recording a distant earthquake's long-period
 * waves (`isQcFault`).
 */
export type QcReason =
  "dead_channel" | "clipped" | "baseline_drift" | "teleseismic"

/**
 * Whether a QC reason (`QcReason`) is a fault that excludes the channel:
 * every reason but `teleseismic`; no reason is none.
 */
export function isQcFault(reason: string | null | undefined): boolean {
  return Boolean(reason) && reason !== "teleseismic"
}

interface QcMetrics {
  issue: QcReason | null
  sample_count: number
  finite_count: number
  sample_rate: number
  duration_s: number
  min: number | null
  max: number | null
  mean: number | null
  rms: number | null
  peak_to_peak: number | null
  all_integer: boolean
  same_consecutive_pct: number
  clipped_pct: number
  local_ac_2s: number | null
  baseline_iqr_2s: number | null
  baseline_p95_2s: number | null
  baseline_p95_10s: number | null
  drift_iqr_ratio: number | null
  drift_p95_ratio: number | null
  drift_10s_ratio: number | null
  /** The teleseismic test's features; null unless a drift rule fired. */
  lp_hf_db: number | null
  ulp_lp_db: number | null
  block_median_crossings: number | null
  block_median_trend_r2: number | null
}

/** Where a channel's samples came from; each has its label `cd.mode_<mode>`. */
export type ChannelSourceMode = "live" | "file" | "history"

interface ChannelSourceInfo {
  mode: ChannelSourceMode | string
  name: string
  protocol: string
  endpoint: string
  files: string[]
  latency_s: number | null
}

interface ChannelBufferInfo {
  start: number | null
  end: number | null
  duration_s: number
  segments: number
  gaps: number
  samples: number
  inspect_t0: number | null
  inspect_t1: number | null
}

/** How a channel's response was found; each has its label `cd.resp_<status>`. */
export type ResponseMatchStatus =
  "matched_db" | "matched_metadata" | "out_of_range" | "missing"

interface ChannelResponseDetails {
  status: ResponseMatchStatus | string
  format: string
  source_file: string
  sensitivity: number | null
  sensitivity_freq: number | null
  input_units: string
  epoch_start: number | null
  epoch_end: number | null
  stage_count: number
  has_paz: boolean
  zeros_count: number
  poles_count: number
  normalization_a0: number | null
  available_epochs: {
    start: number
    end: number | null
    source_file: string
    format: string
  }[]
  /** `matched_db` from a temporary epoch. */
  temporary: boolean
}

interface ChannelEventPickInfo {
  phase: string
  time: number
  nslc: string
  method: string
  weight: number
  residual: number | null
  used: boolean
}

interface ChannelEventInfo {
  has_origin: boolean
  dist_km: number | null
  azimuth_deg: number | null
  used_in_locate: boolean
  used_in_magnitudes: string[]
  picks: ChannelEventPickInfo[]
}

export interface ChannelDetailsReport {
  nslc: string
  net: string
  sta: string
  loc: string
  cha: string
  station_name: string
  lat: number | null
  lon: number | null
  elev_m: number | null
  sample_rate: number | null
  azimuth: number | null
  dip: number | null
  sibling_channels: string[]
  source: ChannelSourceInfo
  buffer: ChannelBufferInfo
  qc_status: "pass" | QcReason | "no_data" | string
  station_qc_issue: string | null
  qc: QcMetrics | null
  response: ChannelResponseDetails
  event: ChannelEventInfo
}

export interface CmtFitView {
  station: string
  loc: string
  dist_km: number
  az_deg: number
  shift_s: number
  window_from_s: number
  window_len_s: number
  /** Per-component correlation coefficient (`[N, E, Z]`). */
  cc: [number | null, number | null, number | null]
  /** Downsampled observed displacement traces (`[N, E, Z]`). */
  obs: [number[] | null, number[] | null, number[] | null]
  /** Downsampled synthetic displacement traces (`[N, E, Z]`). */
  syn: [number[] | null, number[] | null, number[] | null]
}

interface StationQcIssue {
  station: string
  reason: string
}

interface ChannelQcIssue {
  nslc: string
  reason: string
}

export interface CmtView {
  lat: number
  lon: number
  depth_km: number
  shift_s: number
  mt: [number, number, number, number, number, number]
  m0: number
  mw: number | null
  dc: number
  plane1: FocalPlaneView
  plane2: FocalPlaneView
  vr: number | null
  n_sta: number
  n_comp: number
  gap_deg: number | null
  band_lo: number
  band_hi: number
  quality: string
  fits?: CmtFitView[]
}

/**
 * Mirrors `WphaseView`: the W-phase moment tensor (Mww) as a `CmtView` —
 * `mw` is Mww, `depth_km` the centroid depth its depth search chose,
 * `shift_s` the centroid delay, `band_lo` / `band_hi` the W passband
 * (Hz), `n_sta` the stations used — and its misfit (the RMS residual over
 * the RMS data, 0–1).
 */
export interface WphaseView extends CmtView {
  misfit: number | null
}

/**
 * The stages of an event job (`EventSession::set_progress` in qn-engine);
 * each has its label `job.<stage>`.
 */
export type JobStage =
  | "loading"
  | "model"
  | "picking"
  | "associating"
  | "locating"
  | "magnitudes"
  | "global_query"
  | "global_adding"
  | "far_picking"
  | "far_repicking"
  | "depth_phases"
  | "greens"
  | "centroid"

/** Mirrors `ProgressView`. `total` 0 means the bar is indeterminate. */
export interface ProgressView {
  stage: JobStage | string
  done: number
  total: number
  /**
   * Per-station state of the running stage, for the read heads on the plot
   * (DESIGN.md "Read heads"). Empty when the stage has no per-station work.
   */
  rows: ProgressRow[]
}

/** One station of a running job. `station` is `NET.STA`. */
export interface ProgressRow {
  station: string
  state: "waiting" | "running" | "done" | "failed"
  /**
   * How far the engine has really read this station: the end (epoch s) of
   * the last auto-picker window it finished. Null when the stage has no time
   * position (magnitudes) or nothing is finished yet.
   */
  t: number | null
  /** The failure text when `state` is `failed`. */
  error: string | null
}

/** Mirrors `EventView` in `qn-engine`. Numbers that were not determined are null. */
export interface EventView {
  /** Changes on every edit, job result, open or new event. */
  revision: number
  /** True when there are edits since the last save or open. */
  dirty: boolean
  /** File name in the event folder after a save or open, else null. */
  path: string | null
  /**
   * The automatic event this one was opened from (`open_auto_event`), kept
   * through edits and saves; null after `new_event`, `open_event` or
   * `load_catalog_event`.
   */
  auto_id: string | null
  /**
   * What auto-pick, data loading and magnitudes work on: the auto-pick window,
   * the catalogue window, or the span around the picks. `channels` are full
   * NSLC strings including the components added by the engine.
   */
  scope: { t0: number; t1: number; channels: string[] } | null
  /** The catalogue earthquake this event was loaded from, for comparison. */
  reference: {
    catalog_id: string
    time: number
    lat: number
    lon: number
    depth_km: number | null
    magnitude: number | null
    mag_type: string | null
    place: string
  } | null
  /** Picks changed after the last location: the origin is kept but outdated. */
  origin_stale: boolean
  /** Picks or origin changed after the magnitudes were computed. */
  magnitudes_stale: boolean
  /** The current event's picks. */
  picks: PickItem[]
  /** Every other pick: other events' picks and unassociated ones. */
  other_picks: PickItem[]
  /** Every workspace event, current one included, in `number` order. */
  events: WorkspaceEvent[]
  /** The current event's id (always one of `events`). */
  current_id: string
  /** How many picks belong to no event. */
  unassociated: number
  origin: {
    time: number | null
    lat: number | null
    lon: number | null
    depth_km: number | null
    /**
     * The locator held the depth at `depth_km` (a regional location whose
     * stations cannot resolve it): not a measured depth, and `erz_km` means
     * nothing. Shown as held with where it came from, `33 km（固定）`,
     * `48.6 km（區域歷史深度）` (`depthText` in `event/format.ts`).
     */
    depth_fixed: boolean
    /** What decided the depth. */
    depth_source: DepthSource
    rms: number | null
    erh_km: number | null
    erz_km: number | null
    gap_deg: number | null
    dmin_km: number | null
    quality: string
    quality_fit: string
    quality_geometry: string
    n_stations: number
    n_p: number
    n_s: number
    velocity_model: string
    unreliable: boolean
    arrivals: {
      nslc: string
      phase: string | null
      distance_km: number | null
      azimuth: number | null
      residual: number | null
      weight: number | null
      used: boolean
      /** gdms-eq arrival location circle radius (`dist_km + residual / dtdd`), km. */
      radius_km?: number | null
    }[]
    /**
     * What the depth-phase step found for this origin; absent when it did
     * not run (the depth was resolved, or no distant station had a P).
     */
    depth_phases?: DepthPhasesSummary
  } | null
  magnitudes: {
    mag_type: string
    value: number | null
    uncertainty: number | null
    n_used: number
    /** Deduplicated `NET.STA` codes of stations used in this magnitude. */
    stations?: string[]
    /**
     * The value is a lower bound: the method saturates, the true magnitude
     * may be larger. Always sent by the engine; absent in older payloads.
     */
    lower_bound?: boolean
    /**
     * The epicentre is outside the region the scale was calibrated on
     * (Taiwan for ML / ML*, Japan for Mj), so the value is indicative only.
     */
    out_of_region?: boolean
    /** Mj only: the focus is deeper than the formula's 60 km. */
    deep_source?: boolean
    /** Why `lower_bound` is set; null (or absent) otherwise. */
    bound_reason?: MagnitudeBoundReason | null
    /**
     * Why the value may be inaccurate, apart from a lower bound: one
     * message per reason (`event.mag_warning.*`, its numbers formatted by
     * the engine). Absent or empty when none.
     */
    warnings?: MessageView[]
    /**
     * The event's headline magnitude, by the engine's one rule (ML, ML*,
     * Mw, Mw*, Mww, the teleseismic moment magnitude, Md, Mpd, Mj, the
     * teleseismic scales; a lower bound gives way): exactly one row has it
     * when any value is finite. Always sent by the engine; absent in older
     * payloads. Read it through `preferredMagnitude`.
     */
    preferred?: boolean
  }[]
  /** Diagnostics explaining why uncomputed magnitudes could not be determined. */
  magnitude_diagnostics?: MagnitudeDiagnosticView[]
  cmt?: CmtView | null
  /** The W-phase moment tensor (Mww); absent in older payloads. */
  wphase?: WphaseView | null
  prerequisites: {
    locate: MessageView | null
    autopick: MessageView | null
    magnitudes: MessageView | null
  }
  global_stations: GlobalStationsView
  /**
   * The job that locks edits, if one runs. The magnitude run is never here:
   * it locks nothing (`measuring`).
   */
  pending: string | null
  /** Set only while `pending` is set. Null when nothing is running. */
  progress: ProgressView | null
  /**
   * The magnitude run, while it waits for its data (`loading`) or measures
   * (`magnitudes`; `greens` while the W phase's Green's functions come,
   * counted, then `centroid` while those of its centroid-depth search
   * come, the total growing when the search widens). It locks nothing:
   * the engine drops its result when the
   * event changed meanwhile and measures again.
   */
  measuring?: ProgressView | null
  message: MessageView | null
  /** Picks the last auto-pick left unassociated; null before any auto-pick. */
  rejected: number | null
  /** Events the last auto-pick created or extended; null before any auto-pick. */
  associated: number | null
  tables: {
    requested: number
    ready: number
    pending: number
    building: number
    failed: number
  }
  fallback_1d: boolean
  /** How many `save_events` the engine has answered. */
  saves: number
  /** Why the last of them could not save every event. */
  save_failure: MessageView | null
}

/** Mirrors `GlobalStationsView`: 加入全球測站 (`add_global_stations`) in the view. */
interface GlobalStationsView {
  /**
   * Why it cannot run now: `event.busy`, `event.locate_first`,
   * `event.global_stations_all_in_scope` (every station listed for this
   * origin is in the scope or gave nothing), `event.global_stations_no_fdsn`
   * (no FDSN station service); null when it can.
   */
  block: MessageView | null
  /** The origin was located in a global table: the locate section offers it. */
  suggested: boolean
}

/** One catalogue earthquake. Missing numbers arrive as JSON null. */
export interface CatalogItem {
  id: string
  time: number
  lat: number
  lon: number
  depth_km: number | null
  magnitude: number | null
  mag_type: string | null
  place: string
}

/** The latest catalogue notice. `items` stay in the order the engine sent. */
export interface CatalogView {
  state: string
  items: CatalogItem[]
  fetched_at: number | null
  message: MessageView | null
}

export type EngineNotice =
  | { type: "status"; source: string; phase: string; detail: string }
  | { type: "stations"; stations: Station[] }
  | {
      type: "stats"
      packets_per_s: number
      median_latency_s: number | null
      now: number
      ntp: { synced: boolean; offset_s: number; server: string }
      latency: { nslc: Nslc; latency_s: number }[]
    }
  | { type: "problem"; message: string }
  | { type: "event"; event: EventView }
  | { type: "catalog"; catalog: CatalogView }
  | { type: "saved_events"; dir: string; items: SavedEvent[] }
  /** The auto monitor's state: at startup, on every change, at most 1 Hz. */
  | { type: "monitor"; monitor: MonitorView }
  /** Every automatic event of the last 7 days, newest first: at startup and on any change. */
  | { type: "auto_events"; items: AutoEventItem[] }
  /**
   * Sent once per event, when its magnitude first reaches the notification
   * threshold (never for a withdrawn event, never for one without a magnitude).
   */
  | { type: "monitor_alert"; event: AutoEventItem }
  /** Live auto-monitor read-head scan progress (`null` when idle). */
  | { type: "monitor_scan"; scan: MonitorScanView | null }
  /** Current P/S picks held by the monitor within its rolling window. */
  | { type: "monitor_picks"; picks: MonitorPickItem[] }
  /** gdms-eq arrival location circles for the newest active automatic event. */
  | { type: "monitor_circles"; circles: MonitorCirclesView | null }
  /** Local waveform files were loaded in offline file mode. */
  | { type: "mseed_loaded"; mseed: MseedLoadedView }
  /** Historical FDSN / WaveServer fetch state changed in History mode. */
  | { type: "history"; history: HistoryView }
  /** Per-source live connection statuses across all configured sources. */
  | { type: "sources"; sources: SourceStatusView[] }
  /** Stations & channels flagged by basic waveform QC. */
  | {
      type: "station_qc"
      issues: StationQcIssue[]
      channels?: ChannelQcIssue[]
    }
  /**
   * How far the newest intensity map request (`intensityMap`) has got:
   * `done` of `total` stations read. Not retained.
   */
  | { type: "intensity_progress"; id: number; done: number; total: number }
  /**
   * The app-wide settings, retained: every window gets the latest at
   * subscribe and again after each change (docs/STATE.md, "Notices").
   */
  | { type: "config"; config: ConfigView }
  /**
   * The summary of the instrument response epochs in the settings store,
   * retained: every window gets the latest at subscribe and again after
   * each import, download, delete or clear in any window or engine
   * (docs/STATE.md, "Notices"). `revision` is the store revision it was read
   * at; an older one never replaces a newer one.
   */
  | { type: "responses"; summary: ResponseInventorySummary; revision: number }
  /**
   * An event handed to this review desk (`open_manual_window{event}` found
   * it open and without unsaved changes). Sent to this window only, once:
   * neither retained nor replayed.
   */
  | { type: "review"; event: ReviewRef }
  /**
   * The user is closing this review desk, or quitting, while its workspace
   * has unsaved changes. The desk asks and replies with `answerClose`. Sent
   * to this window only, once: neither retained nor replayed. The tsunami
   * window is asked the same while a simulation goes on.
   */
  | { type: "close_requested" }
  /**
   * The tsunami simulations in the order they were started, and the world data
   * they need. Retained; at most every 100 ms while one goes on.
   */
  | { type: "tsunami"; runs: TsunamiRunView[]; data: TsunamiDataView }
  /**
   * A new tab for the tsunami window, which was open: filled from `request`,
   * or blank. Sent once: neither retained nor replayed.
   */
  | { type: "tsunami_tab"; request: TsunamiRequest | null }

/**
 * The event a review desk (manual window) is asked to review: an automatic
 * event (`id` is its id), a catalogue earthquake (its catalogue id) or a
 * saved event (its file name in the event folder, what `open_event` takes).
 * `time` (origin time) and `stations` (`NET.STA` of its picks) build the
 * data scope; null and empty when unknown. Mirrors `EventRef` in
 * src-tauri/src/review.rs.
 */
export interface ReviewRef {
  kind: "auto" | "catalog" | "saved"
  id: string
  time: number | null
  stations: string[]
}

/** What `openManualWindow` opens on. */
export interface ManualWindowOptions {
  tab?: "history" | "file"
  t0?: number
  t1?: number
  /**
   * The event to review: an open review desk without unsaved changes gets
   * it instead of a new window opening (src/state/review.ts).
   */
  event?: ReviewRef
}

/** A section of the settings store (docs/SETTINGS_FORMAT.md, section 4). */
export type SectionName =
  | "general"
  | "time"
  | "sources"
  | "subscriptions"
  | "stations"
  | "monitor"
  | "locate"
  | "display"
  | "channel_prefs"
  | "map"
  | "keybindings"
  | "workspace"
  | "window"
  | "responses"
  /** Stored and shown in the view, never in an archive (format section 4). */
  | "discord"

/**
 * The code a refused compare-and-set (`set` with `base_revision`) starts
 * its error with (`qn_engine::config::STALE_REVISION`).
 */
export const STALE_REVISION = "stale_revision"

/** Whether `error` is a `set` refused because the section changed meanwhile. */
export function isStaleRevision(error: unknown): boolean {
  const text = error instanceof Error ? error.message : String(error)
  return text.startsWith(STALE_REVISION)
}

/** The sections `set` may change. The others have their own writers. */
export type SetSection =
  | "general"
  | "time"
  | "stations"
  | "locate"
  | "display"
  | "map"
  | "keybindings"
  | "workspace"
  | "discord"

/** App-wide appearance and shell behaviour (format 4.1). */
export interface GeneralSettings {
  locale: "zh-TW" | "zh-CN" | "en" | "ja" | "ko"
  timezone: "taipei" | "utc"
  theme: "system" | "light" | "dark"
  run_in_background: boolean
  /** Applies at the next launch. */
  hardware_acceleration: boolean
}

/** A configured source as the store keeps it: `streams` are NSLC strings. */
export interface ConfigSource extends DataSourceConfig {
  streams: string[]
}

/**
 * The interface density of every window (format 4.8, docs/DESIGN.md,
 * "Density"): `data-density` on the root, sizing text and controls.
 */
export type Density = "compact" | "standard" | "spacious"

/** Waveform and spectrogram display (format 4.8). */
export interface DisplaySettings {
  density: Density
  pick_display: "current" | "all"
  /** `null` fits the rows to the view. */
  row_height_px: number | null
  startup_span_s: number
  spectro_palette: SpectroPalette
  spectro_db: SpectroDbRange
  spectro_window_s: number
}

/** One channel's overrides of the display settings (format 4.9). */
export interface ChannelPrefs {
  spectro_db?: SpectroDbRange
  spectro_window_s?: number
}

/** What the map shows: 定位 (stations, events, location) or 震度 (intensity). */
export type MapMode = "locate" | "intensity"

/** The scale the map's intensity mode draws (`map.intensity_scale`). */
export type IntensityScaleId =
  "cwa" | "cwa_old" | "jma" | "lpgm" | "mmi" | "csis"

/** The base map, its layers and the map mode (format 4.10). */
export interface MapSettings {
  base: "standard" | "terrain" | "streets"
  show_catalog: boolean
  show_labels: boolean
  show_circles: boolean
  mode: MapMode
  intensity_scale: IntensityScaleId
}

/**
 * A model of the engine's travel-time catalogue
 * (`qn_engine::config::VelocityModelView`, `assets/traveltime/catalog.toml`).
 */
export interface VelocityModelView {
  /** The catalogue id: what `locate.model` stores and `locate` sends. */
  id: string
  /**
   * The display name; an origin located in it reports this as its
   * `velocity_model` (with ` + station terms` when they were added).
   */
  name: string
  scope: "global" | "regional" | "generic"
  /** Where it belongs: `taiwan`, `japan`, …, `global`, `generic`. */
  region: string
  /**
   * `grid3d`: its station tables are built in the background;
   * `depth_phase_table`: teleseismic depth phases, never located in.
   */
  kind: "layers" | "table" | "grid3d" | "depth_phase_table"
  /** A locate can be asked for it; the global tables are tried beside it. */
  locatable: boolean
  /** It has station terms to add. */
  station_terms: boolean
}

/** What every window sees of the settings (docs/STATE.md, "Notices"). */
export interface ConfigView {
  /** The store's revision; a mirror drops an older view. */
  revision: number
  /** Per section; a mirror replaces only the sections that changed. */
  section_revisions: Partial<Record<SectionName, number>>
  /** Written by a newer build: shown with defaults, never written. */
  read_only_sections: SectionName[]
  general: GeneralSettings
  /** `null` is the built-in server. */
  time: { ntp_server: string | null }
  /** The configured sources, in priority order. */
  sources: ConfigSource[]
  /** Sources that cannot be deleted. */
  builtin_ids: string[]
  /** The enabled sources differ from the ones last applied. */
  needs_apply: boolean
  history_sources: HistorySourceOption[]
  subscriptions: { pinned: string[]; unpinned: string[] }
  stations: {
    history_selection: string[]
    picker_mode: "map" | "list"
    favourites: string[]
  }
  /** What the engine accepted. */
  monitor: MonitorSettings
  locate: { model: string; station_terms: boolean }
  /** The travel-time catalogue's models, in manifest order. */
  velocity_models: VelocityModelView[]
  display: DisplaySettings
  /** Keyed by NSLC, upper-case, with an empty location as `--`. */
  channel_prefs: Record<string, ChannelPrefs>
  map: MapSettings
  keybindings: { overrides: Record<string, KeyCombo> }
  /**
   * The Discord webhooks, URLs in full: the settings page edits them.
   * Nothing else may show a URL unmasked.
   */
  discord: DiscordSettings
  /** Only in the reply to `get` with `include: ["workspace"]`. */
  workspace?: Record<string, unknown>
  /** The ranges the engine accepts. */
  limits: { monitor: MonitorLimits; discord: DiscordLimits }
}

/**
 * The monitor ranges the engine accepts, `[min, max]` (`MonitorSettings::validate`).
 * The page's validators take them from the view (docs/STATE.md, "Rules").
 */
export interface MonitorLimits {
  step_s: [number, number]
  window_s: [number, number]
  notify_magnitude: [number, number]
}

/**
 * `config_command{cmd}`. The reply is the new view; every window, the
 * caller included, also gets it as a `config` notice. Only the main window
 * may `set` the workspace. The runtime source commands go to the live
 * engine from any window and change no settings, except `sources_apply`,
 * which records what it connected (docs/STATE.md, "Connecting sources").
 */
export type ConfigCommand =
  | { type: "get"; include?: "workspace"[] }
  /**
   * Merged shallowly into the section, then validated. With
   * `base_revision` (the section's revision the sender last read, 0 before
   * it was stored), a different stored revision refuses it with
   * {@link STALE_REVISION}.
   */
  | {
      type: "set"
      section: Exclude<SetSection, "workspace">
      patch: Record<string, unknown>
      base_revision?: number
    }
  /**
   * The main window's layout: a compare-and-set on the `workspace`
   * revision it last loaded or saved, so a save never lands on a layout
   * an import from another window replaced (docs/STATE.md, "Commands").
   */
  | {
      type: "set"
      section: "workspace"
      patch: Record<string, unknown>
      base_revision: number
    }
  /** A value sets an override, `null` clears it, a missing field keeps it. */
  | {
      type: "channel_prefs_set"
      nslc: string
      spectro_db?: SpectroDbRange | null
      spectro_window_s?: number | null
    }
  /** Adds a source, or replaces the one with the same id in its place. */
  | { type: "source_upsert"; source: DataSourceConfig & { streams?: string[] } }
  /** Refuses the built-ins (`builtin_ids`). */
  | { type: "source_remove"; id: string }
  /** Moves `id` before `before`; `null` moves it last. */
  | { type: "source_move"; id: string; before: string | null }
  /** Connects every enabled source with fresh stream lists; clears `needs_apply`. */
  | { type: "sources_apply" }
  /** Runtime only: the source as last applied (as saved when it is new). */
  | { type: "source_connect"; id: string }
  /** Runtime only: its status stays listed as `disconnected`. */
  | { type: "source_disconnect"; id: string }
  | { type: "sources_connect_all" }
  | { type: "sources_disconnect_all" }
  /** Fetches the source's station metadata again. */
  | { type: "source_refresh_fdsn"; id: string }
  /** Empties the caches; the settings stay. */
  | { type: "clear_caches" }
  /**
   * Runtime only: the live engine posts a test message to the stored
   * webhook at `index`, or to `url` (which need not be saved), and replies
   * once Discord answered, which can take up to 90 s (it queues behind the
   * reports being sent). The error is the text for the user, URL masked.
   */
  | ({ type: "discord_test" } & DiscordTarget)

/** How a section of a settings archive is imported (format section 5). */
export type ImportMode = "overwrite" | "merge" | "skip"

/**
 * A problem of a settings archive (format section 8). Errors disable a
 * section; warnings (`unknown_section`, `dropped_reference`,
 * `applies_on_restart`) do not.
 */
export interface BackupProblem {
  code: string
  severity: "error" | "warning"
  section?: string
  /** JSON-path-like, inside the section's data: `sources[2].poll_secs`. */
  path?: string
  message: string
}

/**
 * What a backup section holds (`SectionSummary` in qn-engine): counts, names
 * and setting values, never a sentence. The page words it in its locale
 * through `backup.summary.<kind>` (`formatBackupSummary`).
 */
export type BackupSummary =
  | {
      kind: "general"
      locale: GeneralSettings["locale"]
      timezone: GeneralSettings["timezone"]
      theme: GeneralSettings["theme"]
    }
  | { kind: "ntp_server"; host: string }
  | { kind: "ntp_built_in" }
  /** The source names, in order. */
  | { kind: "sources"; count: number; names: string[] }
  | { kind: "subscriptions"; pinned: number; unpinned: number }
  | {
      kind: "stations"
      history_stations: number
      picker: ConfigView["stations"]["picker_mode"]
    }
  | {
      kind: "monitor"
      step_s: number
      window_s: number
      notify_magnitude: number
    }
  /** Velocity model id. */
  | { kind: "locate"; model: string; station_terms: boolean }
  | {
      kind: "display"
      density: Density
      pick_display: DisplaySettings["pick_display"]
      palette: SpectroPalette
      spectro_window_s: number
    }
  | { kind: "channel_prefs"; channels: number }
  | { kind: "map"; base: MapSettings["base"] }
  | { kind: "keybindings"; overrides: number }
  | { kind: "workspace"; rows: number }
  | { kind: "window"; windows: number }
  /** `stations` counts the `NET.STA` the epochs cover. */
  | {
      kind: "responses"
      epochs: number
      imported: number
      downloaded: number
      stations: number
    }
  /** The stored section was written by a newer build. */
  | { kind: "newer_schema"; schema: number }
  /** An unknown section, or data that cannot be read. */
  | { kind: "empty" }

/** One section of the export page (`inventory`). */
export interface BackupSectionInfo {
  section: SectionName
  summary: BackupSummary
  /** Size of what a plain export writes. */
  bytes: number
  /** Keyed items (sources, channels, bindings, epochs); null otherwise. */
  items: number | null
  /** Ticked by default. */
  default_export: boolean
  /** Stored by a newer build: it cannot be exported or imported. */
  read_only: boolean
  /** `responses` only: what "include downloaded responses" adds. */
  downloaded?: { items: number; bytes: number }
}

/** What the default mode would change: counts per key, or the fields. */
export type BackupDiff =
  | { added: number; changed: number; removed: number; unchanged: number }
  | { fields: string[] }

/** One section of a preview (format section 9). */
export interface BackupSectionPreview {
  /** As in the file: a section this build does not know is not a `SectionName`. */
  section: string
  known: boolean
  /** `empty` for an unknown section. */
  summary: BackupSummary
  /** Size in the file. */
  bytes: number
  /** The allowed modes, default first; empty for an unknown section. */
  modes: ImportMode[]
  default_mode: ImportMode
  problems: BackupProblem[]
  diff: BackupDiff
  /** Known, and no error. */
  importable: boolean
  /** Ticked by default: importable, and the default mode changes something. */
  selected: boolean
}

/** One section `apply` imported. */
interface BackupAppliedSection {
  section: SectionName
  mode: ImportMode
  added: number
  changed: number
  removed: number
  unchanged: number
  /** Warnings found while validating again. */
  problems: BackupProblem[]
}

/**
 * `backup_command{cmd}` (docs/STATE.md, "Backup"): settings export, preview and
 * import. `path: null` shows the native dialog in the desktop app; the
 * bridge needs a path, and the MockEngine uses `mock://` paths. A preview
 * keeps the file under `token` until `apply` succeeds, `discard` (which
 * always replies `discarded`, even for a stale token), a newer
 * preview, or ten minutes. `apply` writes every planned section or none;
 * every window then gets the `config` and `responses` notices.
 */
export type BackupCommand =
  | { type: "inventory" }
  | {
      type: "export"
      sections: SectionName[]
      include_downloaded_responses?: boolean
      path: string | null
    }
  | { type: "preview"; path: string | null }
  | {
      type: "apply"
      token: string
      plan: Partial<Record<SectionName, ImportMode>>
    }
  | { type: "discard"; token: string }

export type BackupReply =
  | { type: "inventory"; sections: BackupSectionInfo[] }
  | {
      type: "exported"
      path: string
      bytes: number
      sections: SectionName[]
      /** Ids of the sources whose URL userinfo was removed. */
      redacted: string[]
    }
  | {
      type: "preview"
      token: string
      file: {
        name: string
        version: number
        app_version: string
        created: string
      }
      problems: BackupProblem[]
      /** Every section in the file, sorted by name. */
      sections: BackupSectionPreview[]
    }
  | {
      type: "applied"
      sections: BackupAppliedSection[]
      /** `general.hardware_acceleration` or `window` changed. */
      restart_needed: boolean
    }
  /** The dialog was closed. */
  | { type: "cancelled" }
  | { type: "discarded" }

/** A settings archive's JSON (format section 3), as the MockEngine keeps it. */
export interface SettingsArchive {
  format: string
  version: number
  app_version: string
  created: string
  sections: Record<string, { schema: number; data: unknown }>
}

/**
 * The bundled travel-time catalogue as the engine lists it
 * (`config.velocity_models`, from `assets/traveltime/catalog.toml`; a test
 * keeps them equal). The engine owns it; the first frame, the MockEngine
 * and tests use this copy.
 */
export const BUNDLED_VELOCITY_MODELS: readonly VelocityModelView[] = (
  [
    ["iasp91", "IASP91", "global", "global", "table", false],
    ["ak135", "AK135", "global", "global", "table", false],
    [
      "ak135_depth_phases",
      "AK135 depth phases",
      "global",
      "global",
      "depth_phase_table",
      false,
    ],
    ["taiwan_1d", "Taiwan 1-D", "regional", "taiwan", "layers", true],
    ["taiwan_h14_1d", "Taiwan H14 1-D", "regional", "taiwan", "layers", true],
    ["tw_ps_h14", "TW-PS-H14 3-D", "regional", "taiwan", "grid3d", true],
    ["jma2001", "JMA2001", "regional", "japan", "table", false],
    ["jma2020a", "JMA2020A", "regional", "japan", "table", false],
    ["jma2020b", "JMA2020B", "regional", "japan", "table", false],
    ["jma2020c", "JMA2020C", "regional", "japan", "table", false],
    ["neic_wus", "NEIC WUS", "regional", "usa", "table", false],
    ["neic_cus", "NEIC CUS", "regional", "usa", "table", false],
    ["neic_ogs", "NEIC OGS", "regional", "usa", "table", false],
    ["scsn_hk", "SCSN Hadley-Kanamori", "regional", "usa", "layers", false],
    ["neic_cia", "NEIC CIA", "regional", "italy", "table", false],
    ["ncs_india", "NCS India", "regional", "india", "layers", false],
    ["ncs_delhi", "NCS Delhi", "regional", "india", "layers", false],
    ["ncs_chamoli", "NCS Chamoli", "regional", "india", "layers", false],
    ["swarm_default", "Swarm default", "generic", "generic", "layers", false],
  ] as const
).map(([id, name, scope, region, kind, stationTerms]) => ({
  id,
  name,
  scope,
  region,
  kind,
  locatable: scope !== "global",
  station_terms: stationTerms,
}))

/**
 * The built-in sources of a new store, as `defaults-v1.json`
 * (`crates/qn-engine/tests/fixtures/settings`) holds them. The engine owns
 * them; the MockEngine and tests use this copy.
 */
export const BUILTIN_SOURCES: readonly ConfigSource[] = [
  {
    id: "earthscope-tw",
    name: "EarthScope",
    protocol: "seedlink",
    enabled: true,
    auto_connect: true,
    endpoint: "rtserve.earthscope.org:18000",
    fdsn: "https://service.earthscope.org",
    discover_taiwan: true,
    filter: "TW.*.*.BH?, IU.TATO.00.BH?",
    poll_secs: 10,
    use_seedlink: true,
    use_fdsn: true,
    streams: [],
  },
  {
    id: "exptech-studio",
    name: "ExpTech Studio",
    protocol: "seedlink",
    enabled: true,
    auto_connect: true,
    endpoint: "seedlink.exptech.dev:18000",
    fdsn: "https://fdsn.exptech.dev",
    discover_taiwan: false,
    filter:
      "ET.*.*.*, TW.*.*.BH?, IU.TATO.00.BH?, IU.MAJO.00.BH?, IU.GUMO.00.BH?, IU.INCN.00.BH?",
    poll_secs: 10,
    use_seedlink: true,
    use_fdsn: true,
    streams: [],
  },
]

/**
 * What decides `needs_apply`: the enabled sources and their order, without
 * names, `auto_connect` or streams (`qn_engine::sources::active_signature`).
 */
function activeSignature(sources: readonly DataSourceConfig[]): string {
  return JSON.stringify(
    sources
      .filter((s) => s.enabled)
      .map((s) => [
        s.id,
        s.protocol,
        s.endpoint,
        s.fdsn,
        s.discover_taiwan,
        s.filter,
        s.poll_secs,
        s.use_seedlink,
        s.use_fdsn,
      ])
  )
}

/** `sources` with every built-in missing from it added at the end. */
function withBuiltinSources(sources: readonly ConfigSource[]): ConfigSource[] {
  const out = sources.map((s) => ({ ...s, streams: s.streams ?? [] }))
  for (const builtin of BUILTIN_SOURCES) {
    if (!out.some((s) => s.id === builtin.id)) {
      out.push({ ...builtin, streams: [] })
    }
  }
  return out
}

const SET_SECTIONS: ReadonlySet<string> = new Set<SetSection>([
  "general",
  "time",
  "stations",
  "locate",
  "display",
  "map",
  "keybindings",
  "workspace",
  "discord",
])

/**
 * The view of a new store: the data of `defaults-v1.json`
 * (`crates/qn-engine/tests/fixtures/settings`).
 */
export function defaultConfigView(): ConfigView {
  const sources = BUILTIN_SOURCES.map((source) => ({
    ...source,
    streams: [],
  }))
  return {
    revision: 0,
    section_revisions: {},
    read_only_sections: [],
    general: {
      locale: "zh-TW",
      timezone: "taipei",
      theme: "dark",
      run_in_background: true,
      hardware_acceleration: true,
    },
    time: { ntp_server: null },
    sources,
    builtin_ids: sources.map((source) => source.id),
    needs_apply: false,
    history_sources: historySourcesOf(sources),
    subscriptions: { pinned: [], unpinned: [] },
    stations: { history_selection: [], picker_mode: "map", favourites: [] },
    monitor: { ...DEFAULT_MONITOR_SETTINGS, exclude: [] },
    locate: { model: "taiwan_h14_1d", station_terms: true },
    velocity_models: BUNDLED_VELOCITY_MODELS.map((model) => ({ ...model })),
    display: {
      density: "compact",
      pick_display: "all",
      row_height_px: null,
      startup_span_s: 600,
      spectro_palette: "inferno",
      spectro_db: { mode: "auto", min: 0, max: 100 },
      spectro_window_s: 5,
    },
    channel_prefs: {},
    map: {
      base: "standard",
      show_catalog: true,
      show_labels: true,
      show_circles: true,
      mode: "locate",
      intensity_scale: "cwa",
    },
    keybindings: { overrides: {} },
    discord: defaultDiscordSettings(),
    limits: {
      monitor: {
        step_s: [1, 600],
        window_s: [30, 3600],
        notify_magnitude: [-5, 10],
      },
      discord: defaultDiscordLimits(),
    },
  }
}

/** An NSLC as the store keys it: upper-case, an empty location as `--`. */
function storedNslc(raw: string): string | null {
  const nslc = toNslc(raw.trim())
  if (!nslc) {
    return null
  }
  const loc = normLoc(nslc.loc)
  return [nslc.net, nslc.sta, loc === "" ? "--" : loc, nslc.cha]
    .map((part) => part.trim().toUpperCase())
    .join(".")
}

/** `view` with one section replaced by imported `data`, over its defaults. */
function withImported(
  view: ConfigView,
  section: Exclude<SectionName, "workspace" | "window" | "responses">,
  data: Record<string, unknown>
): ConfigView {
  const defaults = defaultConfigView()
  switch (section) {
    case "sources": {
      const sources = Array.isArray(data.sources)
        ? withBuiltinSources(data.sources as ConfigSource[])
        : defaults.sources
      return { ...view, sources, history_sources: historySourcesOf(sources) }
    }
    case "channel_prefs":
      return {
        ...view,
        channel_prefs: (data.channels ?? {}) as Record<string, ChannelPrefs>,
      }
    default:
      return { ...view, [section]: { ...defaults[section], ...data } }
  }
}

/** The archive sections, in import order (`qn_engine::config::backup_codecs`). */
const BACKUP_SECTIONS: readonly SectionName[] = [
  "general",
  "time",
  "sources",
  "subscriptions",
  "stations",
  "monitor",
  "locate",
  "display",
  "channel_prefs",
  "map",
  "keybindings",
  "workspace",
  "window",
  "responses",
]

/** Sections imported key by key, `merge` by default (format section 4). */
const KEYED_SECTIONS: ReadonlySet<string> = new Set<SectionName>([
  "sources",
  "subscriptions",
  "channel_prefs",
  "keybindings",
  "responses",
])

const BACKUP_EXPIRED =
  "the preview was discarded or has expired; preview the file again"

/** The import modes of `section`, default first. */
function backupModes(section: SectionName): ImportMode[] {
  return KEYED_SECTIONS.has(section)
    ? ["merge", "overwrite", "skip"]
    : ["overwrite", "skip"]
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : []
}

function asRecord(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {}
}

/** `url` without its userinfo, or null when it has none (`qn_store::redact_userinfo`). */
function redactUserinfo(url: string): string | null {
  const at = url.indexOf("://")
  const scheme =
    at > 0 && /^[A-Za-z][A-Za-z0-9+.-]*$/.test(url.slice(0, at).trimStart())
  const prefix = scheme ? url.slice(0, at + 3) : ""
  const rest = scheme ? url.slice(at + 3) : url
  const end = rest.search(/[/?#]/)
  const sign = (end < 0 ? rest : rest.slice(0, end)).lastIndexOf("@")
  return sign < 0 ? null : prefix + rest.slice(sign + 1)
}

/**
 * A mock response epoch as an archive carries it: the format's index fields
 * (with times as epoch seconds) around an `epoch` that holds only the codes
 * and times.
 */
function mockEpochDoc(e: ResponseEpochEntry): Record<string, unknown> {
  const loc = e.loc === "" ? "--" : e.loc
  return {
    nslc: `${e.net}.${e.sta}.${loc}.${e.cha}`,
    start: e.start,
    end: e.end,
    origin: "user",
    format: e.format,
    source_file: e.source_file,
    sensitivity: e.sensitivity,
    input_units: e.input_units,
    stage_count: e.stage_count,
    epoch: {
      net: e.net,
      sta: e.sta,
      loc: e.loc,
      cha: e.cha,
      start: e.start,
      end: e.end,
    },
  }
}

/**
 * An archive epoch as a mock entry: the codes from `nslc`, the times from
 * `epoch` (seconds there, as in the format's `RespEpoch`).
 */
function mockEpochEntry(doc: unknown): ResponseEpochEntry {
  const d = asRecord(doc)
  const epoch = asRecord(d.epoch)
  const text = (v: unknown) => (typeof v === "string" ? v : "")
  const num = (v: unknown) => (typeof v === "number" ? v : null)
  const [net = "", sta = "", loc = "", cha = ""] = text(d.nslc).split(".")
  const start = num(epoch.start) ?? 0
  return {
    net,
    sta,
    loc: loc === "--" ? "" : loc,
    cha,
    start_ms: Math.round(start * 1000),
    start,
    end: num(epoch.end),
    format: text(d.format),
    source_file: text(d.source_file),
    stage_count: num(d.stage_count) ?? 0,
    sensitivity: num(d.sensitivity),
    input_units: text(d.input_units),
    temporary: false,
  }
}

function epochKey(e: ResponseEpochEntry): string {
  return `${e.net}.${e.sta}.${e.loc}.${e.cha}@${e.start_ms}`
}

/** The epochs of `list` whose codes, source or format hold every token. */
function queryMockEpochs(
  list: ResponseEpochEntry[],
  filter: string,
  limit: number
): ResponseEpochEntry[] {
  const tokens = filter
    .split(/\s+/)
    .map((t) => t.trim().toUpperCase())
    .filter((t) => t.length > 0)
  const rows = list.filter((e) => {
    const text =
      `${e.net}.${e.sta}.${e.loc}.${e.cha} ${e.source_file} ${e.format}`.toUpperCase()
    return tokens.every((t) => text.includes(t))
  })
  return rows.slice(0, Math.min(Math.max(limit, 1), 500))
}

/**
 * The mock's stand-in for reading a dropped file: a name a response file
 * has (`RESP.*`, `*.resp`, `*.xml`) is one.
 */
function mockIsResponseFile(path: string): boolean {
  const name = path.split(/[\\/]/).pop() ?? ""
  return /^RESP\./i.test(name) || /\.(resp|xml)$/i.test(name)
}

/** A keyed section's items, by key, as JSON text. */
function keyedItems(
  section: SectionName,
  data: Record<string, unknown>
): Map<string, string> {
  const out = new Map<string, string>()
  const entries = (value: unknown): [string, unknown][] =>
    Object.entries(asRecord(value))
  switch (section) {
    case "sources":
      for (const s of asArray(data.sources)) {
        out.set(String(asRecord(s).id), JSON.stringify(s))
      }
      break
    case "subscriptions":
      for (const n of asArray(data.pinned)) {
        out.set(String(n), "pinned")
      }
      for (const n of asArray(data.unpinned)) {
        out.set(String(n), "unpinned")
      }
      break
    case "channel_prefs":
      for (const [k, v] of entries(data.channels)) {
        out.set(k, JSON.stringify(v))
      }
      break
    case "keybindings":
      for (const [k, v] of entries(data.overrides)) {
        out.set(k, JSON.stringify(v))
      }
      break
    case "responses":
      for (const doc of asArray(data.epochs)) {
        const e = mockEpochEntry(doc)
        out.set(epochKey(e), JSON.stringify(e))
      }
      break
    default:
      break
  }
  return out
}

/** What importing `incoming` over `local` with `mode` would change. */
function backupDiff(
  section: SectionName,
  local: Record<string, unknown>,
  incoming: Record<string, unknown>,
  mode: ImportMode
): BackupDiff {
  if (!KEYED_SECTIONS.has(section)) {
    const keys = new Set([...Object.keys(local), ...Object.keys(incoming)])
    const fields = [...keys]
      .filter((k) => JSON.stringify(local[k]) !== JSON.stringify(incoming[k]))
      .sort()
    return { fields }
  }
  const before = keyedItems(section, local)
  const after = keyedItems(section, incoming)
  const counts = { added: 0, changed: 0, removed: 0, unchanged: 0 }
  for (const [key, value] of after) {
    const old = before.get(key)
    if (old === undefined) {
      counts.added += 1
    } else if (old === value) {
      counts.unchanged += 1
    } else {
      counts.changed += 1
    }
  }
  // An overwrite of responses deletes only the origins the file has.
  if (mode === "overwrite" && !(section === "responses" && after.size === 0)) {
    counts.removed = [...before.keys()].filter((k) => !after.has(k)).length
  }
  return counts
}

function backupChanges(diff: BackupDiff): boolean {
  return "fields" in diff
    ? diff.fields.length > 0
    : diff.added + diff.changed + diff.removed > 0
}

/** The mock's `SectionSummary` of a section's data (missing fields: defaults). */
function backupSummary(
  section: SectionName,
  data: Record<string, unknown>
): BackupSummary {
  const defaults = defaultConfigView()
  const pick = <T>(value: unknown, fallback: T): T =>
    value === undefined ? fallback : (value as T)
  const count = (value: unknown) =>
    Array.isArray(value) ? value.length : Object.keys(asRecord(value)).length
  switch (section) {
    case "general":
      return {
        kind: "general",
        locale: pick(data.locale, defaults.general.locale),
        timezone: pick(data.timezone, defaults.general.timezone),
        theme: pick(data.theme, defaults.general.theme),
      }
    case "time":
      return typeof data.ntp_server === "string"
        ? { kind: "ntp_server", host: data.ntp_server }
        : { kind: "ntp_built_in" }
    case "sources": {
      const names = asArray(data.sources).map((s) => String(asRecord(s).name))
      return { kind: "sources", count: names.length, names }
    }
    case "subscriptions":
      return {
        kind: "subscriptions",
        pinned: count(data.pinned),
        unpinned: count(data.unpinned),
      }
    case "stations":
      return {
        kind: "stations",
        history_stations: count(data.history_selection),
        picker: pick(data.picker_mode, defaults.stations.picker_mode),
      }
    case "monitor":
      return {
        kind: "monitor",
        step_s: pick(data.step_s, defaults.monitor.step_s),
        window_s: pick(data.window_s, defaults.monitor.window_s),
        notify_magnitude: pick(
          data.notify_magnitude,
          defaults.monitor.notify_magnitude
        ),
      }
    case "locate":
      return {
        kind: "locate",
        model: pick(data.model, defaults.locate.model),
        station_terms: pick(data.station_terms, defaults.locate.station_terms),
      }
    case "display":
      return {
        kind: "display",
        density: pick(data.density, defaults.display.density),
        pick_display: pick(data.pick_display, defaults.display.pick_display),
        palette: pick(data.spectro_palette, defaults.display.spectro_palette),
        spectro_window_s: pick(
          data.spectro_window_s,
          defaults.display.spectro_window_s
        ),
      }
    case "channel_prefs":
      return { kind: "channel_prefs", channels: count(data.channels) }
    case "map":
      return { kind: "map", base: pick(data.base, defaults.map.base) }
    case "keybindings":
      return { kind: "keybindings", overrides: count(data.overrides) }
    case "workspace":
      return { kind: "workspace", rows: count(data.rows) }
    case "window":
      return { kind: "window", windows: count(data.windows) }
    case "responses": {
      const epochs = asArray(data.epochs).map(asRecord)
      const downloaded = epochs.filter((e) => e.origin === "fdsn").length
      const stations = new Set(
        epochs.map((e) => String(e.nslc).split(".").slice(0, 2).join("."))
      )
      return {
        kind: "responses",
        epochs: epochs.length,
        imported: epochs.length - downloaded,
        downloaded,
        stations: stations.size,
      }
    }
    // Never in an archive: its webhook URLs are secrets (format section 4).
    case "discord":
      return { kind: "empty" }
  }
}

/** `view` with one section imported from an archive with `mode`. */
function withBackup(
  view: ConfigView,
  section: Exclude<SectionName, "workspace" | "window" | "responses">,
  mode: ImportMode,
  data: Record<string, unknown>
): ConfigView {
  if (mode === "overwrite") {
    return withImported(view, section, data)
  }
  switch (section) {
    case "sources": {
      const incoming = asArray(data.sources) as ConfigSource[]
      const merged = view.sources.map(
        (s) => incoming.find((i) => i.id === s.id) ?? s
      )
      for (const s of incoming) {
        if (!merged.some((m) => m.id === s.id)) {
          merged.push(s)
        }
      }
      const sources = withBuiltinSources(merged)
      return { ...view, sources, history_sources: historySourcesOf(sources) }
    }
    case "subscriptions": {
      // The file wins when one channel ends up in both sets.
      const pinnedIn = asArray(data.pinned).map(String)
      const unpinnedIn = asArray(data.unpinned).map(String)
      const pinned = new Set([
        ...view.subscriptions.pinned.filter((n) => !unpinnedIn.includes(n)),
        ...pinnedIn,
      ])
      const unpinned = new Set([
        ...view.subscriptions.unpinned.filter((n) => !pinnedIn.includes(n)),
        ...unpinnedIn,
      ])
      return {
        ...view,
        subscriptions: {
          pinned: [...pinned].sort(),
          unpinned: [...unpinned].sort(),
        },
      }
    }
    case "channel_prefs":
      return {
        ...view,
        channel_prefs: {
          ...view.channel_prefs,
          ...(asRecord(data.channels) as Record<string, ChannelPrefs>),
        },
      }
    case "keybindings":
      return {
        ...view,
        keybindings: {
          overrides: {
            ...view.keybindings.overrides,
            ...(asRecord(data.overrides) as Record<string, KeyCombo>),
          },
        },
      }
    default:
      return withImported(view, section, data)
  }
}

/**
 * The auto monitor's settings (docs/DESIGN.md, "Auto monitor"). The engine
 * keeps them in the settings store (`ConfigView.monitor`) and applies them
 * at startup; the page sends `monitor_configure` on change, which the shell
 * validates and stores before the live engine gets it (docs/STATE.md,
 * "Commands").
 */
export interface MonitorSettings {
  /** Seconds between cycles. Default 30. */
  step_s: number
  /** Association window in seconds; older open events become final. Default 3600. */
  window_s: number
  /** Alert threshold, against the event's headline magnitude. Default 3.0. */
  notify_magnitude: number
  /** Play a sound with the alert. Default true. */
  sound: boolean
  /** Bring the main window to the front when an automatic location arrives. Default true. */
  popup: boolean
  /** Start the monitor when the app starts. Default true. */
  autostart: boolean
  /** `NET.STA` codes to leave out. */
  exclude: string[]
}

export const DEFAULT_MONITOR_SETTINGS: MonitorSettings = {
  step_s: 30,
  window_s: 300,
  notify_magnitude: 3,
  sound: true,
  popup: true,
  autostart: true,
  exclude: [],
}

export type MonitorCommand =
  | { type: "monitor_start" }
  | { type: "monitor_stop" }
  | ({ type: "monitor_configure" } & MonitorSettings)
  /**
   * Bridge and harness only: feeds archived FDSN data for `[t0, t1]` through
   * the same monitor at `speed`x real time on the engine clock. Starts the
   * monitor; `monitor_stop` ends the replay.
   */
  | { type: "monitor_replay"; t0: number; t1: number; speed: number }
  | { type: "monitor_delete"; id: string }

/** Every number here is measured by the engine; nothing is estimated. */
export interface MonitorView {
  state: "stopped" | "running" | "no_data" | "error"
  /** True while a cycle or startup backfill is actively running. */
  busy?: boolean
  /** Monitor stations with three live components now. */
  stations_live: number
  /** Monitor stations of the active source (exclusions removed). */
  stations_total: number
  /** Epoch when the last cycle finished. */
  last_cycle_at: number | null
  /** How long the last cycle took. */
  cycle_ms: number | null
  /** How far the last cycle's data end lagged behind now, in seconds. */
  lag_s: number | null
  /** Picks in the pool from the last 10 minutes. */
  picks_10m: number
  /** Automatic events (not withdrawn) with an origin time since local midnight. */
  events_today: number
  error: string | null
  /** While a replay runs: its window and the replay clock. */
  replay: { t0: number; t1: number; now: number } | null
  /**
   * Distant earthquakes the teleseismic sentinel detected that are still
   * active (their surface waves have not passed the network yet): their
   * phases are not taken for local events. Not displayed yet.
   */
  teleseisms: TeleseismItem[]
}

/** One active teleseismic detection in {@link MonitorView}. */
interface TeleseismItem {
  id: number
  origin_time: number
  lat: number
  lon: number
  depth_km: number
  /** Epicentral distance to the association grid's centre, km. */
  distance_km: number
  /** Stations whose P fit (distant ones, then the network's). */
  n_stations: number
  rms_s: number
  /** Predicted P and S at the grid's centre. */
  p_at_network: number | null
  s_at_network: number | null
  detected_at: number
  active_until: number
}

/** Live read-head scan progress emitted while the auto monitor picks. */
export interface MonitorScanView {
  t0: number
  t1: number
  rows: ProgressRow[]
}

/** One P/S pick held by the auto monitor for direct waveform display. */
export interface MonitorPickItem {
  id: string
  nslc: string
  phase: string
  time: number
  probability: number | null
  method: string
  auto_id: string | null
}

/** One station arrival location circle (gdms-eq style: P solid, S dashed). */
interface ArrivalCircleItem {
  station: string
  lat: number
  lon: number
  phase: string
  distance_km: number
  residual: number | null
  radius_km: number
}

/** gdms-eq arrival location circles for the newest active automatic event. */
export interface MonitorCirclesView {
  event_id: string
  lat: number
  lon: number
  depth_km: number
  erh_km: number | null
  circles: ArrivalCircleItem[]
  /** Deduplicated `NET.STA` codes of stations used in the headline magnitude. */
  magnitude_stations?: string[]
}

/** Summary of waveform files currently loaded in offline file mode. */
export interface MseedLoadedView {
  files: string[]
  channels: Nslc[]
  t0: number
  t1: number
  traces: number
}

/** Live progress snapshot emitted during a historical waveform fetch. */
interface HistoryProgressView {
  /** `fallback` while other sources are tried for stations left without data. */
  stage: "discovering" | "waveforms" | "responses" | "fallback" | string
  done: number
  total: number
  elapsed_s: number
  eta_s: number | null
}

/**
 * What one source gave one station: samples in the window (`ok`), HTTP
 * 204/404 (`no_data`), another HTTP status (`http`), a transport failure or
 * timeout, data outside the window (`empty`), no channels in the station
 * service (`no_channels`), or another error.
 */
type HistoryOutcome =
  | "ok"
  | "no_data"
  | "http"
  | "transport"
  | "timeout"
  | "empty"
  | "no_channels"
  | "error"

/** One source tried for one station. */
export interface HistoryAttemptView {
  source_id: string
  source_name: string
  outcome: HistoryOutcome
  status: number | null
  detail: string
}

/** A station its chosen source gave no samples. */
interface HistoryStationReportView {
  station: { net: string; sta: string }
  /** Sources in the order tried; the last is `ok` when one delivered. */
  attempts: HistoryAttemptView[]
  /** The fallback source that delivered; `null` when none did. */
  loaded_from: string | null
}

/** Per-station outcome of a finished history fetch. */
export interface HistoryReportView {
  requested: number
  loaded: number
  via_fallback: number
  missing: number
  /** Stations loaded via fallback or missing, by code. */
  stations: HistoryStationReportView[]
}

/** State of an on-demand historical FDSN fetch in History mode. */
export interface HistoryView {
  state: "idle" | "loading" | "ready" | "error"
  t0: number | null
  t1: number | null
  channels: Nslc[]
  traces: number
  error: string | null
  progress?: HistoryProgressView | null
  /**
   * On `ready`: the fetch filled the gaps of the data held (the files or
   * earlier fetches its window overlaps or touches) instead of replacing it.
   */
  merged?: boolean
  /** Set on `ready` and `error` when stations were selected. */
  report?: HistoryReportView | null
}

/** One automatic event. Missing numbers arrive as JSON null. */
export interface AutoEventItem {
  id: string
  status: "open" | "final" | "withdrawn"
  revision: number
  created_at: number
  updated_at: number
  origin: {
    time: number
    lat: number
    lon: number
    depth_km: number
    /** The locator held the depth (`EventView.origin.depth_fixed`). */
    depth_fixed: boolean
    /** What decided the depth. */
    depth_source: DepthSource
    rms: number | null
    /** HYPO71 quality A-D. */
    quality: string | null
  }
  /** The engine's headline magnitude. */
  magnitude: HeadlineMagnitude | null
  picks: number
  stations: number
  /** A place name when the engine has one; the page falls back to lat/lon. */
  place: string | null
  /** The QuakeML XML file under `<event folder>/auto/`. */
  path: string | null
}

/**
 * The event a saved event was reviewed from (qn-engine `EventSource`): the
 * automatic event the review desk opened, kept through edits, saves and
 * reopening the file.
 */
export interface SavedSource {
  kind: "auto"
  id: string
}

/** One event file in the event folder, newest first. */
export interface SavedEvent {
  path: string
  name: string
  /** Origin time, else the first pick time. */
  time: number | null
  magnitude: number | null
  mag_type: string | null
  n_picks: number
  located: boolean
  /** The epicentre, when located. */
  lat: number | null
  lon: number | null
  /** The event it was reviewed from, when its file says so. */
  source: SavedSource | null
}

/**
 * The only door to the engine. The page and the canvas talk to this,
 * never to Tauri directly.
 */
export type CalibrationMode = "auto" | "gdms"

export interface ResponseImportStats {
  files_scanned: number
  added: number
  replaced: number
  errors: string[]
}

/**
 * The saved response epochs' summary. The `temporary_*` fields count the
 * temporary epochs: kept until QuakeNeko quits, never written to disk.
 */
export interface ResponseInventorySummary {
  db_path: string
  station_count: number
  channel_count: number
  epoch_count: number
  formats: string[]
  last_import: ResponseImportStats | null
  temporary_station_count: number
  temporary_channel_count: number
  temporary_epoch_count: number
  /** Counts from the most recent temporary import. */
  temporary_last_import: ResponseImportStats | null
}

/** Dropped paths split by what the files hold (`classify_dropped_paths`). */
export interface DroppedPaths {
  /** Response files, also those found in dropped folders. */
  responses: string[]
  /** Everything else, for the waveform import. */
  others: string[]
}

export interface ResponseEpochEntry {
  net: string
  sta: string
  loc: string
  cha: string
  start_ms: number
  start: number
  end: number | null
  format: string
  source_file: string
  stage_count: number
  sensitivity: number | null
  input_units: string
  /** A temporary epoch: kept until QuakeNeko quits. */
  temporary: boolean
}

interface ResponseEpochSpan {
  start: number
  end: number | null
  source_file: string
  format: string
}

export interface ComponentCalibrationInfo {
  axis: string
  nslc: string
  status: string
  calibrated: boolean
  source_file: string
  format: string
  input_units: string
  sensitivity: number | null
  stage_count: number
  epoch_start: number | null
  epoch_end: number | null
  pre_filt: [number, number, number, number]
  water_level_db: number
  available_epochs: ResponseEpochSpan[]
  note: string
  /** The epoch applied is a temporary one. */
  temporary_response: boolean
}

export interface AxisPeaks {
  ew: number
  ns: number
  ud: number
}

interface TierDuration {
  level: string
  cwa_s: number
  jma_s: number
}

export interface GroundMotionAnalysis {
  sample_rate: number
  duration_s: number
  sample_count: number
  triaxial: boolean
  cwa: {
    intensity: number
    class_label: string
    pga_gal: number
    pgv_cm_s: number
    pgd_cm: number
    pga_time_s: number
    pgv_time_s: number
    pgd_time_s: number
    max_acc: AxisPeaks
    max_vel: AxisPeaks
    max_disp: AxisPeaks
    uses_pgv: boolean
  }
  /** Taiwan CWA pre-2020 (in force until 2019-12-31), from the CWA 2020 vector PGA. */
  cwa_old: {
    /** `2·log10(PGA) + 0.7`, at least 0: a reference value; the class is the PGA table's. */
    intensity: number
    /** `0`…`7`. */
    class_label: string
    pga_gal: number
  }
  jma: {
    intensity: number
    class_label: string
    feature_acc_gal: number
    pga_gal: number
    pgv_cm_s: number
    pgd_cm: number
    max_acc: AxisPeaks
    max_vel: AxisPeaks
    max_disp: AxisPeaks
  }
  lpgm: {
    max_sva_cm_s: number
    class_level: number
    periods_s: number[]
    sva_cm_s: number[]
    sva_by_band: number[]
    class_by_band: number[]
  }
  csis: {
    available: boolean
    intensity: number
    level: number
    roman: string
    pga_m_s2: number
    pgv_m_s: number
    max_acc_m_s2: AxisPeaks
    max_vel_m_s: AxisPeaks
  }
  nied: {
    pga_gal: number
    pgv_cm_s: number
    max_acc: AxisPeaks
    max_vel: AxisPeaks
  }
  mmi: {
    /** False without a horizontal component. */
    available: boolean
    intensity: number
    level: number
    roman: string
    from_pga: number
    from_pgv: number
  }
  durations: TierDuration[]
  engineering: {
    arias_total_m_s: number
    arias_axis_m_s: AxisPeaks
    cav_cm_s: number
    cav_g_s: number
    cav_axis_cm_s: AxisPeaks
    d_5_95_s: number
    t_5_s: number
    t_75_s: number
    t_95_s: number
    d_5_75_s: number
    bracketed_5gal_s: number
    bracketed_005g_s: number
    rms_acc_gal: number
    dominant_freq_hz: AxisPeaks
    hvsr_f0_hz: number | null
    hvsr_a0: number | null
  }
  acc_plot: { t_s: number[]; ns: number[]; ew: number[]; ud: number[] }
  vel_plot: { t_s: number[]; ns: number[]; ew: number[]; ud: number[] }
  disp_plot: { t_s: number[]; ns: number[]; ew: number[]; ud: number[] }
  pga_plot: { t_s: number[]; values: number[] }
  pgv_plot: { t_s: number[]; values: number[] }
  jma_rt_plot: { t_s: number[]; values: number[] }
  husid_plot: { t_s: number[]; values: number[] }
  fourier: {
    freq_hz: number[]
    ns: number[]
    ew: number[]
    ud: number[]
    hvsr: number[]
  }
  response_spectra: {
    periods_s: number[]
    sv_ns: number[]
    sv_ew: number[]
    sv_ud: number[]
    sv_h: number[]
    sa_ns_gal: number[]
    sa_ew_gal: number[]
    sa_ud_gal: number[]
    sa_h_gal: number[]
  }
}

export interface ChannelAnalysisReport {
  requested_nslc: string
  net: string
  sta: string
  loc: string
  band: string
  station_name: string
  lat: number | null
  lon: number | null
  start_epoch: number
  end_epoch: number
  calibration_mode: CalibrationMode
  calibrated: boolean
  warnings: string[]
  components: ComponentCalibrationInfo[]
  analysis: GroundMotionAnalysis | null
}

/** Why a station of the intensity map has no reading, or `ok` (`qn_engine::IntensityStatus`). */
type IntensityStatus = "ok" | "no_data" | "no_response" | "too_short"

/** One scale's reading at a station (`qn_engine::ScaleReading`). */
export interface ScaleReading {
  /** CWA / JMA instrumental intensity, the CWA pre-2020 reference value, LPGM `Sva` (cm/s), MMI / CSIS intensity. */
  value: number
  /** `0`…`7` with `5-`…`6+` (CWA, JMA), `0`…`7` (CWA pre-2020), `0`…`4` (LPGM), `I`…`XII` (MMI, CSIS). */
  class: string
  /** Index in the 10-step scale (CWA, JMA), the class (CWA pre-2020, LPGM), level 1–12 (MMI, CSIS). */
  level: number
}

/** Every scale's reading at one station (`qn_engine::StationScales`). */
export interface StationScales {
  cwa: ScaleReading
  /** CWA pre-2020 (in force until 2019-12-31): classes `0`…`7` from `pga_axis_gal`. */
  cwa_old: ScaleReading
  jma: ScaleReading
  lpgm: ScaleReading
  /** Null without a horizontal component. */
  mmi: ScaleReading | null
  /** Null when the sample rate is too low for the GB/T 17742 band-pass. */
  csis: ScaleReading | null
  /** CWA 2020 PGA (10 Hz low-passed vector), gal. */
  pga_gal: number
  /** The largest single-axis PGA, unfiltered, gal: what CWA pre-2020 reads. */
  pga_axis_gal: number
  /** CWA 2020 PGV, cm/s. */
  pgv_cm_s: number
}

/** One station of the intensity map (`qn_engine::StationIntensity`). */
export interface StationIntensity {
  /** `NET.STA`. */
  station: string
  name: string
  lat: number
  lon: number
  /** The instrument read, `NET.STA.LOC.` plus band and instrument (`TW.NACB..HN`). */
  instrument: string
  status: IntensityStatus
  start: number
  end: number
  triaxial: boolean
  /** Present when `status` is `ok`. */
  scales: StationScales | null
}

/**
 * Every station with data in `[t0, t1]` and a place, by code
 * (`qn_engine::IntensityMapView`). A station without data is not listed.
 */
export interface IntensityMapView {
  id: number
  t0: number
  t1: number
  /** Stations listed. */
  total: number
  /** Of those, the stations read (`ok`). */
  measured: number
  /** Answered from the engine's cache. */
  cached: boolean
  stations: StationIntensity[]
}

/** The engine's answer to a request a newer one replaced. */
export const INTENSITY_SUPERSEDED = "superseded"
/** The engine's answer to a window longer than it reads (30 min). */
export const INTENSITY_WINDOW_TOO_LONG = "window_too_long"

export type ReportTheme = "dark" | "light"

/** One intensity image the mock engine was asked to draw or save. */
export interface IntensityPngRequest {
  op: "render" | "save"
  theme: ReportTheme
  tzOffsetSecs: number
  scale: IntensityScaleId
  t0: number
  t1: number
  /** The file name offered to the save dialog; null for a render. */
  defaultName: string | null
}

/** The mock engine's 1×1 intensity images, one per theme. */
const MOCK_INTENSITY_PNG: Record<ReportTheme, string> = {
  dark: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mOQkJAGAACXAEzkaN5pAAAAAElFTkSuQmCC",
  light:
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mP48uUrAAW9At66TBCZAAAAAElFTkSuQmCC",
}

/** One station advertised by connected SeedLink servers (`INFO STREAMS`). */
export interface AvailableServerStation {
  net: string
  sta: string
  name: string
  lat: number | null
  lon: number | null
  channels: string[]
  subscribed: boolean
}

/**
 * How often the page tells the engine it drew a frame (`frame_drawn`). The
 * engine only counts these (the `QN_REALCHECK` line) and, in the smoke check,
 * exits on the first, so a viewport's first drawn frame is reported at once
 * and later ones at most once per `intervalMs`.
 */
export class FrameDrawnReports {
  private readonly last = new Map<string, number>()
  private readonly report: (frame: Frame) => void
  private readonly intervalMs: number
  private readonly clock: () => number

  constructor(
    report: (frame: Frame) => void,
    intervalMs = 1000,
    clock: () => number = () => performance.now()
  ) {
    this.report = report
    this.intervalMs = intervalMs
    this.clock = clock
  }

  /** Called for every frame drawn; reports it when its viewport is due. */
  drawn(frame: Frame): void {
    const now = this.clock()
    const last = this.last.get(frame.viewport)
    if (last !== undefined && now - last < this.intervalMs) {
      return
    }
    this.last.set(frame.viewport, now)
    this.report(frame)
  }
}

export interface EngineClient {
  /** The tsunami window and its simulations. */
  readonly tsunami: TsunamiClient
  setViewport(spec: ViewportSpec): Promise<void>
  setHelicorder(spec: HelicorderSpec): Promise<void>
  removeViewport(id: string): Promise<void>
  searchAvailableStreams(query: string, limit?: number): Promise<string[]>
  listAvailableStations(): Promise<AvailableServerStation[]>
  subscribeChannels(nslcs: string[]): Promise<void>
  unsubscribeChannels(nslcs: string[]): Promise<void>
  testSource(source: DataSourceConfig): Promise<SourceTestResult>
  subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void>
  subscribeEvents(handler: (event: EngineNotice) => void): Promise<void>
  event(cmd: EventCommand): Promise<void>
  /** The page drew `frame`; callers rate-limit with {@link FrameDrawnReports}. */
  frameDrawn(frame: Frame): Promise<void>
  engineInfo(): Promise<string>
  quit(): Promise<void>
  /**
   * The answer to a `close_requested` notice: true closes this window (and
   * goes on quitting when that was what the user asked), false keeps it.
   * Null first, at once: the page took the question and asks the user. The
   * shell does not wait for a page that never says so.
   */
  answerClose(close: boolean | null): Promise<void>
  monitor(cmd: MonitorCommand): Promise<void>
  openAutoEventsDir(): Promise<void>
  openSavedEventsDir(): Promise<void>
  renderReportPng(theme: ReportTheme, tzOffsetSecs: number): Promise<string>
  saveReportPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    defaultName?: string
  ): Promise<string | null>
  /**
   * The 震度 map of `[t0, t1]` on `scale`, drawn by the engine as a
   * 1920×1080 PNG (base64), as {@link renderReportPng} draws the report.
   */
  renderIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number
  ): Promise<string>
  /**
   * Draws the 震度 map as {@link renderIntensityPng} and asks where to save
   * it, offering `defaultName` as the file name; the path written, or null
   * when cancelled.
   */
  saveIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number,
    defaultName?: string
  ): Promise<string | null>
  savePngBytes(pngBase64: string, defaultName?: string): Promise<string | null>
  logDir(): Promise<string | null>
  openLogDir(): Promise<void>
  openLogWindow(): Promise<void>
  openHelicorderWindow(nslc?: string): Promise<void>
  openAnalysisWindow(nslc: string, t0?: number, t1?: number): Promise<void>
  analyzeChannel(
    nslc: string,
    opts?: { t0?: number; t1?: number; calibration?: CalibrationMode }
  ): Promise<ChannelAnalysisReport>
  /**
   * Every station's seismic intensity over `[t0, t1]`, read off the engine
   * thread; the same window with nothing changed answers from its cache.
   * Rejects with `superseded` when a newer request replaced this one.
   */
  intensityMap(t0: number, t1: number): Promise<IntensityMapView>
  inspectChannel(
    nslc: string,
    opts?: { t0?: number; t1?: number }
  ): Promise<ChannelDetailsReport>
  getResponsesSummary(): Promise<ResponseInventorySummary>
  importResponseFiles(paths: string[]): Promise<ResponseInventorySummary>
  pickAndImportResponseFiles(): Promise<ResponseInventorySummary | null>
  pickAndImportResponseFolders(): Promise<ResponseInventorySummary | null>
  queryResponses(filter?: string, limit?: number): Promise<ResponseEpochEntry[]>
  deleteResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary>
  clearResponses(): Promise<ResponseInventorySummary>
  /** Splits dropped paths into response files and everything else. */
  classifyDroppedPaths(paths: string[]): Promise<DroppedPaths>
  /** Imports files as temporary epochs: until QuakeNeko quits, never saved. */
  importTemporaryResponseFiles(
    paths: string[]
  ): Promise<ResponseInventorySummary>
  queryTemporaryResponses(
    filter?: string,
    limit?: number
  ): Promise<ResponseEpochEntry[]>
  deleteTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary>
  clearTemporaryResponses(): Promise<ResponseInventorySummary>
  /** Moves one temporary epoch into the response library. */
  saveTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary>
  /** Moves every temporary epoch into the response library. */
  saveTemporaryResponses(): Promise<ResponseInventorySummary>
  openManualWindow(opts?: ManualWindowOptions): Promise<void>
  probeHistoryRegion(
    params: HistoryRegionProbeParams
  ): Promise<HistorySourceCatalog[]>
  searchGlobalStations(
    query: string,
    limit?: number
  ): Promise<GlobalStationEntry[]>
  /** Refused when a target names no enabled history source. */
  fetchHistory(
    t0: number,
    t1: number,
    targets: HistoryFetchTarget[]
  ): Promise<void>
  pickMseedFiles(append?: boolean): Promise<number>
  importMseedPaths(paths: string[], append?: boolean): Promise<number>
  /** `config_command`: read or change the app-wide settings. */
  config(cmd: ConfigCommand): Promise<ConfigView>
  /** `backup_command`: export, preview and import the settings. */
  backup(cmd: BackupCommand): Promise<BackupReply>
}

/** Tauri commands. Each one forwards to `qn-engine`. */
export class TauriEngine implements EngineClient {
  readonly tsunami = tsunamiClient((command, args) => invoke(command, args))

  config(cmd: ConfigCommand): Promise<ConfigView> {
    return invoke("config_command", { cmd })
  }

  backup(cmd: BackupCommand): Promise<BackupReply> {
    return invoke("backup_command", { cmd })
  }

  setViewport(spec: ViewportSpec): Promise<void> {
    return invoke("set_viewport", { spec })
  }

  setHelicorder(spec: HelicorderSpec): Promise<void> {
    return invoke("set_helicorder", { spec })
  }

  removeViewport(id: string): Promise<void> {
    return invoke("remove_viewport", { id })
  }

  searchAvailableStreams(query: string, limit = 60): Promise<string[]> {
    return invoke("search_available_streams", { query, limit })
  }

  listAvailableStations(): Promise<AvailableServerStation[]> {
    return invoke("list_available_stations")
  }

  subscribeChannels(nslcs: string[]): Promise<void> {
    return invoke("subscribe_channels", { nslcs })
  }

  unsubscribeChannels(nslcs: string[]): Promise<void> {
    return invoke("unsubscribe_channels", { nslcs })
  }

  testSource(source: DataSourceConfig): Promise<SourceTestResult> {
    return invoke("test_source", { source })
  }

  async subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void> {
    const channel = new Channel<ArrayBuffer>()
    channel.onmessage = handler
    await invoke("subscribe_frames", { channel })
  }

  async subscribeEvents(handler: (event: EngineNotice) => void): Promise<void> {
    const channel = new Channel<EngineNotice>()
    channel.onmessage = handler
    await invoke("subscribe_events", { channel })
  }

  event(cmd: EventCommand): Promise<void> {
    return invoke("event_command", { cmd })
  }

  frameDrawn(): Promise<void> {
    return invoke("frame_drawn")
  }

  engineInfo(): Promise<string> {
    return invoke("engine_info")
  }

  quit(): Promise<void> {
    return invoke("quit")
  }

  answerClose(close: boolean | null): Promise<void> {
    return invoke("answer_close", { close })
  }

  monitor(cmd: MonitorCommand): Promise<void> {
    return invoke("monitor_command", { cmd })
  }

  openAutoEventsDir(): Promise<void> {
    return invoke("open_auto_events_dir")
  }

  openSavedEventsDir(): Promise<void> {
    return invoke("open_saved_events_dir")
  }

  renderReportPng(theme: ReportTheme, tzOffsetSecs: number): Promise<string> {
    return invoke("render_report_png", { theme, tzOffsetSecs })
  }

  saveReportPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    defaultName?: string
  ): Promise<string | null> {
    return invoke("save_report_png", {
      theme,
      tzOffsetSecs,
      defaultName: defaultName ?? null,
    })
  }

  renderIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number
  ): Promise<string> {
    return invoke("render_intensity_png", {
      theme,
      tzOffsetSecs,
      scale,
      t0,
      t1,
    })
  }

  saveIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number,
    defaultName?: string
  ): Promise<string | null> {
    return invoke("save_intensity_png", {
      theme,
      tzOffsetSecs,
      scale,
      t0,
      t1,
      defaultName: defaultName ?? null,
    })
  }

  savePngBytes(
    pngBase64: string,
    defaultName?: string
  ): Promise<string | null> {
    return invoke("save_png_bytes", {
      pngBase64,
      defaultName: defaultName ?? null,
    })
  }

  logDir(): Promise<string | null> {
    return invoke("log_dir")
  }

  openLogDir(): Promise<void> {
    return invoke("open_log_dir")
  }

  async openLogWindow(): Promise<void> {
    await invoke("open_log_window")
  }

  async openHelicorderWindow(nslc?: string): Promise<void> {
    await invoke("open_helicorder_window", { nslc: nslc ?? null })
  }

  async openAnalysisWindow(
    nslc: string,
    t0?: number,
    t1?: number
  ): Promise<void> {
    await invoke("open_analysis_window", {
      nslc,
      t0: t0 ?? null,
      t1: t1 ?? null,
    })
  }

  analyzeChannel(
    nslc: string,
    opts?: { t0?: number; t1?: number; calibration?: CalibrationMode }
  ): Promise<ChannelAnalysisReport> {
    return invoke("analyze_channel", {
      nslc,
      t0: opts?.t0 ?? null,
      t1: opts?.t1 ?? null,
      calibration: opts?.calibration ?? "auto",
    })
  }

  intensityMap(t0: number, t1: number): Promise<IntensityMapView> {
    return invoke("intensity_map", { t0, t1 })
  }

  inspectChannel(
    nslc: string,
    opts?: { t0?: number; t1?: number }
  ): Promise<ChannelDetailsReport> {
    return invoke("inspect_channel", {
      nslc,
      t0: opts?.t0 ?? null,
      t1: opts?.t1 ?? null,
    })
  }

  getResponsesSummary(): Promise<ResponseInventorySummary> {
    return invoke("get_responses_summary")
  }

  importResponseFiles(paths: string[]): Promise<ResponseInventorySummary> {
    return invoke("import_response_files", { paths })
  }

  pickAndImportResponseFiles(): Promise<ResponseInventorySummary | null> {
    return invoke("pick_and_import_response_files")
  }

  pickAndImportResponseFolders(): Promise<ResponseInventorySummary | null> {
    return invoke("pick_and_import_response_folders")
  }

  queryResponses(filter = "", limit = 100): Promise<ResponseEpochEntry[]> {
    return invoke("query_responses", { filter, limit })
  }

  deleteResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    return invoke("delete_response_epoch", {
      net,
      sta,
      loc,
      cha,
      startMs,
    })
  }

  clearResponses(): Promise<ResponseInventorySummary> {
    return invoke("clear_responses")
  }

  classifyDroppedPaths(paths: string[]): Promise<DroppedPaths> {
    return invoke("classify_dropped_paths", { paths })
  }

  importTemporaryResponseFiles(
    paths: string[]
  ): Promise<ResponseInventorySummary> {
    return invoke("import_temporary_response_files", { paths })
  }

  queryTemporaryResponses(
    filter?: string,
    limit?: number
  ): Promise<ResponseEpochEntry[]> {
    return invoke("query_temporary_responses", { filter, limit })
  }

  deleteTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    return invoke("delete_temporary_response_epoch", {
      net,
      sta,
      loc,
      cha,
      startMs,
    })
  }

  clearTemporaryResponses(): Promise<ResponseInventorySummary> {
    return invoke("clear_temporary_responses")
  }

  saveTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    return invoke("save_temporary_response_epoch", {
      net,
      sta,
      loc,
      cha,
      startMs,
    })
  }

  saveTemporaryResponses(): Promise<ResponseInventorySummary> {
    return invoke("save_temporary_responses")
  }

  async openManualWindow(opts?: ManualWindowOptions): Promise<void> {
    await invoke("open_manual_window", {
      tab: opts?.tab ?? null,
      t0: opts?.t0 ?? null,
      t1: opts?.t1 ?? null,
      event: opts?.event ?? null,
    })
  }

  async probeHistoryRegion(
    params: HistoryRegionProbeParams
  ): Promise<HistorySourceCatalog[]> {
    return invoke<HistorySourceCatalog[]>("probe_history_region", {
      sourceIds: params.sourceIds,
      minLat: params.minLat,
      maxLat: params.maxLat,
      minLon: params.minLon,
      maxLon: params.maxLon,
      t0: params.t0,
      t1: params.t1,
    })
  }

  searchGlobalStations(
    query: string,
    limit = 40
  ): Promise<GlobalStationEntry[]> {
    return invoke<GlobalStationEntry[]>("search_global_stations", {
      query,
      limit,
    })
  }

  fetchHistory(
    t0: number,
    t1: number,
    targets: HistoryFetchTarget[]
  ): Promise<void> {
    return invoke("fetch_history", { t0, t1, targets })
  }

  pickMseedFiles(append = false): Promise<number> {
    return invoke("pick_mseed_files", { append })
  }

  importMseedPaths(paths: string[], append = false): Promise<number> {
    return invoke("import_mseed_paths", { paths, append })
  }
}

/** A store as an earlier session left it (`MockEngine.seedStore`). */
export interface MockStoreSeed {
  /** Applied in order, as another window would send them. */
  config?: ConfigCommand[]
  /** Saved as `monitor_configure` saves them. */
  monitor?: MonitorSettings
  /** Pinned as the live engine pins what is subscribed. */
  pins?: string[]
}

/** Replays frames from memory. Tests and, later, Playwright use this. */
export class MockEngine implements EngineClient {
  readonly viewports = new Map<string, ViewportSpec>()
  readonly helicorders = new Map<string, HelicorderSpec>()
  readonly removed: string[] = []
  readonly drawn: Frame[] = []
  readonly events: EventCommand[] = []
  /** The monitor commands the page sent, in order. */
  readonly monitorCommands: MonitorCommand[] = []
  /**
   * What the mock's own monitor startup ran, as the engine does once when
   * it starts (`runStartupSteps`, docs/STATE.md, "Startup"): configure with the
   * stored settings, then start when `autostart` is set. Not in
   * `monitorCommands`: the page sends none of it.
   */
  readonly monitorStartup: MonitorCommand[] = []
  autoEventsDirOpened = 0
  savedEventsDirOpened = 0
  logDirOpened = 0
  readonly mockLogDir = "/mock/QuakeNeko/logs"
  historyWindowsOpened = 0
  /** Every `openManualWindow` call's options, in order (`null` for none). */
  readonly manualWindows: (ManualWindowOptions | null)[] = []
  readonly historyFetches: {
    t0: number
    t1: number
    targets: HistoryFetchTarget[]
  }[] = []
  readonly connectedSources: DataSourceConfig[][] = []
  readonly testedSources: DataSourceConfig[] = []
  readonly mseedImports: { paths: string[]; append: boolean }[] = []
  readonly configCommands: ConfigCommand[] = []
  /** Every `subscribeChannels` call, in order. */
  readonly subscribeCalls: string[][] = []
  /** Every `unsubscribeChannels` call, in order. */
  readonly unsubscribeCalls: string[][] = []
  /**
   * Stands in for a manual window's engine: subscribing and unsubscribing
   * edit its dataset only and leave the settings alone (docs/STATE.md,
   * "Subscriptions"). Otherwise they pin and unpin, as the live engine does.
   */
  manual = false
  /** Refuse `set{time}` while set, as for an invalid host. */
  rejectNtp = false
  /**
   * How long a `discord_test` takes to answer, ms: long enough for a page to
   * show it is busy. The mock never contacts Discord: a URL whose token is
   * `ok` succeeds, any other valid URL fails as a wrong token does.
   */
  discordTestDelayMs = 400
  /** True while the mock runs at least one source. */
  connected = false
  quitRequested = false
  /** Every answer to a `close_requested` notice, in order. */
  readonly closeAnswers: (boolean | null)[] = []
  /** The mock event folder. Saving adds to it; tests may fill it directly. */
  readonly savedDir = "/mock/QuakeNeko/events"
  readonly saved = new Map<string, EventView>()
  /** What each saved file was reviewed from (its `session.source`). */
  private readonly savedSources = new Map<string, SavedSource>()
  /** Simulations of a made-up sea, with the engine's stages and notices. */
  readonly tsunami = new MockTsunami((notice) => this.pushEvent(notice))
  private frameHandlers: ((bytes: ArrayBuffer) => void)[] = []
  private eventHandlers: ((event: EngineNotice) => void)[] = []
  private lastFrame: ArrayBuffer | null = null
  private notices: EngineNotice[] = []
  /** The mock's response epochs (the store's `response_epochs` table). */
  private responseEpochs: ResponseEpochEntry[] = []
  private responsesRevision = 0
  private lastResponseImport: ResponseImportStats | null = null
  /** The mock's temporary response epochs (the in-memory store). */
  private temporaryEpochs: ResponseEpochEntry[] = []
  private lastTemporaryImport: ResponseImportStats | null = null
  /** The in-memory settings store behind `config()`. */
  private configView: ConfigView = defaultConfigView()
  private configWorkspace: Record<string, unknown> = {}
  /** The `window` section, which no view carries. */
  private configWindow: Record<string, unknown> = { windows: {} }
  /** Every `backup()` command, in order. */
  readonly backupCommands: BackupCommand[] = []
  /**
   * The mock's files for the backup, by `mock://` path: exports land here,
   * and tests seed archives to preview (`seedArchive`).
   */
  readonly archives = new Map<string, SettingsArchive>()
  /** What the open dialog picks for `preview` without a path; null closes it. */
  backupOpenPath: string | null = null
  /** The save dialog is closed for `export` without a path. */
  cancelBackupSave = false
  /** The previewed file under its token. It never expires in the mock. */
  private backupPending: { token: string; archive: SettingsArchive } | null =
    null
  private backupSeq = 0
  /** Ids of the sources the mock runs. */
  private liveSources = new Set<string>()
  /** `activeSignature` of the sources last applied; null before the first. */
  private appliedSignature: string | null = null
  /** True once the mock's monitor startup ran (`monitorStartup`). */
  private monitorStarted = false
  /**
   * Event-level fields of the workspace events, so a non-current event keeps
   * its origin, magnitudes and flags while another one is current. Filled from
   * every pushed view's current event and whenever an event stops being current.
   */
  private readonly details = new Map<string, EventDetail>()
  /** Every pick and event id seen so far: new ids never reuse one. */
  private readonly seenIds = new Set<string>()
  private readonly counters = { p: 0, e: 0 }

  setViewport(spec: ViewportSpec): Promise<void> {
    this.viewports.set(spec.id, spec)
    return Promise.resolve()
  }

  /**
   * The settings store in memory. A change bumps the revision and is
   * echoed as a `config` notice, except one to the workspace only, as the
   * engine does. Values are not validated, except the `discord` section,
   * which is checked with the engine's rules and error text.
   */
  config(cmd: ConfigCommand): Promise<ConfigView> {
    this.configCommands.push(cmd)
    const view = this.configView
    switch (cmd.type) {
      case "get":
        return Promise.resolve(
          cmd.include?.includes("workspace")
            ? { ...view, workspace: { ...this.configWorkspace } }
            : view
        )
      case "clear_caches":
        return Promise.resolve(view)
      case "set": {
        if (!SET_SECTIONS.has(cmd.section)) {
          return Promise.reject(
            new Error(`section "${cmd.section}" cannot be changed with set`)
          )
        }
        // A compare-and-set when a base is given; the workspace needs one.
        const base: unknown = cmd.base_revision
        const stored = view.section_revisions[cmd.section] ?? 0
        if (cmd.section === "workspace" && typeof base !== "number") {
          return Promise.reject(
            new Error(`set "workspace" needs base_revision`)
          )
        }
        if (typeof base === "number" && base !== stored) {
          return Promise.reject(
            new Error(
              `${STALE_REVISION}: section "${cmd.section}" is at revision ${stored}, not ${base}; load it again`
            )
          )
        }
        if (cmd.section === "workspace") {
          this.configWorkspace = { ...this.configWorkspace, ...cmd.patch }
          return Promise.resolve(this.commitConfig(view, ["workspace"]))
        }
        if (cmd.section === "time" && this.rejectNtp) {
          return Promise.reject(new Error("invalid settings: time.ntp_server"))
        }
        if (cmd.section === "discord") {
          // Validated as the engine does, with its error text.
          const checked = checkDiscordSettings(
            { ...view.discord, ...cmd.patch },
            view.limits.discord
          )
          if ("issues" in checked) {
            const problems = checked.issues
              .map((issue) => `${cmd.section}.${issue.path}: ${issue.message}`)
              .join("; ")
            return Promise.reject(new Error(`invalid settings: ${problems}`))
          }
          return Promise.resolve(
            this.commitConfig({ ...view, discord: checked.settings }, [
              "discord",
            ])
          )
        }
        const next: ConfigView = {
          ...view,
          [cmd.section]: { ...view[cmd.section], ...cmd.patch },
        }
        return Promise.resolve(this.commitConfig(next, [cmd.section]))
      }
      case "channel_prefs_set": {
        const key = storedNslc(cmd.nslc)
        if (!key) {
          return Promise.reject(new Error(`${cmd.nslc} is not NET.STA.LOC.CHA`))
        }
        const old = view.channel_prefs[key] ?? {}
        const spectroDb =
          cmd.spectro_db === undefined ? old.spectro_db : cmd.spectro_db
        const windowS =
          cmd.spectro_window_s === undefined
            ? old.spectro_window_s
            : cmd.spectro_window_s
        const entry: ChannelPrefs = {}
        if (spectroDb) {
          entry.spectro_db = spectroDb
        }
        if (typeof windowS === "number") {
          entry.spectro_window_s = windowS
        }
        const channels = Object.fromEntries(
          Object.entries(view.channel_prefs).filter(([nslc]) => nslc !== key)
        )
        if (Object.keys(entry).length > 0) {
          channels[key] = entry
        }
        return Promise.resolve(
          this.commitConfig({ ...view, channel_prefs: channels }, [
            "channel_prefs",
          ])
        )
      }
      case "source_upsert": {
        const source: ConfigSource = {
          ...cmd.source,
          streams: cmd.source.streams ?? [],
        }
        if (source.id.trim() === "" || source.endpoint.trim() === "") {
          return Promise.reject(new Error("invalid settings: source"))
        }
        const at = view.sources.findIndex((s) => s.id === source.id)
        const sources =
          at < 0
            ? [...view.sources, source]
            : view.sources.map((s, i) => (i === at ? source : s))
        return Promise.resolve(this.commitSources(sources))
      }
      case "source_remove": {
        if (view.builtin_ids.includes(cmd.id)) {
          return Promise.reject(
            new Error(`source "${cmd.id}" is built in and cannot be removed`)
          )
        }
        if (!view.sources.some((s) => s.id === cmd.id)) {
          return Promise.reject(new Error(`there is no source "${cmd.id}"`))
        }
        return Promise.resolve(
          this.commitSources(view.sources.filter((s) => s.id !== cmd.id))
        )
      }
      case "source_move": {
        const moved = view.sources.find((s) => s.id === cmd.id)
        if (!moved) {
          return Promise.reject(new Error(`there is no source "${cmd.id}"`))
        }
        const rest = view.sources.filter((s) => s.id !== cmd.id)
        const at =
          cmd.before === null ? -1 : rest.findIndex((s) => s.id === cmd.before)
        const sources =
          at < 0
            ? [...rest, moved]
            : [...rest.slice(0, at), moved, ...rest.slice(at)]
        return Promise.resolve(this.commitSources(sources))
      }
      case "sources_apply": {
        const enabled = view.sources.filter((s) => s.enabled)
        this.connectedSources.push(enabled)
        this.runSources(enabled.map((s) => s.id))
        this.appliedSignature = activeSignature(view.sources)
        return Promise.resolve(this.commitSources(view.sources))
      }
      case "source_connect": {
        const source = view.sources.find((s) => s.id === cmd.id)
        if (!source?.enabled) {
          return Promise.reject(
            new Error(`source "${cmd.id}" is not an enabled source`)
          )
        }
        this.runSources([...this.liveSources, cmd.id])
        return Promise.resolve(view)
      }
      case "source_disconnect":
        this.runSources([...this.liveSources].filter((id) => id !== cmd.id))
        return Promise.resolve(view)
      case "sources_connect_all":
        this.runSources(view.sources.filter((s) => s.enabled).map((s) => s.id))
        return Promise.resolve(view)
      case "sources_disconnect_all":
        this.runSources([])
        return Promise.resolve(view)
      case "source_refresh_fdsn":
        return Promise.resolve(view)
      case "discord_test":
        return this.discordTest(cmd)
    }
  }

  /** `discord_test`, answered after `discordTestDelayMs` with the engine's texts. */
  private discordTest(target: DiscordTarget): Promise<ConfigView> {
    const answer = (): ConfigView => {
      let url: string
      if ("url" in target) {
        url = target.url.trim()
      } else {
        const hooks = this.configView.discord.webhooks
        const hook = hooks[target.index]
        if (!hook) {
          throw new Error(
            `there is no webhook ${target.index}; ${hooks.length} webhook(s) are saved`
          )
        }
        url = hook.url.trim()
      }
      const parts = parseWebhookUrl(url)
      if (!parts) {
        throw new Error(`the webhook URL ${WEBHOOK_URL_RULE}`)
      }
      if (parts.token !== "ok") {
        throw new Error(
          `Discord answered 401 Invalid Webhook Token for webhook ${maskWebhookUrl(url)}: it does not exist or the URL is wrong`
        )
      }
      return this.configView
    }
    return new Promise((resolve, reject) => {
      setTimeout(() => {
        try {
          resolve(answer())
        } catch (err) {
          reject(err instanceof Error ? err : new Error(String(err)))
        }
      }, this.discordTestDelayMs)
    })
  }

  /**
   * The backup over the in-memory store and `archives`. Values are not
   * validated, except the archive envelope, section schemas and import
   * modes; response epochs are the mock's own entries, every one an import.
   * An apply commits the settings once and echoes them, as the engine does,
   * also when it wrote only the workspace (and the windows).
   */
  backup(cmd: BackupCommand): Promise<BackupReply> {
    this.backupCommands.push(cmd)
    try {
      return Promise.resolve(this.runBackup(cmd))
    } catch (err) {
      return Promise.reject(err instanceof Error ? err : new Error(String(err)))
    }
  }

  /** Puts an archive with `sections` at `path` for `preview`. */
  seedArchive(path: string, sections: SettingsArchive["sections"]): string {
    this.archives.set(path, {
      format: "quakeneko-settings",
      version: 1,
      app_version: "0.1.0",
      created: "2026-12-15T02:36:12Z",
      sections: structuredClone(sections),
    })
    return path
  }

  private runBackup(cmd: BackupCommand): BackupReply {
    switch (cmd.type) {
      case "inventory":
        return {
          type: "inventory",
          sections: BACKUP_SECTIONS.map((s) => this.backupInfo(s)),
        }
      case "export":
        return this.backupExport(
          cmd.sections,
          cmd.include_downloaded_responses ?? false,
          cmd.path
        )
      case "preview":
        return this.backupPreview(cmd.path)
      case "apply":
        return this.backupApply(cmd.token, cmd.plan)
      case "discard":
        // Idempotent, as the engine: only this very token is dropped.
        if (this.backupPending?.token === cmd.token) {
          this.backupPending = null
        }
        return { type: "discarded" }
    }
  }

  /** A section's data as an export writes it (sources not redacted yet). */
  private backupData(
    section: SectionName,
    includeDownloaded = false
  ): Record<string, unknown> {
    const view = this.configView
    switch (section) {
      case "sources":
        return { sources: structuredClone(view.sources) }
      case "channel_prefs":
        return { channels: structuredClone(view.channel_prefs) }
      case "workspace":
        return structuredClone(this.configWorkspace)
      case "window":
        return structuredClone(this.configWindow)
      case "responses":
        return {
          include_downloaded: includeDownloaded,
          epochs: this.responseEpochs.map(mockEpochDoc),
        }
      default:
        return structuredClone(view[section]) as unknown as Record<
          string,
          unknown
        >
    }
  }

  private backupInfo(section: SectionName): BackupSectionInfo {
    const data = this.backupData(section)
    const info: BackupSectionInfo = {
      section,
      summary: backupSummary(section, data),
      bytes: JSON.stringify(data).length,
      items: KEYED_SECTIONS.has(section)
        ? keyedItems(section, data).size
        : null,
      default_export: section !== "window" && section !== "responses",
      read_only: this.configView.read_only_sections.includes(section),
    }
    if (section === "responses") {
      info.downloaded = { items: 0, bytes: 0 }
    }
    return info
  }

  private backupExport(
    sections: SectionName[],
    includeDownloaded: boolean,
    path: string | null
  ): BackupReply {
    for (const section of sections) {
      if (!BACKUP_SECTIONS.includes(section)) {
        throw new Error(`section ${section}: no codec for this section`)
      }
      if (this.configView.read_only_sections.includes(section)) {
        throw new Error(`section ${section}: written by a newer QuakeNeko`)
      }
    }
    let target = path
    if (target === null) {
      if (this.cancelBackupSave) {
        return { type: "cancelled" }
      }
      this.backupSeq += 1
      target = `mock://quakeneko-${this.backupSeq}.json.gz`
    }
    const chosen = BACKUP_SECTIONS.filter((s) => sections.includes(s))
    const redacted: string[] = []
    const archive: SettingsArchive = {
      format: "quakeneko-settings",
      version: 1,
      app_version: "0.1.0",
      created: "2026-12-15T02:36:12Z",
      sections: {},
    }
    for (const section of chosen) {
      const data = this.backupData(section, includeDownloaded)
      if (section === "sources") {
        data.sources = this.configView.sources.map((source) => {
          const endpoint = redactUserinfo(source.endpoint)
          const fdsn = redactUserinfo(source.fdsn)
          if (endpoint === null && fdsn === null) {
            return { ...source }
          }
          redacted.push(source.id)
          return {
            ...source,
            endpoint: endpoint ?? source.endpoint,
            fdsn: fdsn ?? source.fdsn,
          }
        })
      }
      archive.sections[section] = { schema: 1, data }
    }
    this.archives.set(target, archive)
    return {
      type: "exported",
      path: target,
      bytes: JSON.stringify(archive).length,
      sections: chosen,
      redacted,
    }
  }

  private backupPreview(path: string | null): BackupReply {
    const target = path ?? this.backupOpenPath
    if (target === null) {
      return { type: "cancelled" }
    }
    const archive = this.archives.get(target)
    if (!archive) {
      throw new Error(`${target}: no such file`)
    }
    if (archive.format !== "quakeneko-settings") {
      throw new Error(
        `not_an_archive: format is ${JSON.stringify(archive.format)}, not "quakeneko-settings"`
      )
    }
    if (archive.version !== 1) {
      throw new Error(
        `unsupported_version: container version ${archive.version} is not supported; this build reads version 1`
      )
    }
    this.backupSeq += 1
    const token = `mock-backup-${this.backupSeq}`
    this.backupPending = { token, archive: structuredClone(archive) }
    const sections = Object.entries(archive.sections)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([name, envelope]) => this.previewSection(name, envelope))
    return {
      type: "preview",
      token,
      file: {
        name: target.split("/").pop() ?? target,
        version: archive.version,
        app_version: archive.app_version,
        created: archive.created,
      },
      problems: [],
      sections,
    }
  }

  /** Errors that disable a section of the file. */
  private backupProblems(
    section: SectionName,
    envelope: { schema: number; data: unknown }
  ): BackupProblem[] {
    const error = (code: string, message: string): BackupProblem => ({
      code,
      severity: "error",
      section,
      message,
    })
    if (!Number.isInteger(envelope.schema) || envelope.schema < 1) {
      return [error("invalid_section", "schema must be a positive integer")]
    }
    const data = envelope.data
    if (typeof data !== "object" || data === null || Array.isArray(data)) {
      return [error("invalid_section", "data must be an object")]
    }
    if (envelope.schema > 1) {
      return [
        error(
          "newer_schema",
          `written by a newer QuakeNeko (schema ${envelope.schema}; this build knows up to 1)`
        ),
      ]
    }
    if (this.configView.read_only_sections.includes(section)) {
      return [
        error(
          "newer_schema",
          "the stored section was written by a newer QuakeNeko"
        ),
      ]
    }
    return []
  }

  private previewSection(
    name: string,
    envelope: { schema: number; data: unknown }
  ): BackupSectionPreview {
    const bytes = JSON.stringify(envelope).length
    const section = BACKUP_SECTIONS.find((s) => s === name)
    if (!section) {
      return {
        section: name,
        known: false,
        summary: { kind: "empty" },
        bytes,
        modes: [],
        default_mode: "skip",
        problems: [
          {
            code: "unknown_section",
            severity: "warning",
            section: name,
            message:
              "this version of QuakeNeko does not know this section; it is ignored",
          },
        ],
        diff: { fields: [] },
        importable: false,
        selected: false,
      }
    }
    const modes = backupModes(section)
    const mode = modes[0]
    const data = asRecord(envelope.data)
    const problems = this.backupProblems(section, envelope)
    const importable = problems.every((p) => p.severity === "warning")
    const diff: BackupDiff = importable
      ? backupDiff(section, this.backupData(section, true), data, mode)
      : { fields: [] }
    return {
      section,
      known: true,
      summary: backupSummary(section, data),
      bytes,
      modes,
      default_mode: mode,
      problems,
      diff,
      importable,
      selected: importable && backupChanges(diff),
    }
  }

  private backupApply(
    token: string,
    plan: Partial<Record<SectionName, ImportMode>>
  ): BackupReply {
    const pending = this.backupPending
    if (pending?.token !== token) {
      throw new Error(BACKUP_EXPIRED)
    }
    const refuse = (section: string, message: string): Error =>
      new Error(`the archive cannot be applied: ${section}: ${message}`)
    for (const name of Object.keys(plan)) {
      if (!BACKUP_SECTIONS.some((s) => s === name)) {
        throw refuse(name, "no codec for this section")
      }
    }
    const chosen: [SectionName, ImportMode, Record<string, unknown>][] = []
    for (const section of BACKUP_SECTIONS) {
      const mode = plan[section]
      if (mode === undefined || mode === "skip") {
        continue
      }
      const envelope = pending.archive.sections[section]
      if (!envelope) {
        throw refuse(section, "the section is not in the file")
      }
      if (!backupModes(section).includes(mode)) {
        throw refuse(section, `import mode ${mode} is not allowed`)
      }
      const [problem] = this.backupProblems(section, envelope)
      if (problem) {
        throw refuse(section, problem.message)
      }
      chosen.push([section, mode, asRecord(envelope.data)])
    }
    // Every planned section was checked: now they are written together.
    const acceleration = this.configView.general.hardware_acceleration
    let next = this.configView
    let windowChanged = false
    let responses = false
    const written: SectionName[] = []
    const applied: BackupAppliedSection[] = []
    for (const [section, mode, data] of chosen) {
      const diff = backupDiff(
        section,
        this.backupData(section, true),
        data,
        mode
      )
      const counts =
        "fields" in diff
          ? {
              added: 0,
              changed: diff.fields.length > 0 ? 1 : 0,
              removed: 0,
              unchanged: diff.fields.length > 0 ? 0 : 1,
            }
          : diff
      applied.push({ section, mode, ...counts, problems: [] })
      switch (section) {
        case "workspace":
          this.configWorkspace = structuredClone(data)
          written.push(section)
          break
        case "window":
          windowChanged = counts.changed > 0
          this.configWindow = structuredClone(data)
          written.push(section)
          break
        case "responses": {
          const incoming = asArray(data.epochs).map(mockEpochEntry)
          if (mode === "overwrite" && incoming.length > 0) {
            this.responseEpochs = incoming
          } else {
            for (const epoch of incoming) {
              const at = this.responseEpochs.findIndex(
                (e) => epochKey(e) === epochKey(epoch)
              )
              if (at >= 0) {
                this.responseEpochs[at] = epoch
              } else {
                this.responseEpochs.push(epoch)
              }
            }
          }
          responses = true
          break
        }
        default:
          next = withBackup(next, section, mode, data)
          written.push(section)
      }
    }
    if (written.includes("sources")) {
      next = {
        ...next,
        needs_apply:
          this.appliedSignature !== null &&
          activeSignature(next.sources) !== this.appliedSignature,
      }
    }
    if (written.length > 0) {
      this.commitConfig(next, written)
      // A commit of only the layout echoes nothing by itself; the shell's
      // hub then sends the view, whose workspace revision tells the main
      // window to load its layout again (docs/STATE.md,
      // "The main window's layout").
      if (
        written.includes("workspace") &&
        written.every((s) => s === "workspace" || s === "window")
      ) {
        this.publishConfig()
      }
    }
    if (responses) {
      this.commitResponses()
    }
    this.backupPending = null
    return {
      type: "applied",
      sections: applied,
      restart_needed:
        windowChanged ||
        this.configView.general.hardware_acceleration !== acceleration,
    }
  }

  /**
   * The engine's startup steps, run from the store's values when it starts:
   * the monitor's (docs/STATE.md, "Startup") and the source startup, which
   * records the sources as applied. Each runs once; a manual window's
   * engine runs neither.
   */
  runStartupSteps(): void {
    if (this.manual) {
      return
    }
    const view = this.configView
    this.runMonitorStartup(view.monitor)
    if (this.appliedSignature === null) {
      this.runSources(
        view.sources.filter((s) => s.enabled && s.auto_connect).map((s) => s.id)
      )
      this.appliedSignature = activeSignature(view.sources)
    }
  }

  /** Called after every change of the settings store. */
  onStoreChange: (() => void) | null = null

  /**
   * The settings store as it outlives a window (the browser harness keeps
   * it across reloads when a test asks it to).
   */
  storeSnapshot(): { view: ConfigView; workspace: Record<string, unknown> } {
    return structuredClone({
      view: this.configView,
      workspace: this.configWorkspace,
    })
  }

  /**
   * Writes the store as an earlier session left it, before any page uses
   * this engine (the browser harness, for a test). Nothing of it is
   * recorded as sent by the page; the startup steps run with
   * `runStartupSteps`.
   */
  seedStore(seed: MockStoreSeed): void {
    const manual = this.manual
    this.manual = false
    for (const cmd of seed.config ?? []) {
      void this.config(cmd)
    }
    if (seed.monitor) {
      void this.monitor({ type: "monitor_configure", ...seed.monitor })
    }
    if (seed.pins) {
      void this.subscribeChannels(seed.pins)
    }
    this.manual = manual
    this.configCommands.length = 0
    this.monitorCommands.length = 0
    this.subscribeCalls.length = 0
  }

  /**
   * Starts from a store another page left, as a new engine opens the
   * app's store. The startup steps run with `runStartupSteps`.
   */
  restoreStore(saved: {
    view: ConfigView
    workspace: Record<string, unknown>
  }): void {
    this.configView = structuredClone(saved.view)
    this.configWorkspace = structuredClone(saved.workspace)
  }

  /**
   * Sends the current view as a `config` notice, retained for later
   * subscribers, as the shell does for every window.
   */
  publishConfig(): void {
    this.pushEvent({ type: "config", config: this.configView })
  }

  /** Stores `sources` and what derives from them, under a new revision. */
  private commitSources(sources: ConfigSource[]): ConfigView {
    const needsApply =
      this.appliedSignature !== null &&
      activeSignature(sources) !== this.appliedSignature
    return this.commitConfig(
      {
        ...this.configView,
        sources,
        needs_apply: needsApply,
        history_sources: historySourcesOf(sources),
      },
      ["sources"]
    )
  }

  /** The mock runs exactly the sources `ids`. */
  private runSources(ids: readonly string[]): void {
    this.liveSources = new Set(ids)
    this.connected = this.liveSources.size > 0
  }

  /** Store `next` under a new revision and echo it unless only the workspace changed. */
  private commitConfig(next: ConfigView, sections: SectionName[]): ConfigView {
    const revision = this.configView.revision + 1
    const sectionRevisions = { ...next.section_revisions }
    for (const section of sections) {
      sectionRevisions[section] = revision
    }
    const view = { ...next, revision, section_revisions: sectionRevisions }
    this.configView = view
    this.onStoreChange?.()
    if (sections.some((s) => s !== "workspace" && s !== "window")) {
      this.pushEvent({ type: "config", config: view })
    }
    return view
  }

  setHelicorder(spec: HelicorderSpec): Promise<void> {
    this.helicorders.set(spec.id, spec)
    return Promise.resolve()
  }

  removeViewport(id: string): Promise<void> {
    this.viewports.delete(id)
    this.helicorders.delete(id)
    this.removed.push(id)
    return Promise.resolve()
  }

  frameDrawn(frame: Frame): Promise<void> {
    this.drawn.push(frame)
    return Promise.resolve()
  }

  engineInfo(): Promise<string> {
    return Promise.resolve("0.1.0")
  }

  quit(): Promise<void> {
    this.quitRequested = true
    return Promise.resolve()
  }

  answerClose(close: boolean | null): Promise<void> {
    this.closeAnswers.push(close)
    return Promise.resolve()
  }

  /**
   * Records the command. `monitor_configure` is checked against
   * `limits.monitor` and stored in the view, echoed as a `config` notice,
   * as the shell does; a refused one changes nothing. Tests push `monitor`
   * / `auto_events` notices themselves.
   */
  monitor(cmd: MonitorCommand): Promise<void> {
    this.monitorCommands.push(cmd)
    if (cmd.type === "monitor_configure") {
      const { type: _type, ...settings } = cmd
      const limits = this.configView.limits.monitor
      const within = (v: number, [min, max]: [number, number]) =>
        Number.isFinite(v) && v >= min && v <= max
      if (
        !within(settings.step_s, limits.step_s) ||
        !within(settings.window_s, limits.window_s) ||
        !within(settings.notify_magnitude, limits.notify_magnitude)
      ) {
        return Promise.reject(new Error("invalid settings: monitor"))
      }
      const exclude = [
        ...new Set(settings.exclude.map((c) => c.trim().toUpperCase())),
      ]
      this.commitConfig(
        { ...this.configView, monitor: { ...settings, exclude } },
        ["monitor"]
      )
    }
    return Promise.resolve()
  }

  /** The engine's monitor startup: once per engine. */
  private runMonitorStartup(settings: MonitorSettings): void {
    if (this.monitorStarted) {
      return
    }
    this.monitorStarted = true
    this.monitorStartup.push({
      type: "monitor_configure",
      ...settings,
      exclude: [...settings.exclude],
    })
    if (settings.autostart) {
      this.monitorStartup.push({ type: "monitor_start" })
    }
  }

  openAutoEventsDir(): Promise<void> {
    this.autoEventsDirOpened += 1
    return Promise.resolve()
  }

  openSavedEventsDir(): Promise<void> {
    this.savedEventsDirOpened += 1
    return Promise.resolve()
  }

  renderReportPng(_theme: ReportTheme, _tzOffsetSecs: number): Promise<string> {
    // 1x1 transparent PNG base64 placeholder for unit tests.
    return Promise.resolve(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII="
    )
  }

  saveReportPng(
    _theme: ReportTheme,
    _tzOffsetSecs: number,
    defaultName?: string
  ): Promise<string | null> {
    return Promise.resolve(defaultName ?? "quakeneko-report.png")
  }

  /** Every intensity image the page asked for, drawn or saved, in order. */
  readonly intensityPngRequests: IntensityPngRequest[] = []

  renderIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number
  ): Promise<string> {
    this.intensityPngRequests.push({
      op: "render",
      theme,
      tzOffsetSecs,
      scale,
      t0,
      t1,
      defaultName: null,
    })
    // A 1×1 placeholder per theme, so a theme change shows another image.
    return Promise.resolve(MOCK_INTENSITY_PNG[theme])
  }

  saveIntensityPng(
    theme: ReportTheme,
    tzOffsetSecs: number,
    scale: IntensityScaleId,
    t0: number,
    t1: number,
    defaultName?: string
  ): Promise<string | null> {
    this.intensityPngRequests.push({
      op: "save",
      theme,
      tzOffsetSecs,
      scale,
      t0,
      t1,
      defaultName: defaultName ?? null,
    })
    return Promise.resolve(defaultName ?? "quakeneko-intensity.png")
  }

  savePngBytes(
    _pngBase64: string,
    defaultName?: string
  ): Promise<string | null> {
    return Promise.resolve(defaultName ?? "quakeneko-analysis.png")
  }

  logDir(): Promise<string | null> {
    return Promise.resolve(this.mockLogDir)
  }

  openLogDir(): Promise<void> {
    this.logDirOpened += 1
    return Promise.resolve()
  }

  openLogWindow(): Promise<void> {
    this.logDirOpened += 1
    return Promise.resolve()
  }

  openHelicorderWindow(_nslc?: string): Promise<void> {
    return Promise.resolve()
  }

  openAnalysisWindow(_nslc: string, _t0?: number, _t1?: number): Promise<void> {
    return Promise.resolve()
  }

  analyzeChannel(
    _nslc: string,
    _opts?: { t0?: number; t1?: number; calibration?: CalibrationMode }
  ): Promise<ChannelAnalysisReport> {
    return Promise.reject(
      new Error("analyzeChannel not available in fake engine")
    )
  }

  /** Every `intensityMap` window asked for, in order. */
  readonly intensityRequests: { t0: number; t1: number }[] = []
  /** The stations `intensityMap` answers with; tests fill it. */
  intensityStations: StationIntensity[] = []

  intensityMap(t0: number, t1: number): Promise<IntensityMapView> {
    this.intensityRequests.push({ t0, t1 })
    const stations = this.intensityStations
    return Promise.resolve({
      id: this.intensityRequests.length,
      t0,
      t1,
      total: stations.length,
      measured: stations.filter((s) => s.status === "ok").length,
      cached: false,
      stations,
    })
  }

  inspectChannel(
    _nslc: string,
    _opts?: { t0?: number; t1?: number }
  ): Promise<ChannelDetailsReport> {
    return Promise.reject(
      new Error("inspectChannel not available in fake engine")
    )
  }

  /** The summary of the mock's response epochs, as the store computes it. */
  private responsesSummary(): ResponseInventorySummary {
    const epochs = this.responseEpochs
    const temporary = this.temporaryEpochs
    const channel = (e: ResponseEpochEntry) =>
      `${e.net}.${e.sta}.${e.loc}.${e.cha}`
    const station = (e: ResponseEpochEntry) => `${e.net}.${e.sta}`
    return {
      db_path: ":memory:",
      station_count: new Set(epochs.map(station)).size,
      channel_count: new Set(epochs.map(channel)).size,
      epoch_count: epochs.length,
      formats: [...new Set(epochs.map((e) => e.format))].sort(),
      last_import: this.lastResponseImport,
      temporary_station_count: new Set(temporary.map(station)).size,
      temporary_channel_count: new Set(temporary.map(channel)).size,
      temporary_epoch_count: temporary.length,
      temporary_last_import: this.lastTemporaryImport,
    }
  }

  /**
   * Sends the current responses summary as a `responses` notice, retained
   * for later subscribers, as the shell does for every window after each
   * change of the response table.
   */
  publishResponses(): void {
    this.pushEvent({
      type: "responses",
      summary: this.responsesSummary(),
      revision: this.responsesRevision,
    })
  }

  /** One write to the response table: a new revision, then the notice. */
  private commitResponses(): ResponseInventorySummary {
    this.responsesRevision += 1
    this.publishResponses()
    return this.responsesSummary()
  }

  /**
   * Stores `epochs` as an import of `files` files would, replacing epochs
   * with the same channel and start, and announces the new summary. Stands
   * in for an import from another window (tests).
   */
  addResponseEpochs(
    epochs: ResponseEpochEntry[],
    files = 1
  ): ResponseInventorySummary {
    const key = (e: ResponseEpochEntry) =>
      `${e.net}.${e.sta}.${e.loc}.${e.cha}@${e.start_ms}`
    let added = 0
    let replaced = 0
    for (const epoch of epochs) {
      const at = this.responseEpochs.findIndex((e) => key(e) === key(epoch))
      if (at >= 0) {
        this.responseEpochs[at] = epoch
        replaced += 1
      } else {
        this.responseEpochs.push(epoch)
        added += 1
      }
    }
    this.lastResponseImport = {
      files_scanned: files,
      added,
      replaced,
      errors: [],
    }
    return this.commitResponses()
  }

  getResponsesSummary(): Promise<ResponseInventorySummary> {
    return Promise.resolve(this.responsesSummary())
  }

  /** The mock parses nothing: an import scans the files and adds no epoch. */
  importResponseFiles(paths: string[]): Promise<ResponseInventorySummary> {
    return Promise.resolve(this.addResponseEpochs([], paths.length))
  }

  pickAndImportResponseFiles(): Promise<ResponseInventorySummary | null> {
    return Promise.resolve(null)
  }

  pickAndImportResponseFolders(): Promise<ResponseInventorySummary | null> {
    return Promise.resolve(null)
  }

  queryResponses(filter = "", limit = 100): Promise<ResponseEpochEntry[]> {
    return Promise.resolve(queryMockEpochs(this.responseEpochs, filter, limit))
  }

  deleteResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    this.responseEpochs = this.responseEpochs.filter(
      (e) =>
        !(
          e.net === net &&
          e.sta === sta &&
          e.loc === loc &&
          e.cha === cha &&
          e.start_ms === startMs
        )
    )
    return Promise.resolve(this.commitResponses())
  }

  clearResponses(): Promise<ResponseInventorySummary> {
    this.responseEpochs = []
    this.lastResponseImport = null
    return Promise.resolve(this.commitResponses())
  }

  classifyDroppedPaths(paths: string[]): Promise<DroppedPaths> {
    const clean = paths.filter((p) => p.trim().length > 0)
    return Promise.resolve({
      responses: clean.filter(mockIsResponseFile),
      others: clean.filter((p) => !mockIsResponseFile(p)),
    })
  }

  /**
   * Stores `epochs` as temporary ones, as a temporary import of `files`
   * files would, replacing those with the same channel and start, and
   * announces the new summary (tests).
   */
  addTemporaryResponseEpochs(
    epochs: ResponseEpochEntry[],
    files = 1
  ): ResponseInventorySummary {
    let added = 0
    let replaced = 0
    for (const epoch of epochs) {
      const entry = { ...epoch, temporary: true }
      const at = this.temporaryEpochs.findIndex(
        (e) => epochKey(e) === epochKey(entry)
      )
      if (at >= 0) {
        this.temporaryEpochs[at] = entry
        replaced += 1
      } else {
        this.temporaryEpochs.push(entry)
        added += 1
      }
    }
    this.lastTemporaryImport = {
      files_scanned: files,
      added,
      replaced,
      errors: [],
    }
    return this.commitResponses()
  }

  /** The mock parses nothing: an import scans the files and adds no epoch. */
  importTemporaryResponseFiles(
    paths: string[]
  ): Promise<ResponseInventorySummary> {
    return Promise.resolve(this.addTemporaryResponseEpochs([], paths.length))
  }

  queryTemporaryResponses(
    filter = "",
    limit = 100
  ): Promise<ResponseEpochEntry[]> {
    return Promise.resolve(queryMockEpochs(this.temporaryEpochs, filter, limit))
  }

  deleteTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    const key = `${net}.${sta}.${loc}.${cha}@${startMs}`
    this.temporaryEpochs = this.temporaryEpochs.filter(
      (e) => epochKey(e) !== key
    )
    return Promise.resolve(this.commitResponses())
  }

  clearTemporaryResponses(): Promise<ResponseInventorySummary> {
    this.temporaryEpochs = []
    this.lastTemporaryImport = null
    return Promise.resolve(this.commitResponses())
  }

  /** Moves the temporary epochs `which` picks into the saved ones. */
  private saveTemporary(
    which: (e: ResponseEpochEntry) => boolean
  ): ResponseInventorySummary {
    for (const epoch of this.temporaryEpochs.filter(which)) {
      const entry = { ...epoch, temporary: false }
      const at = this.responseEpochs.findIndex(
        (e) => epochKey(e) === epochKey(entry)
      )
      if (at >= 0) {
        this.responseEpochs[at] = entry
      } else {
        this.responseEpochs.push(entry)
      }
    }
    this.temporaryEpochs = this.temporaryEpochs.filter((e) => !which(e))
    return this.commitResponses()
  }

  saveTemporaryResponseEpoch(
    net: string,
    sta: string,
    loc: string,
    cha: string,
    startMs: number
  ): Promise<ResponseInventorySummary> {
    const key = `${net}.${sta}.${loc}.${cha}@${startMs}`
    return Promise.resolve(this.saveTemporary((e) => epochKey(e) === key))
  }

  saveTemporaryResponses(): Promise<ResponseInventorySummary> {
    return Promise.resolve(this.saveTemporary(() => true))
  }

  openManualWindow(opts?: ManualWindowOptions): Promise<void> {
    this.historyWindowsOpened += 1
    this.manualWindows.push(opts ?? null)
    return Promise.resolve()
  }

  /** Finds no station in any listed source; unlisted ids are skipped, as the engine does. */
  probeHistoryRegion(
    params: HistoryRegionProbeParams
  ): Promise<HistorySourceCatalog[]> {
    const listed = new Set(this.configView.history_sources.map((s) => s.id))
    return Promise.resolve(
      [...new Set(params.sourceIds)]
        .filter((id) => listed.has(id))
        .map((id) => ({ id, stations: [], error: null }))
    )
  }

  globalStations: GlobalStationEntry[] = []

  searchGlobalStations(
    query: string,
    limit = 40
  ): Promise<GlobalStationEntry[]> {
    const q = query.trim().toLowerCase()
    if (q === "") {
      return Promise.resolve([])
    }
    return Promise.resolve(
      this.globalStations
        .filter((e) => `${e.net}.${e.sta} ${e.name}`.toLowerCase().includes(q))
        .slice(0, limit)
    )
  }

  /** Records the fetch; refused, as by the engine, when a target names no listed source. */
  fetchHistory(
    t0: number,
    t1: number,
    targets: HistoryFetchTarget[]
  ): Promise<void> {
    this.historyFetches.push({ t0, t1, targets })
    const listed = new Set(this.configView.history_sources.map((s) => s.id))
    const unknown = targets
      .filter((target) => target.channels.length > 0)
      .map((target) => target.source_id)
      .filter((id) => !listed.has(id))
    return unknown.length > 0
      ? Promise.reject(
          new Error(
            `not an enabled history source in the settings: ${unknown.join(", ")}`
          )
        )
      : Promise.resolve()
  }

  searchAvailableStreams(_query: string, _limit = 60): Promise<string[]> {
    return Promise.resolve([])
  }

  listAvailableStations(): Promise<AvailableServerStation[]> {
    return Promise.resolve([])
  }

  subscribeChannels(nslcs: string[]): Promise<void> {
    this.subscribeCalls.push([...nslcs])
    if (!this.manual) {
      this.editSubscriptions(nslcs, true)
    }
    return Promise.resolve()
  }

  unsubscribeChannels(nslcs: string[]): Promise<void> {
    this.unsubscribeCalls.push([...nslcs])
    if (!this.manual) {
      this.editSubscriptions(nslcs, false)
    }
    return Promise.resolve()
  }

  /**
   * Pin (`pin`) or unpin `nslcs` in the settings, as the live engine's
   * `subscribe` / `unsubscribe` do: one state per channel, sorted sets, and
   * no new revision when nothing changes.
   */
  private editSubscriptions(nslcs: readonly string[], pin: boolean): void {
    const view = this.configView
    const states = new Map<string, boolean>()
    for (const key of view.subscriptions.unpinned) {
      states.set(key, false)
    }
    for (const key of view.subscriptions.pinned) {
      states.set(key, true)
    }
    let changed = false
    for (const raw of nslcs) {
      const key = storedNslc(raw)
      if (key && states.get(key) !== pin) {
        states.set(key, pin)
        changed = true
      }
    }
    if (!changed) {
      return
    }
    const keys = [...states.keys()].sort()
    this.commitConfig(
      {
        ...view,
        subscriptions: {
          pinned: keys.filter((key) => states.get(key)),
          unpinned: keys.filter((key) => !states.get(key)),
        },
      },
      ["subscriptions"]
    )
  }

  testSource(source: DataSourceConfig): Promise<SourceTestResult> {
    this.testedSources.push(source)
    return Promise.resolve({
      ok: true,
      protocol: source.protocol,
      endpoint: source.endpoint,
      channels: 8,
      stations: 4,
      detail: "mock ok",
    })
  }

  pickMseedFiles(_append = false): Promise<number> {
    return Promise.resolve(0)
  }

  importMseedPaths(paths: string[], append = false): Promise<number> {
    this.mseedImports.push({ paths, append })
    return Promise.resolve(paths.length)
  }

  subscribeFrames(handler: (bytes: ArrayBuffer) => void): Promise<void> {
    this.frameHandlers.push(handler)
    if (this.lastFrame) {
      handler(this.lastFrame)
    }
    return Promise.resolve()
  }

  /**
   * Records every command, then answers the workspace commands the way the
   * engine does, without a clock, so the page can be driven end to end. The
   * workspace is the last pushed `event` view: each command is applied to it
   * and the whole resulting view is pushed. Job commands (`auto_pick`,
   * `locate`, ...) are only recorded: tests push those results themselves.
   */
  event(cmd: EventCommand): Promise<void> {
    this.events.push(cmd)
    switch (cmd.type) {
      case "load_catalog_event":
      case "open_auto_event":
      case "auto_pick":
      case "locate":
      case "add_global_stations":
      case "undo":
      case "redo":
      case "cancel_job":
      case "refresh_catalog":
        break
      case "list_saved_events":
        this.pushSavedEvents()
        break
      case "build_tables3d":
        if (this.currentEvent()) {
          this.pushEventView(
            this.render(this.load(), null, {
              pending: null,
              progress: null,
              tables: {
                requested: 5,
                ready: 0,
                pending: 5,
                building: 0,
                failed: 0,
              },
            })
          )
        }
        break
      default:
        // Refused while a job runs: the workspace stays as it is.
        if (
          LOCKED_WHILE_PENDING.has(cmd.type) &&
          this.currentEvent()?.pending != null
        ) {
          break
        }
        this.pushEventView(this.apply(this.load(), cmd))
        if (cmd.type === "save_event" || cmd.type === "save_events") {
          this.pushSavedEvents()
        }
        break
    }
    return Promise.resolve()
  }

  /** Applies one workspace command and returns the view to push. */
  private apply(ws: Workspace, cmd: EventCommand): EventView {
    switch (cmd.type) {
      case "place_pick": {
        const nslc = nslcKey(cmd.nslc)
        const station = stationKey(nslc)
        const existing = ws.picks.find(
          (pick) =>
            pick.event_id === ws.currentId &&
            pick.phase === cmd.phase &&
            stationKey(pick.nslc) === station
        )
        if (existing) {
          setPick(ws, existing.id, { nslc, time: cmd.time, ...MANUAL })
        } else {
          ws.picks = [
            ...ws.picks,
            {
              id: this.newId("p"),
              event_id: ws.currentId,
              nslc,
              phase: cmd.phase,
              time: cmd.time,
              uncertainty: null,
              weight: 0,
              polarity: "unknown",
              ...MANUAL,
            },
          ]
        }
        this.touch(ws.currentId)
        return this.render(ws, null)
      }
      case "move_pick":
        return this.editPick(ws, cmd.id, { time: cmd.time, ...MANUAL })
      case "set_polarity":
        return this.editPick(ws, cmd.id, {
          polarity: cmd.polarity.toLowerCase(),
        })
      case "set_weight":
        return this.editPick(ws, cmd.id, { weight: cmd.weight })
      case "set_uncertainty":
        return this.editPick(ws, cmd.id, { uncertainty: cmd.uncertainty })
      case "set_phase": {
        const pick = findPick(ws, cmd.id)
        if (!pick) {
          return this.render(ws, noSuchPick())
        }
        if (pick.event_id !== null) {
          release(ws, pick.event_id, stationKey(pick.nslc), cmd.phase, pick.id)
        }
        setPick(ws, pick.id, { phase: cmd.phase })
        this.touch(pick.event_id)
        return this.render(ws, null)
      }
      case "delete_pick": {
        const pick = findPick(ws, cmd.id)
        if (!pick) {
          return this.render(ws, noSuchPick())
        }
        ws.picks = ws.picks.filter((item) => item.id !== pick.id)
        this.touch(pick.event_id)
        return this.render(ws, null)
      }
      case "associate_pick": {
        const pick = findPick(ws, cmd.id)
        if (!pick) {
          return this.render(ws, noSuchPick())
        }
        if (pick.event_id !== ws.currentId) {
          release(ws, ws.currentId, stationKey(pick.nslc), pick.phase, pick.id)
          setPick(ws, pick.id, { event_id: ws.currentId })
          this.touch(pick.event_id)
          this.touch(ws.currentId)
        }
        return this.render(ws, null)
      }
      case "unassociate_pick": {
        const pick = findPick(ws, cmd.id)
        if (!pick) {
          return this.render(ws, noSuchPick())
        }
        setPick(ws, pick.id, { event_id: null })
        this.touch(pick.event_id)
        return this.render(ws, null)
      }
      case "new_event":
        this.addEmptyEvent(ws)
        return this.render(ws, null, freshPrerequisites())
      case "select_event":
        if (!ws.events.some((item) => item.id === cmd.id)) {
          return this.render(ws, noSuchEvent(cmd.id))
        }
        ws.currentId = cmd.id
        return this.render(ws, null)
      case "remove_event":
        return this.removeEvent(ws, cmd.id, cmd.keep_picks)
      case "clear_workspace":
        ws.picks = []
        ws.events = []
        this.details.clear()
        this.addEmptyEvent(ws)
        return this.render(ws, null, freshPrerequisites())
      case "save_event": {
        const current = this.detailOf(ws.currentId)
        const path =
          current.path ??
          savedFileName({
            origin: current.origin,
            picks: currentPicks(ws),
            reference: current.reference,
          })
        this.details.set(ws.currentId, {
          ...current,
          dirty: false,
          path,
          edited: true,
        })
        const view = this.render(
          ws,
          message("event.saved", {
            name: path,
            path: `${this.savedDir}/${path}`,
          })
        )
        this.saved.set(path, { ...view, message: null })
        // Like the engine: an event opened from the monitor writes its
        // automatic id; a reopened file keeps what it said.
        if (current.auto_id) {
          this.savedSources.set(path, { kind: "auto", id: current.auto_id })
        } else if (current.path === null) {
          this.savedSources.delete(path)
        }
        return view
      }
      case "save_events": {
        const current = ws.currentId
        let said: MessageView | null = null
        for (const id of cmd.ids) {
          if (ws.events.some((event) => event.id === id)) {
            ws.currentId = id
            said = this.apply(ws, { type: "save_event" }).message
          }
        }
        ws.currentId = current
        return this.render(ws, said, {
          saves: ws.base.saves + 1,
          save_failure: null,
        })
      }
      case "open_event":
        return this.openEvent(ws, cmd.path)
      case "export_event": {
        const current = this.detailOf(ws.currentId)
        const path =
          current.path ??
          savedFileName({
            origin: current.origin,
            picks: currentPicks(ws),
            reference: current.reference,
          })
        const stem = path.replace(/\.json$/, "")
        const ext = { hypo71: "hypo71", quakeml: "xml", json: "json" }[
          cmd.format
        ]
        return this.render(
          ws,
          message("event.exported", {
            format: cmd.format,
            path: `${this.savedDir}/${stem}.${ext}`,
          })
        )
      }
      default:
        return this.render(ws, null)
    }
  }

  /** Edits one pick by id; its event (if any) becomes dirty and edited. */
  private editPick(
    ws: Workspace,
    id: string,
    patch: Partial<PickItem>
  ): EventView {
    const pick = findPick(ws, id)
    if (!pick) {
      return this.render(ws, noSuchPick())
    }
    setPick(ws, id, patch)
    this.touch(pick.event_id)
    return this.render(ws, null)
  }

  /**
   * Drops an event: its picks become unassociated or are deleted. A removed
   * current event hands over to the next higher number, else the highest
   * left, else a new empty event.
   */
  private removeEvent(
    ws: Workspace,
    id: string,
    keepPicks: boolean
  ): EventView {
    const target = ws.events.find((item) => item.id === id)
    if (!target) {
      return this.render(ws, noSuchEvent(id))
    }
    const wasLast = ws.events.length === 1
    ws.picks = keepPicks
      ? ws.picks.map((pick) =>
          pick.event_id === id ? { ...pick, event_id: null } : pick
        )
      : wasLast
        ? []
        : ws.picks.filter((pick) => pick.event_id !== id)
    ws.events = ws.events.filter((item) => item.id !== id)
    this.details.delete(id)
    if (id !== ws.currentId) {
      return this.render(ws, null)
    }
    const byNumber = [...ws.events].sort((a, b) => a.number - b.number)
    const next =
      byNumber.find((item) => item.number > target.number) ?? byNumber.at(-1)
    if (next) {
      ws.currentId = next.id
      return this.render(ws, null)
    }
    this.addEmptyEvent(ws)
    return this.render(ws, null, freshPrerequisites())
  }

  /**
   * Adds a saved event as the new current event (or selects it when an event
   * with that path is already there). Its picks get new ids; an identical
   * unassociated pick (same channel and phase, within 1 ms) is reused.
   */
  private openEvent(ws: Workspace, path: string): EventView {
    const opened = message("event.opened", { name: path })
    const present = ws.events.find((item) => item.path === path)
    if (present) {
      ws.currentId = present.id
      return this.render(ws, opened, cancelledJob(ws.base))
    }
    const stored = this.saved.get(path)
    if (!stored) {
      return this.render(
        ws,
        message("event.open_failed", { name: path, text: "no such file" })
      )
    }
    this.dropBlankCurrent(ws)
    const id = this.newId("e")
    const reused = new Set<string>()
    for (const pick of stored.picks ?? []) {
      const twin = ws.picks.find(
        (item) =>
          item.event_id === null &&
          !reused.has(item.id) &&
          item.nslc === pick.nslc &&
          item.phase === pick.phase &&
          Math.abs(item.time - pick.time) <= 0.001
      )
      if (twin) {
        reused.add(twin.id)
        setPick(ws, twin.id, { event_id: id })
      } else {
        ws.picks = [...ws.picks, { ...pick, id: this.newId("p"), event_id: id }]
      }
    }
    ws.events = [...ws.events, emptyEventItem(id, nextNumber(ws.events))]
    this.details.set(id, {
      origin: stored.origin ?? null,
      magnitudes: stored.magnitudes ?? [],
      reference: stored.reference ?? null,
      path,
      auto_id: null,
      dirty: false,
      scope: stored.scope ?? null,
      origin_stale: stored.origin_stale ?? false,
      magnitudes_stale: stored.magnitudes_stale ?? false,
      edited: true,
    })
    ws.currentId = id
    return this.render(ws, opened, cancelledJob(ws.base))
  }

  /**
   * Like the engine, adding an event drops the current one when it is
   * completely blank (no picks, no origin, no reference), so the list does
   * not fill with empty events.
   */
  private dropBlankCurrent(ws: Workspace): void {
    const id = ws.currentId
    const detail = this.details.get(id) ?? emptyDetail()
    const blank =
      ws.events.some((item) => item.id === id) &&
      !ws.picks.some((pick) => pick.event_id === id) &&
      detail.origin === null &&
      detail.reference === null
    if (blank) {
      ws.events = ws.events.filter((item) => item.id !== id)
      this.details.delete(id)
    }
  }

  /**
   * Adds an empty event (not dirty, not edited) and makes it current, in
   * place of a blank current event.
   */
  private addEmptyEvent(ws: Workspace): void {
    this.dropBlankCurrent(ws)
    const id = this.newId("e")
    ws.events = [...ws.events, emptyEventItem(id, nextNumber(ws.events))]
    this.details.set(id, emptyDetail())
    ws.currentId = id
  }

  /**
   * Marks an event dirty and edited; its origin and magnitudes, when it has
   * them, become stale.
   */
  private touch(eventId: string | null): void {
    if (eventId === null) {
      return
    }
    const detail = this.detailOf(eventId)
    this.details.set(eventId, {
      ...detail,
      dirty: true,
      edited: true,
      origin_stale: detail.origin_stale || detail.origin !== null,
      magnitudes_stale: detail.magnitudes_stale || detail.magnitudes.length > 0,
    })
  }

  private detailOf(eventId: string): EventDetail {
    return this.details.get(eventId) ?? emptyDetail()
  }

  /** A fresh `p<N>` / `e<N>` id that was never seen in this workspace. */
  private newId(prefix: "p" | "e"): string {
    for (;;) {
      this.counters[prefix] += 1
      const id = `${prefix}${this.counters[prefix]}`
      if (!this.seenIds.has(id)) {
        this.seenIds.add(id)
        return id
      }
    }
  }

  /**
   * The workspace as the last pushed view describes it (an empty event when
   * nothing was pushed yet), filled in where an older sender left fields out:
   * missing arrays are empty, a pick without id gets `nslc|phase|time`, a pick
   * without `event_id` belongs to the current event (`picks`) or to none
   * (`other_picks`), and a view without `events` gets one summarised from it.
   */
  private load(): Workspace {
    const raw: Partial<EventView> = this.currentEvent() ?? emptyEventView()
    const currentId = currentIdOf(raw)
    const given = [
      ...(raw.picks ?? []).map((pick) => ({ pick, owner: currentId })),
      ...(raw.other_picks ?? []).map((pick) => ({ pick, owner: null })),
    ]
    for (const { pick } of given) {
      if (typeof pick.id === "string") {
        this.seenIds.add(pick.id)
      }
    }
    const used = new Set<string>()
    const picks = given.map(({ pick, owner }): PickItem => {
      let id =
        typeof pick.id === "string"
          ? pick.id
          : `${pick.nslc}|${pick.phase}|${pick.time}`
      if (used.has(id)) {
        id = this.newId("p")
      }
      used.add(id)
      this.seenIds.add(id)
      return {
        ...pick,
        id,
        event_id: pick.event_id === undefined ? owner : pick.event_id,
      }
    })
    const base = withCurrentEvent({
      ...emptyEventView(),
      ...raw,
      revision: raw.revision ?? 0,
      dirty: raw.dirty ?? false,
      path: raw.path ?? null,
      auto_id: raw.auto_id ?? null,
      scope: raw.scope ?? null,
      reference: raw.reference ?? null,
      origin_stale: raw.origin_stale ?? false,
      magnitudes_stale: raw.magnitudes_stale ?? false,
      origin: raw.origin ?? null,
      magnitudes: raw.magnitudes ?? [],
      picks: picks.filter((pick) => pick.event_id === currentId),
      other_picks: picks.filter((pick) => pick.event_id !== currentId),
      events: Array.isArray(raw.events) ? raw.events : [],
      current_id: currentId,
      unassociated: picks.filter((pick) => pick.event_id === null).length,
    })
    for (const item of base.events) {
      this.seenIds.add(item.id)
      this.details.set(
        item.id,
        item.id === currentId
          ? viewDetail(base, item)
          : mergedDetail(this.details.get(item.id), item)
      )
    }
    return { base, picks, events: [...base.events], currentId }
  }

  /**
   * The full view of the workspace: the current event's fields from its
   * detail, `picks` / `other_picks` split by `current_id`, the event list
   * recounted and in number order. `patch` overrides workspace-wide fields.
   */
  private render(
    ws: Workspace,
    note: MessageView | null,
    patch: Partial<EventView> = {}
  ): EventView {
    const current = this.detailOf(ws.currentId)
    const picks = ws.picks.filter((pick) => pick.event_id === ws.currentId)
    const others = ws.picks.filter((pick) => pick.event_id !== ws.currentId)
    const events = ws.events.map((item) =>
      item.id === ws.currentId
        ? { ...item, edited: current.edited }
        : refreshedItem(
            item,
            this.details.get(item.id),
            others.filter((pick) => pick.event_id === item.id)
          )
    )
    const view = withCurrentEvent({
      ...ws.base,
      ...patch,
      revision: ws.base.revision + 1,
      message: note,
      dirty: current.dirty,
      path: current.path,
      auto_id: current.auto_id,
      scope: current.scope,
      reference: current.reference,
      origin_stale: current.origin_stale,
      magnitudes_stale: current.magnitudes_stale,
      origin: current.origin,
      magnitudes: current.magnitudes,
      picks,
      other_picks: others,
      events,
      current_id: ws.currentId,
      unassociated: ws.picks.filter((pick) => pick.event_id === null).length,
    })
    return {
      ...view,
      events: [...view.events].sort((a, b) => a.number - b.number),
    }
  }

  private currentEvent(): EventView | null {
    for (let i = this.notices.length - 1; i >= 0; i -= 1) {
      const notice = this.notices[i]
      if (notice?.type === "event") {
        return notice.event
      }
    }
    return null
  }

  /** Keeps the event-level fields of a pushed view's current event. */
  private remember(view: EventView): void {
    const raw = view as Partial<EventView>
    const id = currentIdOf(raw)
    const listed = Array.isArray(raw.events) ? raw.events : []
    for (const item of listed) {
      this.seenIds.add(item.id)
    }
    for (const pick of [...(raw.picks ?? []), ...(raw.other_picks ?? [])]) {
      if (typeof pick.id === "string") {
        this.seenIds.add(pick.id)
      }
    }
    this.details.set(
      id,
      viewDetail(
        raw,
        listed.find((item) => item.id === id)
      )
    )
  }

  private pushEventView(event: EventView): void {
    this.pushEvent({ type: "event", event })
  }

  private pushSavedEvents(): void {
    const items = [...this.saved.entries()].map(([path, event]) =>
      savedItem(path, event, this.savedSources.get(path) ?? null)
    )
    items.sort((a, b) => (b.time ?? -Infinity) - (a.time ?? -Infinity))
    this.pushEvent({ type: "saved_events", dir: this.savedDir, items })
  }

  subscribeEvents(handler: (event: EngineNotice) => void): Promise<void> {
    this.eventHandlers.push(handler)
    for (const event of this.notices) {
      handler(event)
    }
    return Promise.resolve()
  }

  pushFrame(bytes: ArrayBuffer): void {
    this.lastFrame = bytes
    for (const handler of this.frameHandlers) {
      handler(bytes)
    }
  }

  pushEvent(event: EngineNotice): void {
    if (event.type === "event") {
      this.remember(event.event)
    }
    if (event.type === "tsunami") {
      // As the shell does: a page that subscribes gets the latest only.
      const last = this.notices.findIndex(({ type }) => type === event.type)
      if (last >= 0) {
        this.notices.splice(last, 1)
      }
    }
    this.notices.push(event)
    for (const handler of this.eventHandlers) {
      handler(event)
    }
  }
}

/** A new, empty event as the engine reports it. `extra` overrides fields. */
export function emptyEventView(extra: Partial<EventView> = {}): EventView {
  return {
    revision: 0,
    dirty: false,
    path: null,
    auto_id: null,
    scope: null,
    reference: null,
    origin_stale: false,
    magnitudes_stale: false,
    picks: [],
    other_picks: [],
    events: [emptyEventItem("e1", 1)],
    current_id: "e1",
    unassociated: 0,
    origin: null,
    magnitudes: [],
    prerequisites: {
      locate: { key: "event.need_picks", args: {} },
      autopick: null,
      magnitudes: { key: "event.locate_first", args: {} },
    },
    global_stations: {
      block: { key: "event.locate_first", args: {} },
      suggested: false,
    },
    pending: null,
    progress: null,
    measuring: null,
    message: null,
    rejected: null,
    associated: null,
    tables: { requested: 0, ready: 0, pending: 0, building: 0, failed: 0 },
    fallback_1d: false,
    saves: 0,
    save_failure: null,
    ...extra,
  }
}

/**
 * The `events[]` entry of the view's current event, summarised from the
 * view's own fields the way the engine does: origin time else first pick,
 * the headline magnitude (`preferredMagnitude`: the row marked `preferred`,
 * else the first with a value), picks and stations counted.
 * `extra` overrides fields (`number` keeps the existing entry's by default).
 */
export function currentEventItem(
  view: EventView,
  extra: Partial<WorkspaceEvent> = {}
): WorkspaceEvent {
  const id = view.current_id
  const known = (view.events ?? []).find((item) => item.id === id)
  const origin = view.origin
  const chosen = preferredMagnitude(view.magnitudes ?? [])
  const located = origin?.lat != null && origin.lon != null
  return {
    id,
    number: known?.number ?? 1,
    time: eventTime(view),
    lat: located ? origin.lat : null,
    lon: located ? origin.lon : null,
    depth_km: located ? origin.depth_km : null,
    depth_fixed: located ? origin.depth_fixed : false,
    depth_source: located ? origin.depth_source : "free",
    magnitude: chosen
      ? {
          value: chosen.value,
          type: chosen.mag_type,
          lower_bound: chosen.lower_bound === true,
          ...(chosen.warnings?.length ? { warnings: chosen.warnings } : {}),
        }
      : null,
    quality: located && origin.quality !== "" ? origin.quality : null,
    n_picks: view.picks.length,
    n_stations: new Set(view.picks.map((pick) => stationKey(pick.nslc))).size,
    located,
    origin_stale: view.origin_stale,
    dirty: view.dirty,
    // `!= null`: a view from an older sender may leave these fields out.
    edited:
      known?.edited === true ||
      view.dirty ||
      view.path != null ||
      view.reference != null ||
      view.auto_id != null,
    reference: view.reference?.catalog_id ?? null,
    auto_id: view.auto_id ?? null,
    path: view.path ?? null,
    ...extra,
  }
}

/**
 * The view with its `events[]` entry for the current event brought up to
 * date (added when missing), so the event list matches the view's own
 * picks, origin and flags. Other entries are kept as they are.
 */
export function withCurrentEvent(view: EventView): EventView {
  const events = view.events ?? []
  const index = events.findIndex((item) => item.id === view.current_id)
  const number =
    index >= 0
      ? (events[index]?.number ?? 1)
      : events.reduce((top, item) => Math.max(top, item.number), 0) + 1
  const item = currentEventItem(view, { number })
  const next =
    index >= 0
      ? events.map((entry, at) => (at === index ? item : entry))
      : [...events, item]
  return { ...view, events: next }
}

/** The view fields that belong to one event, kept for non-current events. */
interface EventDetail {
  origin: EventView["origin"]
  magnitudes: EventView["magnitudes"]
  reference: EventView["reference"]
  path: string | null
  auto_id: string | null
  dirty: boolean
  scope: EventView["scope"]
  origin_stale: boolean
  magnitudes_stale: boolean
  edited: boolean
}

/** The mock's working copy of the workspace while one command runs. */
interface Workspace {
  /** The previous view, filled in: workspace-wide fields come from it. */
  base: EventView
  /** Every pick: the current event's, other events' and unassociated ones. */
  picks: PickItem[]
  /** Every event's summary; the current one is refreshed when rendered. */
  events: WorkspaceEvent[]
  currentId: string
}

/** What moving or placing a pick makes of it. */
const MANUAL = {
  source: "Manual",
  method: "manual",
  probability: null,
} satisfies Partial<PickItem>

/** The current event's id; the first listed event, else `current`, when unset. */
function currentIdOf(view: Partial<EventView>): string {
  if (typeof view.current_id === "string") {
    return view.current_id
  }
  const listed = Array.isArray(view.events) ? view.events : []
  return listed[0]?.id ?? "current"
}

function findPick(ws: Workspace, id: string): PickItem | null {
  return ws.picks.find((pick) => pick.id === id) ?? null
}

function setPick(ws: Workspace, id: string, patch: Partial<PickItem>): void {
  ws.picks = ws.picks.map((pick) =>
    pick.id === id ? { ...pick, ...patch } : pick
  )
}

/**
 * Makes the event's pick of `phase` at `station` unassociated (one P and one
 * S per station per event), except the pick `keep`.
 */
function release(
  ws: Workspace,
  eventId: string,
  station: string,
  phase: string,
  keep: string
): void {
  ws.picks = ws.picks.map((pick) =>
    pick.id !== keep &&
    pick.event_id === eventId &&
    pick.phase === phase &&
    stationKey(pick.nslc) === station
      ? { ...pick, event_id: null }
      : pick
  )
}

function currentPicks(ws: Workspace): PickItem[] {
  return ws.picks.filter((pick) => pick.event_id === ws.currentId)
}

/** The engine's answer to an id it does not know. */
function noSuchPick(): MessageView {
  return message("event.no_such_pick", {})
}

function noSuchEvent(id: string): MessageView {
  return message("event.no_such_event", { id })
}

/** Commands the engine refuses while a job runs (`pending` set). */
const LOCKED_WHILE_PENDING = new Set<EventCommand["type"]>([
  "select_event",
  "remove_event",
  "place_pick",
  "move_pick",
  "set_phase",
  "set_uncertainty",
  "set_polarity",
  "set_weight",
  "delete_pick",
  "associate_pick",
  "unassociate_pick",
])

/**
 * A new empty current event: its prerequisites, and no job. Adding or
 * clearing events cancels a running job, as the engine does.
 */
function freshPrerequisites(): Partial<EventView> {
  return {
    pending: null,
    progress: null,
    measuring: null,
    prerequisites: emptyEventView().prerequisites,
    global_stations: emptyEventView().global_stations,
  }
}

/** Opening an event cancels a running job; otherwise the view's fields stay. */
function cancelledJob(base: EventView): Partial<EventView> {
  return base.pending == null ? {} : freshPrerequisites()
}

function nextNumber(events: WorkspaceEvent[]): number {
  return events.reduce((top, item) => Math.max(top, item.number), 0) + 1
}

/** The `events[]` entry of a new, empty event. */
export function emptyEventItem(id: string, number: number): WorkspaceEvent {
  return {
    id,
    number,
    time: null,
    lat: null,
    lon: null,
    depth_km: null,
    depth_fixed: false,
    depth_source: "free",
    magnitude: null,
    quality: null,
    n_picks: 0,
    n_stations: 0,
    located: false,
    origin_stale: false,
    dirty: false,
    edited: false,
    reference: null,
    auto_id: null,
    path: null,
  }
}

function emptyDetail(): EventDetail {
  return {
    origin: null,
    magnitudes: [],
    reference: null,
    path: null,
    auto_id: null,
    dirty: false,
    scope: null,
    origin_stale: false,
    magnitudes_stale: false,
    edited: false,
  }
}

/** The current event's detail from a view (`item` = its `events[]` entry). */
function viewDetail(
  view: Partial<EventView>,
  item: WorkspaceEvent | undefined
): EventDetail {
  const path = view.path ?? null
  const reference = view.reference ?? null
  const auto_id = view.auto_id ?? null
  const dirty = view.dirty ?? false
  return {
    origin: view.origin ?? null,
    magnitudes: view.magnitudes ?? [],
    reference,
    path,
    auto_id,
    dirty,
    scope: view.scope ?? null,
    origin_stale: view.origin_stale ?? false,
    magnitudes_stale: view.magnitudes_stale ?? false,
    edited:
      item?.edited === true ||
      dirty ||
      path !== null ||
      reference !== null ||
      auto_id !== null,
  }
}

/**
 * A minimal detail for an event known only from its `events[]` summary: an
 * origin from time/lat/lon/depth/quality when located, one magnitude.
 */
function summaryDetail(item: WorkspaceEvent): EventDetail {
  return {
    origin: item.located
      ? {
          time: item.time,
          lat: item.lat,
          lon: item.lon,
          depth_km: item.depth_km,
          depth_fixed: item.depth_fixed,
          depth_source: item.depth_source,
          rms: null,
          erh_km: null,
          erz_km: null,
          gap_deg: null,
          dmin_km: null,
          quality: item.quality ?? "",
          quality_fit: "",
          quality_geometry: "",
          n_stations: item.n_stations,
          n_p: 0,
          n_s: 0,
          velocity_model: "",
          unreliable: false,
          arrivals: [],
        }
      : null,
    magnitudes: item.magnitude
      ? [
          {
            mag_type: item.magnitude.type,
            value: item.magnitude.value,
            uncertainty: null,
            n_used: 0,
            lower_bound: item.magnitude.lower_bound === true,
            ...(item.magnitude.warnings?.length
              ? { warnings: item.magnitude.warnings }
              : {}),
            preferred: true,
          },
        ]
      : [],
    // The summary has only the catalogue id: the rest is filled from it so
    // the event keeps its 目錄 mark once selected.
    reference:
      item.reference != null
        ? {
            catalog_id: item.reference,
            time: item.time ?? 0,
            lat: item.lat ?? 0,
            lon: item.lon ?? 0,
            depth_km: item.depth_km,
            magnitude: item.magnitude?.value ?? null,
            mag_type: item.magnitude?.type ?? null,
            place: "",
          }
        : null,
    path: item.path ?? null,
    auto_id: item.auto_id ?? null,
    dirty: item.dirty ?? false,
    scope: null,
    origin_stale: item.origin_stale ?? false,
    magnitudes_stale: false,
    edited: item.edited ?? false,
  }
}

/**
 * A non-current event's detail: the kept one where it still agrees with the
 * summary the view lists (located, has a magnitude, reference), the summary's
 * flags always.
 */
function mergedDetail(
  known: EventDetail | undefined,
  item: WorkspaceEvent
): EventDetail {
  const derived = summaryDetail(item)
  if (!known) {
    return derived
  }
  const located = known.origin?.lat != null && known.origin.lon != null
  const measured = known.magnitudes.some((mag) => mag.value != null)
  return {
    ...known,
    origin: located === item.located ? known.origin : derived.origin,
    magnitudes:
      measured === (item.magnitude != null)
        ? known.magnitudes
        : derived.magnitudes,
    reference:
      (known.reference?.catalog_id ?? null) === (item.reference ?? null)
        ? known.reference
        : derived.reference,
    path: derived.path,
    auto_id: derived.auto_id,
    dirty: derived.dirty,
    origin_stale: derived.origin_stale,
    edited: derived.edited,
  }
}

/** A non-current event's summary with its picks recounted and its flags. */
function refreshedItem(
  item: WorkspaceEvent,
  detail: EventDetail | undefined,
  picks: PickItem[]
): WorkspaceEvent {
  const times = picks.map((pick) => pick.time)
  return {
    ...item,
    time: item.located || times.length === 0 ? item.time : Math.min(...times),
    n_picks: picks.length,
    n_stations: new Set(picks.map((pick) => stationKey(pick.nslc))).size,
    ...(detail
      ? {
          dirty: detail.dirty,
          edited: detail.edited,
          origin_stale: detail.origin_stale,
        }
      : {}),
  }
}

function message(key: string, args: Record<string, string>): MessageView {
  return { key, args }
}

/** The origin time, else the first pick time, else null. */
function eventTime(event: Pick<EventView, "origin" | "picks">): number | null {
  if (event.origin?.time != null) {
    return event.origin.time
  }
  const times = event.picks.map((pick) => pick.time)
  return times.length > 0 ? Math.min(...times) : null
}

/** `YYYYMMDDTHHMMSSZ` in UTC, from epoch seconds (no wall clock involved). */
function utcStamp(epoch: number): string {
  const secs = Math.floor(epoch)
  const days = Math.floor(secs / 86_400)
  const rem = secs - days * 86_400
  const { y: year, m: month, d: day } = civilFromDays(days)
  const two = (value: number) => String(value).padStart(2, "0")
  return (
    `${String(year).padStart(4, "0")}${two(month)}${two(day)}T` +
    `${two(Math.floor(rem / 3600))}${two(Math.floor((rem % 3600) / 60))}${two(rem % 60)}Z`
  )
}

/** `YYYYMMDDTHHMMSSZ_<id>.json`, like the engine; `id` is the catalogue id or `event`. */
function savedFileName(
  event: Pick<EventView, "origin" | "picks" | "reference">
): string {
  const stamp = utcStamp(eventTime(event) ?? 0)
  const id = (event.reference?.catalog_id ?? "event").replace(
    /[^A-Za-z0-9_-]/g,
    "_"
  )
  return `${stamp}_${id}.json`
}

function savedItem(
  path: string,
  event: EventView,
  source: SavedSource | null
): SavedEvent {
  const ml = event.magnitudes.find(
    (m) => m.mag_type === "ML" && m.value != null
  )
  const any = ml ?? event.magnitudes.find((m) => m.value != null)
  const located = event.origin?.lat != null && event.origin.lon != null
  return {
    path,
    name: event.reference?.place || path.replace(/\.json$/, ""),
    time: eventTime(event),
    magnitude: any?.value ?? null,
    mag_type: any?.mag_type ?? null,
    n_picks: event.picks.length,
    located: event.origin != null,
    lat: located ? (event.origin?.lat ?? null) : null,
    lon: located ? (event.origin?.lon ?? null) : null,
    source,
  }
}

/** The eight Taiwan vertical channels the first view asks for. */
export function taiwanBhzRows(): RowSpec[] {
  const stations = ["KMNB", "NACB", "SSLB", "TPUB", "TWGB", "YHNB", "YULB"]
  const rows = stations.map((sta) => ({
    nslc: { net: "TW", sta, loc: "", cha: "BHZ" },
    kind: "wave" as const,
  }))
  rows.push({
    nslc: { net: "IU", sta: "TATO", loc: "00", cha: "BHZ" },
    kind: "wave",
  })
  return rows
}
