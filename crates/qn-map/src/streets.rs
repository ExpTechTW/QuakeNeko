//! The optional street map: DPIP's Taiwan OSM detail layer
//! (`lib/shared/map/map_gsi_overlay.dart`), an OpenMapTiles-schema vector source
//! clipped to Taiwan, with DPIP's layer groups, colours and widths.
//!
//! Each MapLibre style layer of DPIP's `gsiStyleLayers` is a [`DrawLayer`] (or a
//! [`SymbolRule`] for names). Every `match`/`step` branch of a layer's paint
//! becomes one row of the [`STYLES`] table; vertices carry the row index, and
//! the GPU reads colour and width from the table. A theme change rewrites the
//! table, a group toggle skips spans: neither cuts a tile again.

use rayon::prelude::*;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::mvt::{self, GeomType, Value};
use crate::tessellate::{self, Cap, FillVertex, Span, StyledLineVertex, StyledLines, on_tile_edge};

/// Tile URL template (DPIP `gsiOriginTileUrl`).
pub const URL: &str = "https://static.lb.exptech.dev/api/v1/map/gsi/{z}/{x}/{y}.pbf";
/// Highest zoom the source has tiles for (deeper zooms overscale z14).
pub const MAX_ZOOM: u8 = 14;
/// Where the source has tiles (west, south, east, north).
pub const BOUNDS: [f64; 4] = [114.28579, 10.32677, 122.3283, 26.43722];

/// DPIP's user-facing groups. Some own two style layers (fill + outline,
/// casing + body) behind one switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum StreetGroup {
    /// Land cover (wood, grass).
    Surface,
    /// Parks and reserves (off by default).
    Parks,
    /// Land use (residential, commercial, schools…).
    LandUse,
    /// Airport aprons and runways.
    AirportAreas,
    /// Water bodies (transparent: the basemap gives the sea colour).
    Water,
    /// Rivers and streams.
    Rivers,
    /// Administrative boundaries (off by default).
    Boundaries,
    /// Buildings (zoom ≥ 13).
    Buildings,
    /// Roads and railways, with casing.
    Roads,
    /// Road names (zoom ≥ 13).
    RoadNames,
    /// Water names.
    WaterNames,
    /// Mountain peaks with elevation.
    Peaks,
    /// Airport names.
    AirportNames,
    /// Place names.
    PlaceNames,
    /// Points of interest (zoom ≥ 14).
    Poi,
    /// House numbers (zoom ≥ 16).
    HouseNumbers,
}

/// DPIP's sections of the group sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreetSection {
    /// Surface, parks, land use, water, rivers, peaks.
    NaturalFeatures,
    /// Roads, airport areas, buildings, house numbers.
    RoadsAndBuildings,
    /// Boundaries and names.
    LabelsAndPlaces,
}

impl StreetSection {
    /// Every section, in sheet order.
    pub const ALL: [StreetSection; 3] = [
        StreetSection::NaturalFeatures,
        StreetSection::RoadsAndBuildings,
        StreetSection::LabelsAndPlaces,
    ];

    /// The groups of this section, in sheet order.
    pub fn groups(self) -> &'static [StreetGroup] {
        use StreetGroup::*;
        match self {
            StreetSection::NaturalFeatures => &[Surface, Parks, LandUse, Water, Rivers, Peaks],
            StreetSection::RoadsAndBuildings => &[Roads, AirportAreas, Buildings, HouseNumbers],
            StreetSection::LabelsAndPlaces => &[
                Boundaries,
                RoadNames,
                WaterNames,
                AirportNames,
                PlaceNames,
                Poi,
            ],
        }
    }
}

impl StreetGroup {
    /// Every group, in DPIP's enum order.
    pub const ALL: [StreetGroup; 16] = [
        StreetGroup::Surface,
        StreetGroup::Parks,
        StreetGroup::LandUse,
        StreetGroup::AirportAreas,
        StreetGroup::Water,
        StreetGroup::Rivers,
        StreetGroup::Boundaries,
        StreetGroup::Buildings,
        StreetGroup::Roads,
        StreetGroup::RoadNames,
        StreetGroup::WaterNames,
        StreetGroup::Peaks,
        StreetGroup::AirportNames,
        StreetGroup::PlaceNames,
        StreetGroup::Poi,
        StreetGroup::HouseNumbers,
    ];

    /// Groups that start hidden (DPIP `gsiDefaultDisabledGroups`).
    pub const DEFAULT_DISABLED: [StreetGroup; 2] = [StreetGroup::Parks, StreetGroup::Boundaries];

    /// The persisted name (DPIP's enum name).
    pub fn name(self) -> &'static str {
        match self {
            StreetGroup::Surface => "surface",
            StreetGroup::Parks => "parks",
            StreetGroup::LandUse => "landUse",
            StreetGroup::AirportAreas => "airportAreas",
            StreetGroup::Water => "water",
            StreetGroup::Rivers => "rivers",
            StreetGroup::Boundaries => "boundaries",
            StreetGroup::Buildings => "buildings",
            StreetGroup::Roads => "roads",
            StreetGroup::RoadNames => "roadNames",
            StreetGroup::WaterNames => "waterNames",
            StreetGroup::Peaks => "peaks",
            StreetGroup::AirportNames => "airportNames",
            StreetGroup::PlaceNames => "placeNames",
            StreetGroup::Poi => "poi",
            StreetGroup::HouseNumbers => "houseNumbers",
        }
    }

    /// The group with persisted name `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.name() == name)
    }

    /// The section the group is listed under.
    pub fn section(self) -> StreetSection {
        StreetSection::ALL
            .into_iter()
            .find(|s| s.groups().contains(&self))
            .unwrap_or(StreetSection::LabelsAndPlaces)
    }

    fn bit(self) -> u32 {
        1 << (self as u8)
    }
}

/// Which street groups are shown. Serialises as the list of enabled group names;
/// unknown names (a group renamed since) are dropped, not an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StreetGroups(u32);

impl Default for StreetGroups {
    /// Every group but [`StreetGroup::DEFAULT_DISABLED`].
    fn default() -> Self {
        let mut g = Self::all();
        for d in StreetGroup::DEFAULT_DISABLED {
            g.set(d, false);
        }
        g
    }
}

impl StreetGroups {
    /// Every group on.
    pub fn all() -> Self {
        Self(StreetGroup::ALL.iter().fold(0, |m, g| m | g.bit()))
    }

    /// No group on.
    pub fn none() -> Self {
        Self(0)
    }

    /// Whether `group` is on.
    pub fn contains(&self, group: StreetGroup) -> bool {
        self.0 & group.bit() != 0
    }

    /// Turns `group` on or off.
    pub fn set(&mut self, group: StreetGroup, on: bool) {
        if on {
            self.0 |= group.bit();
        } else {
            self.0 &= !group.bit();
        }
    }

    /// How many groups are on.
    pub fn count(&self) -> usize {
        self.0.count_ones() as usize
    }

    /// The enabled groups, in enum order.
    pub fn iter(&self) -> impl Iterator<Item = StreetGroup> + '_ {
        StreetGroup::ALL.into_iter().filter(|g| self.contains(*g))
    }
}

impl Serialize for StreetGroups {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter().map(StreetGroup::name))
    }
}

impl<'de> Deserialize<'de> for StreetGroups {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(d)?;
        let mut g = StreetGroups::none();
        for name in &names {
            if let Some(group) = StreetGroup::from_name(name) {
                g.set(group, true);
            }
        }
        Ok(g)
    }
}

/// One row of the style table: a paint for both themes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleDef {
    /// Colour on the dark theme, `#rrggbb`.
    pub dark: u32,
    /// Colour on the light theme.
    pub light: u32,
    /// Opacity (fill-opacity / line-opacity).
    pub opacity: f32,
    /// Line width (logical px) at zoom 8 and at zoom 16; linear between, clamped outside.
    pub width: (f32, f32),
    /// Dash on/off lengths in line widths; (0, 0) is solid.
    pub dash: (f32, f32),
}

const fn fill(dark: u32, light: u32, opacity: f32) -> StyleDef {
    StyleDef {
        dark,
        light,
        opacity,
        width: (0.0, 0.0),
        dash: (0.0, 0.0),
    }
}

const fn line(dark: u32, light: u32, w8: f32, w16: f32) -> StyleDef {
    StyleDef {
        dark,
        light,
        opacity: 1.0,
        width: (w8, w16),
        dash: (0.0, 0.0),
    }
}

const fn dashed(dark: u32, light: u32, w: f32, on: f32, off: f32) -> StyleDef {
    StyleDef {
        dark,
        light,
        opacity: 1.0,
        width: (w, w),
        dash: (on, off),
    }
}

// Rows of the style table. The order is free; the indices are what vertices store.
const S_LANDCOVER_WOOD: u16 = 0;
const S_LANDCOVER_GRASS: u16 = 1;
const S_LANDCOVER_OTHER: u16 = 2;
const S_PARK: u16 = 3;
const S_PARK_OUTLINE: u16 = 4;
const S_LANDUSE_RESIDENTIAL: u16 = 5;
const S_LANDUSE_COMMERCIAL: u16 = 6;
const S_LANDUSE_INDUSTRIAL: u16 = 7;
const S_LANDUSE_MILITARY: u16 = 8;
const S_LANDUSE_SCHOOL: u16 = 9;
const S_LANDUSE_CEMETERY: u16 = 10;
const S_LANDUSE_OTHER: u16 = 11;
const S_AEROWAY_FILL: u16 = 12;
const S_RUNWAY: u16 = 13;
const S_TAXIWAY: u16 = 14;
const S_RIVER: u16 = 15;
const S_STREAM: u16 = 16;
const S_WATERWAY_OTHER: u16 = 17;
const S_BOUNDARY_0: u16 = 18;
const S_BOUNDARY_3: u16 = 19;
const S_BOUNDARY_5: u16 = 20;
const S_BOUNDARY_8: u16 = 21;
const S_BUILDING: u16 = 22;
const S_BUILDING_OUTLINE: u16 = 23;
const S_CASE_MOTORWAY: u16 = 24;
const S_CASE_TRUNK: u16 = 25;
const S_CASE_PRIMARY: u16 = 26;
const S_CASE_SERVICE: u16 = 27;
const S_CASE_PATH: u16 = 28;
const S_CASE_OTHER: u16 = 29;
const S_ROAD_MOTORWAY: u16 = 30;
const S_ROAD_TRUNK: u16 = 31;
const S_ROAD_PRIMARY: u16 = 32;
const S_ROAD_SECONDARY: u16 = 33;
const S_ROAD_RAIL: u16 = 34;
const S_ROAD_SERVICE: u16 = 35;
const S_ROAD_PATH: u16 = 36;
const S_ROAD_OTHER: u16 = 37;

/// The style table: DPIP's `gsiStyleLayers` paint values, dark and light.
pub const STYLES: [StyleDef; 38] = [
    // gsi-landcover: match class wood / grass / else, fill-opacity 0.9.
    fill(0x1F3324, 0xCFE3CA, 0.9),
    fill(0x233A26, 0xDBE8C9, 0.9),
    fill(0x212C22, 0xE5E8DD, 0.9),
    // gsi-park, gsi-park-outline (dash 2 2).
    fill(0x274A2E, 0xCFE8D2, 0.55),
    dashed(0x3F7A4A, 0x79A983, 1.0, 2.0, 2.0),
    // gsi-landuse, fill-opacity 0.85. Military stays neutral: red means an alert.
    fill(0x242830, 0xE3E1DD, 0.85),
    fill(0x332226, 0xEADADC, 0.85),
    fill(0x2A2436, 0xDDD8E8, 0.85),
    fill(0x2F2B33, 0xD8D4DC, 0.85),
    fill(0x332F1F, 0xECE6CC, 0.85),
    fill(0x1F2C22, 0xD6E4D7, 0.85),
    fill(0x242830, 0xE3E1DD, 0.85),
    // gsi-aeroway-fill, gsi-aeroway-line (runway 8, else 3).
    fill(0x2E2C3D, 0xDEDCE8, 1.0),
    line(0x5B5578, 0x8F89A7, 8.0, 8.0),
    line(0x5B5578, 0x8F89A7, 3.0, 3.0),
    // gsi-waterway: river 2.5, stream 1.2, else 1.
    line(0x2F6089, 0x5F96C4, 2.5, 2.5),
    line(0x2F6089, 0x5F96C4, 1.2, 1.2),
    line(0x2F6089, 0x5F96C4, 1.0, 1.0),
    // gsi-boundary: step admin_level (colour at 3, 5, 8; width at 5, 8), dash 3 2.
    dashed(0xC77BC0, 0x8E4E8B, 2.4, 3.0, 2.0),
    dashed(0xB579AE, 0x885C84, 2.4, 3.0, 2.0),
    dashed(0x8A6A8B, 0x776174, 1.4, 3.0, 2.0),
    dashed(0x5F5063, 0x6C626D, 0.8, 3.0, 2.0),
    // gsi-building: fill and its 1 px fill-outline.
    fill(0x3A3A3F, 0xD3D0CC, 1.0),
    line(0x55555C, 0xAAA59F, 1.0, 1.0),
    // gsi-transportation-case: width interpolate z8 → z16 by class.
    line(0x0C0E14, 0xFFFFFF, 1.2, 14.0),
    line(0x0C0E14, 0xFFFFFF, 1.0, 11.0),
    line(0x0C0E14, 0xFFFFFF, 0.8, 9.0),
    line(0x0C0E14, 0xFFFFFF, 0.4, 3.0),
    line(0x0C0E14, 0xFFFFFF, 0.4, 2.0),
    line(0x0C0E14, 0xFFFFFF, 0.4, 6.0),
    // gsi-transportation: colour by class, width interpolate z8 → z16.
    line(0xE8A33D, 0xD4851F, 1.0, 11.0),
    line(0xD99A4E, 0xC7822D, 0.8, 8.0),
    line(0xC99A5F, 0xB88942, 0.6, 6.5),
    line(0x8F7A4F, 0x9A8157, 0.3, 4.0),
    line(0x7A7A82, 0x77777D, 0.3, 4.0),
    line(0x3D3D44, 0xC7C4BE, 0.3, 1.5),
    line(0x5F5540, 0xA89467, 0.3, 1.0),
    line(0x4A4A52, 0xB7B3AD, 0.3, 4.0),
];

/// Whether a draw layer is a fill or a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    /// Triangles.
    Fill,
    /// Stroked lines.
    Line,
}

/// Where a layer sits in DPIP's stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    /// Just over the land fills, under the relief.
    Ground,
    /// Under the basemap's borders, over the relief.
    Upper,
}

/// One drawable style layer of the street map, in draw order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawLayer {
    /// `gsi-landcover`.
    Landcover,
    /// `gsi-park`.
    Park,
    /// `gsi-landuse`.
    Landuse,
    /// `gsi-aeroway-fill`.
    AerowayFill,
    /// `gsi-building` (fill).
    Building,
    /// `gsi-building` (fill-outline).
    BuildingOutline,
    /// `gsi-park-outline`.
    ParkOutline,
    /// `gsi-aeroway-line`.
    AerowayLine,
    /// `gsi-waterway`.
    Waterway,
    /// `gsi-boundary`.
    Boundary,
    /// `gsi-transportation-case`.
    RoadCase,
    /// `gsi-transportation`.
    Road,
}

impl DrawLayer {
    /// Every layer in draw order (ground band first).
    pub const ALL: [DrawLayer; 12] = [
        DrawLayer::Landcover,
        DrawLayer::Park,
        DrawLayer::Landuse,
        DrawLayer::AerowayFill,
        DrawLayer::Building,
        DrawLayer::BuildingOutline,
        DrawLayer::ParkOutline,
        DrawLayer::AerowayLine,
        DrawLayer::Waterway,
        DrawLayer::Boundary,
        DrawLayer::RoadCase,
        DrawLayer::Road,
    ];

    /// The group whose switch shows it.
    pub fn group(self) -> StreetGroup {
        match self {
            DrawLayer::Landcover => StreetGroup::Surface,
            DrawLayer::Park | DrawLayer::ParkOutline => StreetGroup::Parks,
            DrawLayer::Landuse => StreetGroup::LandUse,
            DrawLayer::AerowayFill | DrawLayer::AerowayLine => StreetGroup::AirportAreas,
            DrawLayer::Building | DrawLayer::BuildingOutline => StreetGroup::Buildings,
            DrawLayer::Waterway => StreetGroup::Rivers,
            DrawLayer::Boundary => StreetGroup::Boundaries,
            DrawLayer::RoadCase | DrawLayer::Road => StreetGroup::Roads,
        }
    }

    /// Fill or line.
    pub fn kind(self) -> LayerKind {
        match self {
            DrawLayer::Landcover
            | DrawLayer::Park
            | DrawLayer::Landuse
            | DrawLayer::AerowayFill
            | DrawLayer::Building => LayerKind::Fill,
            _ => LayerKind::Line,
        }
    }

    /// Ground (fills, with the building outline) or upper (lines).
    pub fn band(self) -> Band {
        match self {
            DrawLayer::Landcover
            | DrawLayer::Park
            | DrawLayer::Landuse
            | DrawLayer::AerowayFill
            | DrawLayer::Building
            | DrawLayer::BuildingOutline => Band::Ground,
            _ => Band::Upper,
        }
    }

    /// The display zoom below which the layer is not drawn.
    pub fn min_zoom(self) -> f64 {
        match self {
            DrawLayer::Building | DrawLayer::BuildingOutline => 13.0,
            _ => 0.0,
        }
    }

    /// The source layer it reads.
    pub fn source(self) -> &'static str {
        match self {
            DrawLayer::Landcover => "landcover",
            DrawLayer::Park | DrawLayer::ParkOutline => "park",
            DrawLayer::Landuse => "landuse",
            DrawLayer::AerowayFill | DrawLayer::AerowayLine => "aeroway",
            DrawLayer::Building | DrawLayer::BuildingOutline => "building",
            DrawLayer::Waterway => "waterway",
            DrawLayer::Boundary => "boundary",
            DrawLayer::RoadCase | DrawLayer::Road => "transportation",
        }
    }

    /// The style row for a feature, or `None` when the layer's filter rejects it.
    pub fn style(self, class: Option<&str>, admin_level: Option<f64>) -> Option<u16> {
        let class = class.unwrap_or("");
        Some(match self {
            DrawLayer::Landcover => match class {
                "wood" => S_LANDCOVER_WOOD,
                "grass" => S_LANDCOVER_GRASS,
                _ => S_LANDCOVER_OTHER,
            },
            DrawLayer::Park => S_PARK,
            DrawLayer::ParkOutline => S_PARK_OUTLINE,
            DrawLayer::Landuse => match class {
                "residential" => S_LANDUSE_RESIDENTIAL,
                "commercial" => S_LANDUSE_COMMERCIAL,
                "industrial" => S_LANDUSE_INDUSTRIAL,
                "military" => S_LANDUSE_MILITARY,
                "school" | "university" => S_LANDUSE_SCHOOL,
                "cemetery" => S_LANDUSE_CEMETERY,
                _ => S_LANDUSE_OTHER,
            },
            DrawLayer::AerowayFill => match class {
                "apron" | "aerodrome" | "heliport" => S_AEROWAY_FILL,
                _ => return None,
            },
            DrawLayer::AerowayLine => match class {
                "runway" => S_RUNWAY,
                "taxiway" => S_TAXIWAY,
                _ => return None,
            },
            DrawLayer::Waterway => match class {
                "river" => S_RIVER,
                "stream" => S_STREAM,
                _ => S_WATERWAY_OTHER,
            },
            DrawLayer::Boundary => {
                // `step`: a missing level takes the first output.
                let level = admin_level.unwrap_or(f64::NEG_INFINITY);
                if level >= 8.0 {
                    S_BOUNDARY_8
                } else if level >= 5.0 {
                    S_BOUNDARY_5
                } else if level >= 3.0 {
                    S_BOUNDARY_3
                } else {
                    S_BOUNDARY_0
                }
            }
            DrawLayer::Building => S_BUILDING,
            DrawLayer::BuildingOutline => S_BUILDING_OUTLINE,
            DrawLayer::RoadCase => match class {
                "ferry" => return None,
                "motorway" => S_CASE_MOTORWAY,
                "trunk" => S_CASE_TRUNK,
                "primary" => S_CASE_PRIMARY,
                "service" => S_CASE_SERVICE,
                "path" => S_CASE_PATH,
                _ => S_CASE_OTHER,
            },
            DrawLayer::Road => match class {
                "ferry" => return None,
                "motorway" => S_ROAD_MOTORWAY,
                "trunk" => S_ROAD_TRUNK,
                "primary" => S_ROAD_PRIMARY,
                "secondary" => S_ROAD_SECONDARY,
                "rail" => S_ROAD_RAIL,
                "service" => S_ROAD_SERVICE,
                "path" => S_ROAD_PATH,
                _ => S_ROAD_OTHER,
            },
        })
    }

    /// Roads end round in DPIP; the rest butt.
    fn cap(self) -> Cap {
        match self {
            DrawLayer::RoadCase | DrawLayer::Road => Cap::Square,
            _ => Cap::Butt,
        }
    }

    /// Index among layers of the same kind (span slot).
    pub(crate) fn slot(self) -> usize {
        DrawLayer::ALL
            .iter()
            .filter(|l| l.kind() == self.kind())
            .position(|l| *l == self)
            .unwrap_or(0)
    }
}

/// Number of fill draw layers.
pub const FILL_LAYERS: usize = 5;
/// Number of line draw layers.
pub const LINE_LAYERS: usize = 7;

/// A name rule: which source layer becomes text, and how it looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SymbolRule {
    /// `gsi-transportation-name` (along the road).
    RoadName,
    /// `gsi-water-name`.
    WaterName,
    /// `gsi-mountain-peak` (name, then elevation).
    Peak,
    /// `gsi-aerodrome-label`.
    AirportName,
    /// `gsi-place` (size by class).
    Place,
    /// `gsi-poi`.
    Poi,
    /// `gsi-housenumber`.
    HouseNumber,
}

/// How a name rule's text looks on one theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Text colour, `#rrggbb`.
    pub color: u32,
    /// Halo colour, `#rrggbb`.
    pub halo: u32,
    /// Halo width, logical px (0 = none).
    pub halo_width: f32,
    /// Hang below the point (`text-anchor: top`) instead of centring on it.
    pub anchor_top: bool,
    /// Vertical offset in ems.
    pub offset_em: f32,
}

impl SymbolRule {
    /// Every rule, in DPIP's order.
    pub const ALL: [SymbolRule; 7] = [
        SymbolRule::RoadName,
        SymbolRule::WaterName,
        SymbolRule::Peak,
        SymbolRule::AirportName,
        SymbolRule::Place,
        SymbolRule::Poi,
        SymbolRule::HouseNumber,
    ];

    /// The group whose switch shows it.
    pub fn group(self) -> StreetGroup {
        match self {
            SymbolRule::RoadName => StreetGroup::RoadNames,
            SymbolRule::WaterName => StreetGroup::WaterNames,
            SymbolRule::Peak => StreetGroup::Peaks,
            SymbolRule::AirportName => StreetGroup::AirportNames,
            SymbolRule::Place => StreetGroup::PlaceNames,
            SymbolRule::Poi => StreetGroup::Poi,
            SymbolRule::HouseNumber => StreetGroup::HouseNumbers,
        }
    }

    /// The source layer it reads.
    pub fn source(self) -> &'static str {
        match self {
            SymbolRule::RoadName => "transportation_name",
            SymbolRule::WaterName => "water_name",
            SymbolRule::Peak => "mountain_peak",
            SymbolRule::AirportName => "aerodrome_label",
            SymbolRule::Place => "place",
            SymbolRule::Poi => "poi",
            SymbolRule::HouseNumber => "housenumber",
        }
    }

    /// The display zoom below which nothing is placed.
    pub fn min_zoom(self) -> f64 {
        match self {
            SymbolRule::RoadName => 13.0,
            SymbolRule::Poi => 14.0,
            SymbolRule::HouseNumber => 16.0,
            _ => 0.0,
        }
    }

    /// Placed along its line, turned with it.
    pub fn along_line(self) -> bool {
        self == SymbolRule::RoadName
    }

    /// The text style on a theme.
    pub fn text_style(self, dark: bool) -> TextStyle {
        let pick = |d: u32, l: u32| if dark { d } else { l };
        let halo = pick(0x212837, 0xF2F3F5);
        let style = |color: u32, halo_width: f32| TextStyle {
            color,
            halo,
            halo_width,
            anchor_top: false,
            offset_em: 0.0,
        };
        match self {
            SymbolRule::RoadName => style(pick(0xD9B877, 0x725B25), 1.2),
            SymbolRule::WaterName => style(pick(0x7CB3DE, 0x326D9A), 1.2),
            SymbolRule::Peak => TextStyle {
                anchor_top: true,
                offset_em: 0.4,
                ..style(pick(0xD99A6C, 0x875332), 1.4)
            },
            SymbolRule::AirportName => style(pick(0xA89ADB, 0x66539C), 1.4),
            SymbolRule::Place => style(pick(0xE8ECF2, 0x25282E), 1.4),
            SymbolRule::Poi => TextStyle {
                anchor_top: true,
                offset_em: 0.6,
                ..style(pick(0xA9B4C2, 0x555D68), 1.0)
            },
            SymbolRule::HouseNumber => style(pick(0x9A958A, 0x6F6A5F), 0.0),
        }
    }

    /// Font size (logical px) for a feature of `class`.
    pub fn text_size(self, class: Option<&str>) -> f32 {
        match self {
            SymbolRule::RoadName => 11.0,
            SymbolRule::WaterName | SymbolRule::Peak => 12.0,
            SymbolRule::AirportName => 13.0,
            SymbolRule::Place => match class.unwrap_or("") {
                "country" => 18.0,
                "city" => 15.0,
                "town" => 13.0,
                "village" => 11.0,
                _ => 10.0,
            },
            SymbolRule::Poi => 10.0,
            SymbolRule::HouseNumber => 9.0,
        }
    }
}

/// One name extracted from a tile.
#[derive(Clone, Debug, PartialEq)]
pub struct StreetSymbol {
    /// The rule that placed it.
    pub rule: SymbolRule,
    /// Position within the tile, 0..1 of its width and height.
    pub at: (f32, f32),
    /// Text angle, radians clockwise (road names; 0 elsewhere).
    pub angle: f32,
    /// The text.
    pub text: String,
    /// A second, smaller line (a peak's elevation).
    pub sub: Option<String>,
    /// Font size, logical px.
    pub size: f32,
    /// Placement order within the rule: lower first.
    pub priority: f32,
}

/// One street tile cut into triangles, plus its names.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct StreetMesh {
    /// Tile extent.
    pub extent: u32,
    /// Fill vertices (`code` is the style row).
    pub fill_vertices: Vec<FillVertex>,
    /// Fill indices.
    pub fill_indices: Vec<u32>,
    /// Per fill draw layer (in [`DrawLayer::ALL`] order).
    pub fills: [Span; FILL_LAYERS],
    /// Line vertices.
    pub line_vertices: Vec<StyledLineVertex>,
    /// Line indices.
    pub line_indices: Vec<u32>,
    /// Per line draw layer.
    pub lines: [Span; LINE_LAYERS],
    /// Names, sorted by rule then priority.
    pub symbols: Vec<StreetSymbol>,
}

impl StreetMesh {
    /// Bytes the geometry takes on the GPU.
    pub fn gpu_bytes(&self) -> u64 {
        (self.fill_vertices.len() * std::mem::size_of::<FillVertex>()
            + self.fill_indices.len() * 4
            + self.line_vertices.len() * std::mem::size_of::<StyledLineVertex>()
            + self.line_indices.len() * 4) as u64
    }

    /// The index span of `layer`.
    pub fn span(&self, layer: DrawLayer) -> Span {
        match layer.kind() {
            LayerKind::Fill => self.fills[layer.slot()],
            LayerKind::Line => self.lines[layer.slot()],
        }
    }

    fn append(&mut self, part: StreetMesh) {
        let fill_base = self.fill_vertices.len() as u32;
        self.fill_vertices.extend(part.fill_vertices);
        self.fill_indices
            .extend(part.fill_indices.into_iter().map(|i| i + fill_base));
        let line_base = self.line_vertices.len() as u32;
        self.line_vertices.extend(part.line_vertices);
        self.line_indices
            .extend(part.line_indices.into_iter().map(|i| i + line_base));
    }
}

fn cut_layer(layer: &mvt::Layer<'_>, draw: DrawLayer, extent: i16, mesh: &mut StreetMesh) -> Span {
    let class_key = layer.key("class");
    let level_key = layer.key("admin_level");
    let on_edge = on_tile_edge(extent);
    let start = match draw.kind() {
        LayerKind::Fill => mesh.fill_indices.len(),
        LayerKind::Line => mesh.line_indices.len(),
    };
    let parts: Vec<StreetMesh> = layer
        .features
        .par_iter()
        .map(|feature| {
            let mut part = StreetMesh::default();
            let class = layer.get(feature, class_key).and_then(|v| v.as_str());
            let level = layer.get(feature, level_key).and_then(|v| v.as_f64());
            let Some(style) = draw.style(class, level) else {
                return part;
            };
            match draw.kind() {
                LayerKind::Fill => {
                    if feature.kind == GeomType::Polygon {
                        tessellate::fill_rings(
                            &feature.parts,
                            style,
                            &mut part.fill_vertices,
                            &mut part.fill_indices,
                        );
                    }
                }
                LayerKind::Line => {
                    // A fill-outline only outlines polygons; a line layer strokes
                    // lines and polygon rings alike.
                    let closed = feature.kind == GeomType::Polygon;
                    if feature.kind == GeomType::Point
                        || (draw == DrawLayer::BuildingOutline && !closed)
                    {
                        return part;
                    }
                    let mut sink = StyledLines {
                        vertices: &mut part.line_vertices,
                        indices: &mut part.line_indices,
                        style,
                    };
                    let cap = if closed { Cap::Butt } else { draw.cap() };
                    for ring in &feature.parts {
                        if closed {
                            tessellate::stroke(ring, true, cap, on_edge, &mut sink);
                        } else {
                            tessellate::stroke(ring, false, cap, |_, _| false, &mut sink);
                        }
                    }
                }
            }
            part
        })
        .collect();
    for part in parts {
        mesh.append(part);
    }
    match draw.kind() {
        LayerKind::Fill => Span::since(start, &mesh.fill_indices),
        LayerKind::Line => Span::since(start, &mesh.line_indices),
    }
}

/// `coalesce(name, name:en, name_int)`.
fn name_of<'a>(
    layer: &mvt::Layer<'a>,
    feature: &mvt::Feature,
    keys: &[Option<u32>; 3],
) -> Option<&'a str> {
    keys.iter()
        .filter_map(|k| layer.get(feature, *k).and_then(|v| v.as_str()))
        .find(|s| !s.trim().is_empty())
}

fn place_rank(class: Option<&str>) -> f32 {
    match class.unwrap_or("") {
        "country" => 0.0,
        "state" | "province" => 1.0,
        "city" => 2.0,
        "town" => 3.0,
        "village" => 4.0,
        "suburb" | "quarter" => 5.0,
        "neighbourhood" => 6.0,
        _ => 7.0,
    }
}

fn number_text(v: Value<'_>) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.to_string()),
        other => other.as_f64().map(|n| {
            if n.fract() == 0.0 {
                format!("{}", n as i64)
            } else {
                format!("{n}")
            }
        }),
    }
}

fn extract_symbols(layer: &mvt::Layer<'_>, rule: SymbolRule, out: &mut Vec<StreetSymbol>) {
    let extent = layer.extent as f32;
    let names = [
        layer.key("name"),
        layer.key("name:en"),
        layer.key("name_int"),
    ];
    let class_key = layer.key("class");
    let rank_key = layer.key("rank");
    let ele_key = layer.key("ele");
    let number_key = layer.key("housenumber");
    for (i, feature) in layer.features.iter().enumerate() {
        let class = layer.get(feature, class_key).and_then(|v| v.as_str());
        let text = match rule {
            SymbolRule::HouseNumber => layer.get(feature, number_key).and_then(number_text),
            _ => name_of(layer, feature, &names).map(str::to_string),
        };
        let Some(text) = text else {
            continue;
        };
        let sub = (rule == SymbolRule::Peak)
            .then(|| layer.get(feature, ele_key).and_then(number_text))
            .flatten()
            .map(|e| format!("{e}m"));
        let rank = layer
            .get(feature, rank_key)
            .and_then(|v| v.as_f64())
            .unwrap_or(99.0) as f32;
        let priority = match rule {
            SymbolRule::Place => place_rank(class) * 1000.0 + rank,
            SymbolRule::Poi | SymbolRule::Peak => rank,
            _ => i as f32 * 1e-3,
        };
        let size = rule.text_size(class);
        let mut emit = |x: f32, y: f32, angle: f32| {
            // Points in a tile's buffer belong to its neighbour.
            if x < 0.0 || y < 0.0 || x >= extent || y >= extent {
                return;
            }
            out.push(StreetSymbol {
                rule,
                at: (x / extent, y / extent),
                angle: if rule.along_line() { angle } else { 0.0 },
                text: text.clone(),
                sub: sub.clone(),
                size,
                priority,
            });
        };
        match feature.kind {
            GeomType::Point => {
                for p in &feature.parts {
                    if let Some(&(x, y)) = p.first() {
                        emit(f32::from(x), f32::from(y), 0.0);
                    }
                }
            }
            GeomType::Line => {
                // The middle of the longest segment, upright.
                for p in &feature.parts {
                    let best = p
                        .windows(2)
                        .max_by(|a, b| seg_len2(a[0], a[1]).total_cmp(&seg_len2(b[0], b[1])));
                    let Some(w) = best else {
                        continue;
                    };
                    let (a, b) = (w[0], w[1]);
                    let mx = (f32::from(a.0) + f32::from(b.0)) / 2.0;
                    let my = (f32::from(a.1) + f32::from(b.1)) / 2.0;
                    let mut angle =
                        (f32::from(b.1) - f32::from(a.1)).atan2(f32::from(b.0) - f32::from(a.0));
                    if angle > std::f32::consts::FRAC_PI_2 {
                        angle -= std::f32::consts::PI;
                    }
                    if angle < -std::f32::consts::FRAC_PI_2 {
                        angle += std::f32::consts::PI;
                    }
                    emit(mx, my, angle);
                }
            }
            GeomType::Polygon | GeomType::Unknown => {
                // The mean of the outer ring.
                let Some(ring) = feature.parts.first().filter(|r| !r.is_empty()) else {
                    continue;
                };
                let n = ring.len() as f32;
                let sx: f32 = ring.iter().map(|p| f32::from(p.0)).sum();
                let sy: f32 = ring.iter().map(|p| f32::from(p.1)).sum();
                emit(sx / n, sy / n, 0.0);
            }
        }
    }
}

fn seg_len2(a: (i16, i16), b: (i16, i16)) -> f32 {
    let dx = f32::from(b.0) - f32::from(a.0);
    let dy = f32::from(b.1) - f32::from(a.1);
    dx * dx + dy * dy
}

/// Decodes and cuts one street tile. `None` when the bytes are not a tile.
pub fn tessellate(bytes: &[u8]) -> Option<StreetMesh> {
    let layers = mvt::decode(bytes)?;
    let mut mesh = StreetMesh {
        extent: layers.first().map_or(4096, |l| l.extent),
        ..StreetMesh::default()
    };
    let extent = mesh.extent.min(16384) as i16;
    let find = |name: &str| layers.iter().find(|l| l.name == name);
    for draw in DrawLayer::ALL {
        let Some(layer) = find(draw.source()) else {
            continue;
        };
        let span = cut_layer(layer, draw, extent, &mut mesh);
        match draw.kind() {
            LayerKind::Fill => mesh.fills[draw.slot()] = span,
            LayerKind::Line => mesh.lines[draw.slot()] = span,
        }
    }
    let per_rule: Vec<Vec<StreetSymbol>> = SymbolRule::ALL
        .par_iter()
        .map(|rule| {
            let mut out = Vec::new();
            if let Some(layer) = find(rule.source()) {
                extract_symbols(layer, *rule, &mut out);
            }
            out.sort_by(|a, b| a.priority.total_cmp(&b.priority));
            out
        })
        .collect();
    mesh.symbols = per_rule.into_iter().flatten().collect();
    Some(mesh)
}

/// Whether tile `(z, x, y)` overlaps the source's [`BOUNDS`].
pub fn in_bounds(z: u8, x: u32, y: u32) -> bool {
    let n = f64::from(1u32 << z);
    let (x0, x1) = (f64::from(x) / n, f64::from(x + 1) / n);
    let (y0, y1) = (f64::from(y) / n, f64::from(y + 1) / n);
    crate::camera::Bounds {
        west: BOUNDS[0],
        south: BOUNDS[1],
        east: BOUNDS[2],
        north: BOUNDS[3],
    }
    .overlaps_merc(x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mvt::testing::*;

    #[test]
    fn groups_default_to_dpip_and_serialise_by_name() {
        let g = StreetGroups::default();
        assert_eq!(g.count(), 14);
        assert!(!g.contains(StreetGroup::Parks) && !g.contains(StreetGroup::Boundaries));
        assert!(g.contains(StreetGroup::Roads));
        let mut h = StreetGroups::none();
        h.set(StreetGroup::Roads, true);
        h.set(StreetGroup::PlaceNames, true);
        let names: Vec<&str> = h.iter().map(StreetGroup::name).collect();
        assert_eq!(names, ["roads", "placeNames"]);
        for g in StreetGroup::ALL {
            assert_eq!(StreetGroup::from_name(g.name()), Some(g));
            assert!(g.section().groups().contains(&g));
        }
        let listed: usize = StreetSection::ALL.iter().map(|s| s.groups().len()).sum();
        assert_eq!(
            listed,
            StreetGroup::ALL.len(),
            "every group in exactly one section"
        );
    }

    #[test]
    fn every_draw_layer_has_a_span_slot() {
        let fills = DrawLayer::ALL
            .iter()
            .filter(|l| l.kind() == LayerKind::Fill)
            .count();
        let lines = DrawLayer::ALL
            .iter()
            .filter(|l| l.kind() == LayerKind::Line)
            .count();
        assert_eq!((fills, lines), (FILL_LAYERS, LINE_LAYERS));
        // Ground before upper, as DPIP stacks them.
        let first_upper = DrawLayer::ALL
            .iter()
            .position(|l| l.band() == Band::Upper)
            .unwrap();
        assert!(
            DrawLayer::ALL[first_upper..]
                .iter()
                .all(|l| l.band() == Band::Upper)
        );
    }

    #[test]
    fn styles_follow_the_dpip_match_expressions() {
        let road = |c: &str| {
            DrawLayer::Road
                .style(Some(c), None)
                .map(|s| STYLES[s as usize])
        };
        assert_eq!(road("motorway").unwrap().dark, 0xE8A33D);
        assert_eq!(road("motorway").unwrap().width, (1.0, 11.0));
        assert_eq!(road("tertiary").unwrap().dark, 0x4A4A52);
        assert_eq!(road("secondary").unwrap().width, (0.3, 4.0));
        assert_eq!(road("ferry"), None);
        let case = DrawLayer::RoadCase.style(Some("path"), None).unwrap();
        assert_eq!(STYLES[case as usize].width, (0.4, 2.0));
        let b = |l: f64| DrawLayer::Boundary.style(None, Some(l)).unwrap();
        assert_eq!(STYLES[b(2.0) as usize].dark, 0xC77BC0);
        assert_eq!(STYLES[b(4.0) as usize].width.0, 2.4);
        assert_eq!(STYLES[b(6.0) as usize].width.0, 1.4);
        assert_eq!(STYLES[b(10.0) as usize].dash, (3.0, 2.0));
        assert_eq!(DrawLayer::AerowayFill.style(Some("runway"), None), None);
        assert_eq!(DrawLayer::AerowayLine.style(Some("apron"), None), None);
        assert_eq!(
            DrawLayer::Landuse.style(Some("university"), None),
            DrawLayer::Landuse.style(Some("school"), None)
        );
        assert_eq!(SymbolRule::Place.text_size(Some("city")), 15.0);
        assert_eq!(SymbolRule::Place.text_size(Some("hamlet")), 10.0);
        assert_eq!(SymbolRule::Place.text_style(true).halo, 0x212837);
        assert_eq!(SymbolRule::Place.text_style(false).color, 0x25282E);
    }

    #[test]
    fn a_hand_written_tile_cuts_roads_and_names() {
        let road = geometry(&[&[(100, 100), (1000, 100), (1000, 900)]], false);
        let poly = geometry(&[&[(0, 0), (500, 0), (500, 500), (0, 500)]], true);
        let pt = geometry(&[&[(2000, 2000)]], false);
        let outside = geometry(&[&[(-50, 2000)]], false);
        let t = tile(&[
            layer(
                "transportation",
                &["class"],
                &[TestValue::Str("primary"), TestValue::Str("ferry")],
                &[feature(2, &[0, 0], &road), feature(2, &[0, 1], &road)],
            ),
            layer(
                "landuse",
                &["class"],
                &[TestValue::Str("school")],
                &[feature(3, &[0, 0], &poly)],
            ),
            layer(
                "place",
                &["name", "class"],
                &[TestValue::Str("花蓮市"), TestValue::Str("city")],
                &[
                    feature(1, &[0, 0, 1, 1], &pt),
                    feature(1, &[0, 0, 1, 1], &outside),
                ],
            ),
            layer(
                "transportation_name",
                &["name"],
                &[TestValue::Str("中正路")],
                &[feature(2, &[0, 0], &road)],
            ),
        ]);
        let mesh = tessellate(&t).unwrap();
        assert_eq!(mesh.span(DrawLayer::Landuse).count, 6);
        let case = mesh.span(DrawLayer::RoadCase);
        let body = mesh.span(DrawLayer::Road);
        // Two segments, a bevel or miter join, two caps; the ferry is filtered out.
        assert!(
            case.count >= 4 * 6 && case.count == body.count,
            "{case:?} {body:?}"
        );
        assert_eq!(case.start + case.count, body.start);
        let styles: std::collections::BTreeSet<u16> =
            mesh.line_vertices.iter().map(|v| v.style).collect();
        assert_eq!(
            styles.into_iter().collect::<Vec<_>>(),
            [S_CASE_PRIMARY, S_ROAD_PRIMARY]
        );
        // One place (the other sits in the buffer) and one road name.
        let place: Vec<_> = mesh
            .symbols
            .iter()
            .filter(|s| s.rule == SymbolRule::Place)
            .collect();
        assert_eq!(place.len(), 1);
        assert_eq!(place[0].text, "花蓮市");
        assert_eq!(place[0].size, 15.0);
        assert!((place[0].at.0 - 2000.0 / 4096.0).abs() < 1e-6);
        let name = mesh
            .symbols
            .iter()
            .find(|s| s.rule == SymbolRule::RoadName)
            .unwrap();
        // The longest segment is the first (900 long, horizontal).
        assert!(name.angle.abs() < 1e-6);
        assert!((name.at.0 - 550.0 / 4096.0).abs() < 1e-6);
    }

    #[test]
    fn the_source_bounds_hold_taiwan_only() {
        assert!(in_bounds(13, 6863, 3533));
        assert!(!in_bounds(13, 0, 0));
        assert!(in_bounds(5, 26, 13));
    }

    #[test]
    fn a_real_street_tile_has_roads_buildings_and_names() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/streets/13/6861/3507.pbf"
        ))
        .unwrap();
        let mesh = tessellate(&bytes).unwrap();
        assert!(mesh.span(DrawLayer::Road).count > 10_000);
        assert!(mesh.span(DrawLayer::Landuse).count > 100);
        assert!(mesh.symbols.iter().any(|s| s.rule == SymbolRule::Place));
        assert!(mesh.symbols.iter().any(|s| s.rule == SymbolRule::RoadName));
        assert!(mesh.gpu_bytes() > 0);
    }
}
