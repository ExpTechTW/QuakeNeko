//! Every user-invocable action: menus, the command palette and keyboard shortcuts
//! all dispatch these.
//!
//! Each action has a stable id (used in the config's `[keybindings]` table), an
//! i18n key `action.<id>` for its label, a category, and default key chords.

use serde::{Deserialize, Serialize};

/// Action groups (for the palette and the keybindings editor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Category {
    /// Application-wide.
    General,
    /// Panels and layout.
    View,
    /// Data sources and streaming.
    Data,
    /// Wave-view navigation.
    Waveform,
    /// Phase picking.
    Picking,
    /// Event processing (location, magnitude, files).
    Event,
}

impl Category {
    /// All categories in display order.
    pub const ALL: [Category; 6] = [
        Category::General,
        Category::View,
        Category::Data,
        Category::Waveform,
        Category::Picking,
        Category::Event,
    ];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            Category::General => "category.general",
            Category::View => "category.view",
            Category::Data => "category.data",
            Category::Waveform => "category.waveform",
            Category::Picking => "category.picking",
            Category::Event => "category.event",
        }
    }
}

macro_rules! actions {
    ($( $variant:ident => $id:literal, $cat:ident, [$($chord:literal),*] );* $(;)?) => {
        /// A user-invocable action.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Action {
            $(
                #[doc = concat!("`", $id, "`")]
                $variant,
            )*
        }

        impl Action {
            /// Every action, in declaration order.
            pub const ALL: &'static [Action] = &[$(Action::$variant),*];

            /// Stable identifier used in config files.
            pub fn id(self) -> &'static str {
                match self { $(Action::$variant => $id,)* }
            }

            /// i18n key of the label (`action.<id>`).
            pub fn i18n_key(self) -> &'static str {
                match self { $(Action::$variant => concat!("action.", $id),)* }
            }

            /// The group the action belongs to.
            pub fn category(self) -> Category {
                match self { $(Action::$variant => Category::$cat,)* }
            }

            /// Default key chords (parsed by [`crate::keybindings::KeyChord::parse`]).
            pub fn default_chords(self) -> &'static [&'static str] {
                match self { $(Action::$variant => &[$($chord),*],)* }
            }
        }
    };
}

actions! {
    OpenPalette => "palette", General, ["Mod+K", "Mod+Shift+P"];
    OpenSettings => "settings", General, ["Mod+Comma"];
    ToggleTheme => "toggle_theme", General, ["Mod+Shift+D"];
    CycleLanguage => "cycle_language", General, [];
    About => "about", General, [];
    Quit => "quit", General, ["Mod+Q"];
    ShowSources => "show_sources", View, ["Mod+Num1"];
    ShowWaveView => "show_waves", View, ["Mod+Num2"];
    ShowHelicorder => "show_helicorder", View, ["Mod+Num3"];
    ShowMap => "show_map", View, ["Mod+Num4"];
    ShowEvent => "show_event", View, [];
    ShowCatalog => "show_catalog", View, ["Mod+Num5"];
    ShowLog => "show_log", View, ["Mod+Num6"];
    NewWaveView => "new_wave_view", View, ["Mod+N"];
    ToggleLayout => "toggle_layout", View, [];
    ResetLayout => "reset_layout", View, [];
    Connect => "connect", Data, ["Mod+Shift+C"];
    Disconnect => "disconnect", Data, ["Mod+Shift+X"];
    StreamSelected => "stream_selected", Data, ["Mod+Enter"];
    RefreshStations => "refresh_stations", Data, ["Mod+Shift+R"];
    FetchCatalog => "fetch_catalog", Data, ["Mod+Shift+E"];
    ZoomIn => "zoom_in", Waveform, ["Plus", "Equals"];
    ZoomOut => "zoom_out", Waveform, ["Minus"];
    PanLeft => "pan_left", Waveform, ["ArrowLeft"];
    PanRight => "pan_right", Waveform, ["ArrowRight"];
    FollowLive => "follow_live", Waveform, ["F"];
    ToggleFilter => "toggle_filter", Waveform, ["B"];
    ViewWave => "view_wave", Waveform, ["Comma", "W"];
    ViewSpectra => "view_spectra", Waveform, ["Period"];
    ViewSpectrogram => "view_spectrogram", Waveform, ["Slash", "G"];
    ViewParticle => "view_particle", Waveform, ["Semicolon", "O"];
    NextChannel => "next_channel", Waveform, ["ArrowDown"];
    PrevChannel => "prev_channel", Waveform, ["ArrowUp"];
    PickP => "pick_p", Picking, ["P"];
    PickS => "pick_s", Picking, ["S"];
    PolarityUp => "polarity_up", Picking, ["U"];
    PolarityDown => "polarity_down", Picking, ["D"];
    PolarityUnknown => "polarity_unknown", Picking, ["N"];
    Weight0 => "weight_0", Picking, ["Num0"];
    Weight1 => "weight_1", Picking, ["Num1"];
    Weight2 => "weight_2", Picking, ["Num2"];
    Weight3 => "weight_3", Picking, ["Num3"];
    Weight4 => "weight_4", Picking, ["Num4"];
    DeletePick => "delete_pick", Picking, ["Delete", "Backspace"];
    Undo => "undo", Picking, ["Mod+Z"];
    Redo => "redo", Picking, ["Mod+Shift+Z", "Mod+Y"];
    AutoPick => "autopick", Event, ["A"];
    AutoLocate => "auto_locate", Event, ["Shift+A"];
    Locate => "locate", Event, ["L"];
    Magnitude => "magnitude", Event, ["M"];
    TheoreticalArrivals => "theoretical", Event, ["T"];
    BuildTables => "build_tables", Event, [];
    ClearEvent => "clear_event", Event, ["Mod+Backspace"];
    SaveEvent => "save_event", Event, ["Mod+S"];
    LoadEvent => "load_event", Event, ["Mod+O"];
    ExportHypo71 => "export_hypo71", Event, ["Mod+E"];
    ExportCsv => "export_csv", Event, [];
    ExportQuakeMl => "export_quakeml", Event, [];
    ExportMseed => "export_mseed", Event, [];
}

impl Action {
    /// Looks an action up by its id.
    pub fn from_id(id: &str) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| a.id() == id)
    }

    /// Whether the action acts on the wave view under the cursor (so bare-key shortcuts only
    /// fire there and never while typing).
    pub fn is_wave_local(self) -> bool {
        matches!(self.category(), Category::Picking | Category::Waveform)
            && !matches!(self, Action::Undo | Action::Redo)
    }

    /// Whether the wave views' picking state machine (qn-waveview's `PickController`) handles
    /// this action's plain-key chords itself.
    pub fn is_widget_pick(self) -> bool {
        self.category() == Category::Picking && !matches!(self, Action::Undo | Action::Redo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_round_trip() {
        let mut seen = HashSet::new();
        for &a in Action::ALL {
            assert!(seen.insert(a.id()), "duplicate id {}", a.id());
            assert_eq!(Action::from_id(a.id()), Some(a));
            assert_eq!(a.i18n_key(), format!("action.{}", a.id()));
        }
        assert_eq!(Action::from_id("nope"), None);
    }

    #[test]
    fn every_action_and_category_has_a_label() {
        for &a in Action::ALL {
            assert!(
                crate::i18n::has_key(crate::i18n::Lang::En, a.i18n_key()),
                "{}",
                a.i18n_key()
            );
        }
        for c in Category::ALL {
            assert!(
                crate::i18n::has_key(crate::i18n::Lang::En, c.i18n_key()),
                "{}",
                c.i18n_key()
            );
        }
    }

    #[test]
    fn locality() {
        assert!(Action::PickP.is_wave_local());
        assert!(Action::ZoomIn.is_wave_local());
        assert!(!Action::Undo.is_wave_local());
        assert!(!Action::Locate.is_wave_local());
        assert!(Action::PolarityUnknown.is_widget_pick());
        assert!(!Action::Redo.is_widget_pick());
        assert!(!Action::ZoomIn.is_widget_pick());
        assert!(Action::ViewSpectrogram.is_wave_local());
        assert!(!Action::ViewSpectrogram.is_widget_pick());
        assert!(Action::PickS.is_widget_pick());
        assert_eq!(Action::ViewSpectra.default_chords(), &["Period"]);
        assert_eq!(Action::PickS.default_chords(), &["S"]);
        for chord in Action::ViewSpectra
            .default_chords()
            .iter()
            .chain(Action::ViewSpectrogram.default_chords())
            .chain(Action::ViewWave.default_chords())
            .chain(Action::ViewParticle.default_chords())
        {
            assert!(
                crate::keybindings::KeyChord::parse(chord).is_some(),
                "{chord}"
            );
        }
    }
}
