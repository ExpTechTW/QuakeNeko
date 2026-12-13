//! A Mapbox Vector Tile decoder: layers, features, geometry and properties,
//! protobuf wire format written by hand (extended from TREM-Lite native's
//! `map/mvt.rs`, which read one numeric property).
//! <https://github.com/mapbox/vector-tile-spec/tree/master/2.1>
//!
//! Decoding borrows from the tile bytes: keys and string values are `&str`s
//! into the buffer, so nothing is copied until a feature is kept.

/// A cursor over protobuf bytes.
struct Pb<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Pb<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn varint(&mut self) -> Option<u64> {
        let mut out = 0u64;
        let mut shift = 0;
        loop {
            let byte = *self.buf.get(self.pos)?;
            self.pos += 1;
            out |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(out);
            }
            shift += 7;
            if shift > 63 {
                return None;
            }
        }
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = usize::try_from(self.varint()?).ok()?;
        let end = self.pos.checked_add(len)?;
        let out = self.buf.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }

    fn fixed<const N: usize>(&mut self) -> Option<[u8; N]> {
        let end = self.pos.checked_add(N)?;
        let raw = self.buf.get(self.pos..end)?;
        self.pos = end;
        raw.try_into().ok()
    }

    fn skip(&mut self, wire: u64) -> Option<()> {
        match wire {
            0 => {
                self.varint()?;
            }
            1 => {
                self.fixed::<8>()?;
            }
            2 => {
                self.bytes()?;
            }
            5 => {
                self.fixed::<4>()?;
            }
            _ => return None,
        }
        Some(())
    }
}

/// A feature's geometry type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeomType {
    /// Not specified.
    Unknown,
    /// Points (one per part).
    Point,
    /// Line strings.
    Line,
    /// Polygons (rings).
    Polygon,
}

/// A property value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    /// A string.
    Str(&'a str),
    /// A float.
    Float(f32),
    /// A double.
    Double(f64),
    /// A signed integer (int or sint).
    Int(i64),
    /// An unsigned integer.
    UInt(u64),
    /// A boolean.
    Bool(bool),
}

impl<'a> Value<'a> {
    /// The value as a number, when it is one (or a numeric string).
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Value::Float(v) => Some(f64::from(v)),
            Value::Double(v) => Some(v),
            Value::Int(v) => Some(v as f64),
            Value::UInt(v) => Some(v as f64),
            Value::Bool(_) => None,
            Value::Str(s) => s.trim().parse().ok(),
        }
    }

    /// The value as a string slice, when it is a string.
    pub fn as_str(&self) -> Option<&'a str> {
        match *self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

fn zigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

fn clamp16(v: i64) -> i16 {
    v.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

fn decode_value(buf: &[u8]) -> Option<Value<'_>> {
    let mut pb = Pb::new(buf);
    let mut out = None;
    while !pb.done() {
        let key = pb.varint()?;
        let (field, wire) = (key >> 3, key & 7);
        out = Some(match (field, wire) {
            (1, 2) => Value::Str(std::str::from_utf8(pb.bytes()?).ok()?),
            (2, 5) => Value::Float(f32::from_le_bytes(pb.fixed::<4>()?)),
            (3, 1) => Value::Double(f64::from_le_bytes(pb.fixed::<8>()?)),
            (4, 0) => Value::Int(pb.varint()? as i64),
            (5, 0) => Value::UInt(pb.varint()?),
            (6, 0) => Value::Int(zigzag(pb.varint()?)),
            (7, 0) => Value::Bool(pb.varint()? != 0),
            _ => {
                pb.skip(wire)?;
                continue;
            }
        });
    }
    out
}

/// One feature: geometry in tile coordinates and its tags.
#[derive(Clone, Debug)]
pub struct Feature {
    /// The feature id, when set.
    pub id: Option<u64>,
    /// Geometry type.
    pub kind: GeomType,
    /// Key/value index pairs into the layer's tables.
    pub tags: Vec<u32>,
    /// Each ring, line or point group, in tile coordinates.
    pub parts: Vec<Vec<(i16, i16)>>,
}

/// One layer of a tile.
#[derive(Clone, Debug)]
pub struct Layer<'a> {
    /// Layer name (`town`, `transportation`, …).
    pub name: &'a str,
    /// Tile extent (usually 4096).
    pub extent: u32,
    /// The key table.
    pub keys: Vec<&'a str>,
    /// The value table.
    pub values: Vec<Value<'a>>,
    /// The features.
    pub features: Vec<Feature>,
}

impl<'a> Layer<'a> {
    /// Index of `key` in this layer's key table.
    pub fn key(&self, key: &str) -> Option<u32> {
        self.keys.iter().position(|k| *k == key).map(|i| i as u32)
    }

    /// The value of the key at index `key` on `feature`.
    pub fn get(&self, feature: &Feature, key: Option<u32>) -> Option<Value<'a>> {
        let key = key?;
        feature
            .tags
            .as_chunks::<2>()
            .0
            .iter()
            .find(|kv| kv[0] == key)
            .and_then(|kv| self.values.get(kv[1] as usize).copied())
    }

    /// The value of `key` on `feature` (looks the key up each call).
    pub fn prop(&self, feature: &Feature, key: &str) -> Option<Value<'a>> {
        self.get(feature, self.key(key))
    }
}

fn decode_geometry(buf: &[u8]) -> Option<Vec<Vec<(i16, i16)>>> {
    let mut pb = Pb::new(buf);
    let mut parts: Vec<Vec<(i16, i16)>> = Vec::new();
    let mut x = 0i64;
    let mut y = 0i64;
    while !pb.done() {
        let command = pb.varint()?;
        let id = command & 7;
        let count = command >> 3;
        match id {
            1 | 2 => {
                for _ in 0..count {
                    x += zigzag(pb.varint()?);
                    y += zigzag(pb.varint()?);
                    if id == 1 {
                        parts.push(Vec::new());
                    }
                    parts.last_mut()?.push((clamp16(x), clamp16(y)));
                }
            }
            7 => {
                let first = *parts.last()?.first()?;
                parts.last_mut()?.push(first);
            }
            _ => return None,
        }
    }
    Some(parts)
}

fn decode_feature(buf: &[u8]) -> Option<Feature> {
    let mut pb = Pb::new(buf);
    let mut id = None;
    let mut kind = GeomType::Unknown;
    let mut tags = Vec::new();
    let mut geometry: &[u8] = &[];
    while !pb.done() {
        let key = pb.varint()?;
        match (key >> 3, key & 7) {
            (1, 0) => id = Some(pb.varint()?),
            (2, 2) => {
                let mut t = Pb::new(pb.bytes()?);
                while !t.done() {
                    tags.push(u32::try_from(t.varint()?).ok()?);
                }
            }
            (3, 0) => {
                kind = match pb.varint()? {
                    1 => GeomType::Point,
                    2 => GeomType::Line,
                    3 => GeomType::Polygon,
                    _ => GeomType::Unknown,
                };
            }
            (4, 2) => geometry = pb.bytes()?,
            (_, wire) => pb.skip(wire)?,
        }
    }
    if tags.len() % 2 != 0 {
        return None;
    }
    Some(Feature {
        id,
        kind,
        tags,
        parts: decode_geometry(geometry)?,
    })
}

fn decode_layer<'a>(buf: &'a [u8], wanted: &dyn Fn(&str) -> bool) -> Option<Layer<'a>> {
    let mut pb = Pb::new(buf);
    let mut name = "";
    let mut extent = 4096;
    let mut raw_features = Vec::new();
    let mut keys = Vec::new();
    let mut values = Vec::new();
    while !pb.done() {
        let key = pb.varint()?;
        match (key >> 3, key & 7) {
            (1, 2) => name = std::str::from_utf8(pb.bytes()?).ok()?,
            (2, 2) => raw_features.push(pb.bytes()?),
            (3, 2) => keys.push(std::str::from_utf8(pb.bytes()?).ok()?),
            (4, 2) => values.push(decode_value(pb.bytes()?).unwrap_or(Value::Bool(false))),
            (5, 0) => extent = u32::try_from(pb.varint()?).ok()?,
            (_, wire) => pb.skip(wire)?,
        }
    }
    let mut features = Vec::new();
    if wanted(name) {
        features.reserve(raw_features.len());
        for raw in raw_features {
            features.push(decode_feature(raw)?);
        }
    }
    Some(Layer {
        name,
        extent: extent.max(1),
        keys,
        values,
        features,
    })
}

/// Every layer of a tile. `None` when the bytes are not a valid tile.
pub fn decode(buf: &[u8]) -> Option<Vec<Layer<'_>>> {
    decode_only(buf, &|_| true)
}

/// Every layer of a tile, decoding the features only of those whose names
/// `wanted` accepts (the others come back with no features).
pub fn decode_only<'a>(buf: &'a [u8], wanted: &dyn Fn(&str) -> bool) -> Option<Vec<Layer<'a>>> {
    let mut pb = Pb::new(buf);
    let mut layers = Vec::new();
    while !pb.done() {
        let key = pb.varint()?;
        match (key >> 3, key & 7) {
            (3, 2) => layers.push(decode_layer(pb.bytes()?, wanted)?),
            (_, wire) => pb.skip(wire)?,
        }
    }
    Some(layers)
}

/// Builders for hand-written tiles in tests.
#[cfg(test)]
pub(crate) mod testing {
    /// A value to put in a layer's value table.
    pub enum TestValue<'a> {
        Str(&'a str),
        UInt(u64),
        Double(f64),
    }

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        while v >= 0x80 {
            out.push((v as u8) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn bytes(field: u64, data: &[u8], out: &mut Vec<u8>) {
        varint((field << 3) | 2, out);
        varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    fn zig(v: i64) -> u64 {
        ((v << 1) ^ (v >> 63)) as u64
    }

    /// Geometry commands: `parts` each MoveTo + LineTo…, polygons closed.
    pub fn geometry(parts: &[&[(i64, i64)]], close: bool) -> Vec<u8> {
        let mut geom = Vec::new();
        let (mut cx, mut cy) = (0i64, 0i64);
        for part in parts {
            let Some((&first, rest)) = part.split_first() else {
                continue;
            };
            varint((1 << 3) | 1, &mut geom);
            varint(zig(first.0 - cx), &mut geom);
            varint(zig(first.1 - cy), &mut geom);
            (cx, cy) = first;
            if !rest.is_empty() {
                varint(((rest.len() as u64) << 3) | 2, &mut geom);
                for &(x, y) in rest {
                    varint(zig(x - cx), &mut geom);
                    varint(zig(y - cy), &mut geom);
                    (cx, cy) = (x, y);
                }
            }
            if close {
                varint((1 << 3) | 7, &mut geom);
            }
        }
        geom
    }

    /// One feature: type (1 point, 2 line, 3 polygon), tags, geometry bytes.
    pub fn feature(kind: u64, tags: &[u64], geom: &[u8]) -> Vec<u8> {
        let mut f = Vec::new();
        let mut t = Vec::new();
        for &v in tags {
            varint(v, &mut t);
        }
        bytes(2, &t, &mut f);
        varint(3 << 3, &mut f);
        varint(kind, &mut f);
        bytes(4, geom, &mut f);
        f
    }

    /// One layer.
    pub fn layer(name: &str, keys: &[&str], values: &[TestValue], features: &[Vec<u8>]) -> Vec<u8> {
        let mut layer = Vec::new();
        bytes(1, name.as_bytes(), &mut layer);
        for f in features {
            bytes(2, f, &mut layer);
        }
        for k in keys {
            bytes(3, k.as_bytes(), &mut layer);
        }
        for v in values {
            let mut value = Vec::new();
            match v {
                TestValue::Str(s) => bytes(1, s.as_bytes(), &mut value),
                TestValue::UInt(u) => {
                    varint(5 << 3, &mut value);
                    varint(*u, &mut value);
                }
                TestValue::Double(d) => {
                    varint((3 << 3) | 1, &mut value);
                    value.extend_from_slice(&d.to_le_bytes());
                }
            }
            bytes(4, &value, &mut layer);
        }
        varint(5 << 3, &mut layer);
        varint(4096, &mut layer);
        layer
    }

    /// A tile of layers.
    pub fn tile(layers: &[Vec<u8>]) -> Vec<u8> {
        let mut tile = Vec::new();
        for l in layers {
            bytes(3, l, &mut tile);
        }
        tile
    }

    /// TREM-Lite's sample: one square town (CODE 962) at 100..200.
    pub fn sample_tile() -> Vec<u8> {
        let geom = geometry(&[&[(100, 100), (200, 100), (200, 200), (100, 200)]], true);
        let f = feature(3, &[0, 0], &geom);
        tile(&[layer("town", &["CODE"], &[TestValue::UInt(962)], &[f])])
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn a_hand_written_tile_decodes() {
        let tile = sample_tile();
        let layers = decode(&tile).unwrap();
        assert_eq!(layers.len(), 1);
        let layer = &layers[0];
        assert_eq!(layer.name, "town");
        assert_eq!(layer.extent, 4096);
        let f = &layer.features[0];
        assert_eq!(f.kind, GeomType::Polygon);
        assert_eq!(layer.prop(f, "CODE"), Some(Value::UInt(962)));
        assert_eq!(layer.prop(f, "NAME"), None);
        assert_eq!(
            f.parts[0],
            vec![(100, 100), (200, 100), (200, 200), (100, 200), (100, 100)]
        );
    }

    #[test]
    fn properties_of_every_type_decode() {
        let geom = geometry(&[&[(1, 2)]], false);
        let tile = tile(&[layer(
            "poi",
            &["name", "ele", "rank"],
            &[
                TestValue::Str("玉山"),
                TestValue::Double(3952.0),
                TestValue::UInt(3),
            ],
            &[feature(1, &[0, 0, 1, 1, 2, 2], &geom)],
        )]);
        let layers = decode(&tile).unwrap();
        let l = &layers[0];
        let f = &l.features[0];
        assert_eq!(f.kind, GeomType::Point);
        assert_eq!(f.parts, vec![vec![(1, 2)]]);
        assert_eq!(l.prop(f, "name").and_then(|v| v.as_str()), Some("玉山"));
        assert_eq!(l.prop(f, "ele").and_then(|v| v.as_f64()), Some(3952.0));
        assert_eq!(l.prop(f, "rank").and_then(|v| v.as_f64()), Some(3.0));
        assert_eq!(Value::Str(" 12 ").as_f64(), Some(12.0));
        assert_eq!(Value::Bool(true).as_f64(), None);
    }

    #[test]
    fn unwanted_layers_are_skipped() {
        let geom = geometry(&[&[(0, 0), (10, 0)]], false);
        let t = tile(&[
            layer("a", &[], &[], &[feature(2, &[], &geom)]),
            layer("b", &[], &[], &[feature(2, &[], &geom)]),
        ]);
        let only_b = decode_only(&t, &|n| n == "b").unwrap();
        assert_eq!(only_b.len(), 2);
        assert_eq!(only_b[0].name, "a");
        assert!(only_b[0].features.is_empty());
        assert_eq!(only_b[1].name, "b");
        assert_eq!(only_b[1].features[0].kind, GeomType::Line);
    }

    #[test]
    fn garbage_is_not_a_tile() {
        assert!(decode(&[0xff, 0xff, 0xff]).is_none());
        // A truncated length is refused, not read past the end.
        assert!(decode(&[0x1a, 0x7f, 0x0a]).is_none());
        assert!(decode(&[]).is_some_and(|l| l.is_empty()));
    }

    /// The committed ExpTech basemap fixture has the four layers TREM-Lite reads.
    #[test]
    fn a_real_basemap_tile_has_its_layers() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/basemap/7/107/55.pbf"
        ))
        .unwrap();
        let layers = decode(&bytes).unwrap();
        let names: Vec<_> = layers.iter().map(|l| l.name).collect();
        for want in ["global", "city", "town"] {
            assert!(names.contains(&want), "{names:?}");
        }
        let town = layers.iter().find(|l| l.name == "town").unwrap();
        let code = town.key("CODE");
        assert!(
            town.features
                .iter()
                .all(|f| town.get(f, code).and_then(|v| v.as_f64()).is_some())
        );
    }

    /// The committed OSM street fixture is OpenMapTiles-shaped.
    #[test]
    fn a_real_street_tile_has_openmaptiles_layers() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/streets/13/6863/3533.pbf"
        ))
        .unwrap();
        let layers = decode(&bytes).unwrap();
        let names: Vec<_> = layers.iter().map(|l| l.name).collect();
        for want in ["transportation", "place", "landuse"] {
            assert!(names.contains(&want), "{names:?}");
        }
        let roads = layers.iter().find(|l| l.name == "transportation").unwrap();
        let class = roads.key("class");
        assert!(
            roads
                .features
                .iter()
                .any(|f| roads.get(f, class).and_then(|v| v.as_str()) == Some("primary"))
        );
    }
}
