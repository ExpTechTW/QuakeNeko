// The basemap, terrain, streets and seismic overlays. Adapted from TREM-Lite
// native's map.wgsl. No MSAA needed: lines work out their own edge from the
// distance across them, fills lie under their outlines, markers are SDFs.
// Colours are premultiplied in gamma space (as CSS and MapLibre blend); on an
// sRGB target the result is converted to linear at the end.

struct Globals {
    viewport: vec2f,   // physical px of the map rect
    dpr: f32,          // physical px per logical px
    zoom: f32,
    srgb: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

struct Style {
    color: vec4f,      // premultiplied, current theme
    width: vec2f,      // logical px at zoom 8 and 16
    dash: vec2f,       // on/off in line widths; 0 = solid
};

struct Draw {
    origin: vec2f,     // physical px of the geometry's (0, 0)
    scale: f32,        // physical px per geometry unit
    extent: f32,       // tile coordinates outside 0..extent are not drawn; 0 = no clip
    color: vec4f,      // premultiplied
    width: f32,        // line width, logical px
    opacity: f32,
    use_style: f32,    // 1: colour from the style table
    _pad: f32,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<uniform> styles: array<Style, 64>;
@group(0) @binding(2) var linear: sampler;
@group(1) @binding(0) var<uniform> d: Draw;
@group(2) @binding(0) var shade: texture_2d<f32>;

fn to_clip(px: vec2f) -> vec4f {
    return vec4f(px.x / g.viewport.x * 2.0 - 1.0, 1.0 - px.y / g.viewport.y * 2.0, 0.0, 1.0);
}

fn to_linear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

// Premultiplied gamma colour to what the target wants.
fn finish(c: vec4f) -> vec4f {
    if (g.srgb == 0u || c.a <= 0.0) {
        return c;
    }
    let rgb = c.rgb / c.a;
    return vec4f(to_linear(rgb.r) * c.a, to_linear(rgb.g) * c.a, to_linear(rgb.b) * c.a, c.a);
}

fn inside_tile(tile: vec2f) -> bool {
    if (d.extent <= 0.0) {
        return true;
    }
    return tile.x >= 0.0 && tile.y >= 0.0 && tile.x <= d.extent && tile.y <= d.extent;
}

fn line_width(s: u32) -> f32 {
    let st = styles[min(s, 63u)];
    return mix(st.width.x, st.width.y, clamp((g.zoom - 8.0) / 8.0, 0.0, 1.0));
}

// ---- Background ---------------------------------------------------------------

struct PlainOut {
    @builtin(position) pos: vec4f,
};

@vertex
fn vs_background(@builtin(vertex_index) i: u32) -> PlainOut {
    var corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0),
        vec2f(-1.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
    );
    var out: PlainOut;
    out.pos = vec4f(corners[i], 0.0, 1.0);
    return out;
}

@fragment
fn fs_background(in: PlainOut) -> @location(0) vec4f {
    return finish(d.color);
}

// ---- Tile fills ---------------------------------------------------------------

struct FillOut {
    @builtin(position) pos: vec4f,
    @location(0) tile: vec2f,
    @location(1) @interpolate(flat) code: u32,
};

@vertex
fn vs_fill_tile(@location(0) p: vec2<i32>, @location(1) code: vec2<u32>) -> FillOut {
    var out: FillOut;
    let tile = vec2f(p);
    out.pos = to_clip(d.origin + tile * d.scale);
    out.tile = tile;
    out.code = code.x;
    return out;
}

@fragment
fn fs_fill_tile(in: FillOut) -> @location(0) vec4f {
    if (!inside_tile(in.tile)) {
        discard;
    }
    var color = d.color;
    if (d.use_style > 0.5) {
        color = styles[min(in.code, 63u)].color;
    }
    return finish(color * d.opacity);
}

// ---- Tile lines ---------------------------------------------------------------

struct LineOut {
    @builtin(position) pos: vec4f,
    @location(0) tile: vec2f,
    @location(1) across: f32,
    @location(2) outset: f32,
    @location(3) color: vec4f,
    @location(4) along: f32,   // logical px from the line's start, in widths
    @location(5) dash: vec2f,
};

fn line_out(position: vec2f, n: vec4<i32>, tile: vec2f, color: vec4f, width: f32) -> LineOut {
    var out: LineOut;
    // MapLibre's line shader: half the width plus half a pixel, fading over a pixel.
    let half_width = width * g.dpr * 0.5;
    let outset = half_width + 0.5;
    let normal = vec2f(f32(n.x), f32(n.y)) / 64.0;
    out.pos = to_clip(position + normal * outset);
    out.tile = tile;
    out.across = f32(n.z) * outset;
    out.outset = outset;
    out.color = color;
    out.along = 0.0;
    out.dash = vec2f(0.0);
    return out;
}

@vertex
fn vs_line_tile(@location(0) p: vec2<i32>, @location(1) n: vec4<i32>) -> LineOut {
    let tile = vec2f(p);
    return line_out(d.origin + tile * d.scale, n, tile, d.color, d.width);
}

@vertex
fn vs_line_styled(
    @location(0) p: vec2<i32>,
    @location(1) n: vec4<i32>,
    @location(2) style: vec2<u32>,
    @location(3) along: f32,
) -> LineOut {
    let tile = vec2f(p);
    let s = min(style.x, 63u);
    let width = line_width(s);
    var out = line_out(d.origin + tile * d.scale, n, tile, styles[s].color, width);
    // Tile units → logical px → line widths.
    out.along = along * d.scale / g.dpr / max(width, 0.01);
    out.dash = styles[s].dash;
    return out;
}

@fragment
fn fs_line(in: LineOut) -> @location(0) vec4f {
    if (!inside_tile(in.tile)) {
        discard;
    }
    var alpha = clamp(in.outset - abs(in.across), 0.0, 1.0);
    let period = in.dash.x + in.dash.y;
    if (period > 0.0) {
        let t = in.along - floor(in.along / period) * period;
        if (t > in.dash.x) {
            alpha = 0.0;
        }
    }
    return finish(in.color * d.opacity * alpha);
}

// ---- Hillshade ----------------------------------------------------------------

struct ShadeOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs_shade(@builtin(vertex_index) i: u32) -> ShadeOut {
    var corners = array<vec2f, 6>(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
        vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
    );
    let uv = corners[i];
    var out: ShadeOut;
    out.pos = to_clip(d.origin + uv * d.scale);
    out.uv = uv;
    return out;
}

@fragment
fn fs_shade(in: ShadeOut) -> @location(0) vec4f {
    let t = textureSample(shade, linear, in.uv);
    return finish(vec4f(t.r, t.r, t.r, t.g) * d.opacity);
}

// ---- Overlay fills and lines (Mercator relative to an origin) ------------------

struct OverlayFillOut {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
};

@vertex
fn vs_overlay_fill(@location(0) p: vec2f, @location(1) color: vec4f) -> OverlayFillOut {
    var out: OverlayFillOut;
    out.pos = to_clip(d.origin + p * d.scale);
    out.color = vec4f(color.rgb * color.a, color.a);
    return out;
}

@fragment
fn fs_overlay_fill(in: OverlayFillOut) -> @location(0) vec4f {
    return finish(in.color * d.opacity);
}

@vertex
fn vs_overlay_line(
    @location(0) p: vec2f,
    @location(1) n: vec4<i32>,
    @location(2) color: vec4f,
    @location(3) width: f32,
) -> LineOut {
    return line_out(d.origin + p * d.scale, n, vec2f(0.0), vec4f(color.rgb * color.a, color.a), width);
}

// ---- Markers: circle, triangle, star as SDFs in logical px --------------------

struct MarkerOut {
    @builtin(position) pos: vec4f,
    @location(0) local: vec2f,     // logical px from the centre, y down
    @location(1) @interpolate(flat) shape: u32,
    @location(2) size: f32,
    @location(3) fill: vec4f,
    @location(4) stroke: vec4f,
    @location(5) stroke_width: f32,
};

@vertex
fn vs_marker(
    @builtin(vertex_index) i: u32,
    @location(0) p: vec2f,
    @location(1) size: f32,
    @location(2) shape: u32,
    @location(3) fill: vec4f,
    @location(4) stroke: vec4f,
    @location(5) stroke_width: f32,
) -> MarkerOut {
    var corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0),
        vec2f(-1.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
    );
    let reach = size + stroke_width + 2.0;
    let local = corners[i] * reach;
    var out: MarkerOut;
    out.pos = to_clip(d.origin + p * d.scale + local * g.dpr);
    out.local = local;
    out.shape = shape;
    out.size = size;
    out.fill = vec4f(fill.rgb * fill.a, fill.a);
    out.stroke = vec4f(stroke.rgb * stroke.a, stroke.a);
    out.stroke_width = stroke_width;
    return out;
}

// Inigo Quilez's equilateral triangle, pointing up (y down: apex at -r), with
// circumradius r about its centroid.
fn sd_triangle(q: vec2f, r: f32) -> f32 {
    let k = sqrt(3.0);
    let h = r * k * 0.5;
    var p = vec2f(abs(q.x) - h, -q.y + h / k);
    if (p.x + k * p.y > 0.0) {
        p = vec2f(p.x - k * p.y, -k * p.x - p.y) / 2.0;
    }
    p.x = p.x - clamp(p.x, -2.0 * h, 0.0);
    return -length(p) * sign(p.y);
}

// Inigo Quilez's five-pointed star, pointing up.
fn sd_star5(q: vec2f, r: f32, rf: f32) -> f32 {
    let k1 = vec2f(0.809016994375, -0.587785252292);
    let k2 = vec2f(-k1.x, k1.y);
    var p = vec2f(abs(q.x), -q.y);
    p = p - 2.0 * max(dot(k1, p), 0.0) * k1;
    p = p - 2.0 * max(dot(k2, p), 0.0) * k2;
    p.x = abs(p.x);
    p.y = p.y - r;
    let ba = rf * vec2f(-k1.y, k1.x) - vec2f(0.0, 1.0);
    let h = clamp(dot(p, ba) / dot(ba, ba), 0.0, r);
    return length(p - ba * h) * sign(p.y * ba.x - p.x * ba.y);
}

@fragment
fn fs_marker(in: MarkerOut) -> @location(0) vec4f {
    var dist: f32;
    if (in.shape == 1u) {
        dist = sd_triangle(in.local, in.size);
    } else if (in.shape == 2u) {
        dist = sd_star5(in.local, in.size, 0.42);
    } else {
        dist = length(in.local) - in.size;
    }
    // Coverage over one physical pixel at each edge.
    let outer = clamp(0.5 - (dist - in.stroke_width) * g.dpr, 0.0, 1.0);
    let inner = clamp(0.5 - dist * g.dpr, 0.0, 1.0);
    let body = in.fill * inner;
    var c = body;
    if (in.stroke_width > 0.0) {
        // The stroke straddles the outside of the shape; the fill shows within.
        c = in.stroke * (outer - inner) + body;
    }
    return finish(c * d.opacity);
}
