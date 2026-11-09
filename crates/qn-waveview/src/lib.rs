//! GPU waveform widgets for egui: wave stacks, helicorder, spectrogram.
//!
//! Built for real-time seismology: ~30 channels × 24 h × 100 Hz streaming at
//! 60 fps on HiDPI screens. Traces are decimated through an incremental
//! min/max [`pyramid`] and drawn by one instanced wgpu pipeline ([`gpu`]) as
//! anti-aliased segments in physical pixels.
//!
//! # Widgets
//!
//! * [`WaveStack`] — stacked channels on a shared time axis with zoom/pan,
//!   gain, follow-latest, selection, reordering, crosshair and a picking
//!   overlay ([`picking`]).
//! * [`Helicorder`] — drum plot of one stream.
//! * [`SpectrogramView`] — a precomputed dB grid as a GPU texture aligned to
//!   the time axis.
//!
//! Widgets keep only view state; every user action comes back as an event
//! (`WaveEvent`, `HeliEvent`, `SpectroEvent`, [`PickAction`]) for the app
//! to apply. Visuals come from one serialisable [`WaveStyle`].
//!
//! # Setup
//!
//! ```ignore
//! // Once, after creating the egui-wgpu renderer (same format and MSAA):
//! qn_waveview::gpu::install(&render_state, 1);
//! // or: qn_waveview::gpu::install_into(&device, &mut renderer, format, 1);
//!
//! // Every frame:
//! let chans = [WaveChannel::new(key, "TW.NACB..HHZ", &buffer).picks(&picks)];
//! let out = stack.show(ui, &chans, FrameInput { now: Some(now), linked_cursor: None });
//! for e in out.events { /* apply WaveEvent::Pick { action, .. } etc. */ }
//! ```
//!
//! Without [`gpu::install`] (or with a non-wgpu egui backend) set
//! `backend = RenderBackend::Cpu` on the widgets to draw with egui meshes.
//!
//! egui 0.37 ships no fonts by default: enable egui's `default_fonts`
//! feature or install fonts with `Proportional` and `Monospace` families.

pub mod colormap;
mod colormap_data;
pub mod geometry;
pub mod gpu;
pub mod helicorder;
pub mod overlay;
pub mod picking;
pub mod pyramid;
pub mod scale;
pub mod spectrogram;
pub mod style;
pub mod time_axis;
pub mod wavestack;

pub use colormap::ColorMap;
pub use gpu::{RenderBackend, install, install_into};
pub use helicorder::{HeliEvent, HeliMark, Helicorder, HelicorderResponse};
pub use overlay::TheoreticalArrival;
pub use picking::{PickAction, PickBindings, PickController, PickKey, PickTarget};
pub use pyramid::{Column, ColumnGrid, EnvelopeCache, MinMaxPyramid, PyramidView};
pub use scale::{AmplitudeScale, HeldRange};
pub use spectrogram::{
    FreqScale, SpectroEvent, SpectrogramGrid, SpectrogramResponse, SpectrogramView,
};
pub use style::{EnvelopeStyle, WaveStyle};
pub use time_axis::{DisplayTz, TickConfig, TimeLabelStyle, TimeTransform, TimeView, ViewLimits};
pub use wavestack::{
    ChannelBadges, ChannelKey, FrameInput, RowContent, RowNote, SpectroRow, WaveChannel, WaveEvent,
    WaveHover, WaveStack, WaveStackResponse, note_x_span, stable_dt,
};
