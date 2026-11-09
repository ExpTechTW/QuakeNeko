// Instanced anti-aliased line segments (capsules) in absolute physical pixels.
//
// Each instance expands to a quad around its segment, padded by the half
// width plus one pixel of feather. The fragment shader computes the distance
// to the segment and turns it into coverage, so strokes of any width (even
// sub-pixel) are crisp and smooth. Colours are premultiplied sRGB bytes, as
// in egui; with an sRGB framebuffer they are linearised like egui does.

struct Globals {
    screen_px: vec2<f32>,
    srgb_target: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> g: Globals;

struct Instance {
    @location(0) p0: vec2<f32>,
    @location(1) p1: vec2<f32>,
    @location(2) clip_y: vec2<f32>,
    @location(3) half_width: f32,
    @location(4) color: u32,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) a: vec2<f32>,
    @location(1) @interpolate(flat) b: vec2<f32>,
    @location(2) @interpolate(flat) clip_y: vec2<f32>,
    @location(3) @interpolate(flat) half_width: f32,
    @location(4) @interpolate(flat) color: vec4<f32>,
};

fn unpack_color(c: u32) -> vec4<f32> {
    return vec4<f32>(
        f32(c & 255u),
        f32((c >> 8u) & 255u),
        f32((c >> 16u) & 255u),
        f32((c >> 24u) & 255u),
    ) / 255.0;
}

fn linear_from_gamma_rgb(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VsOut {
    let d = inst.p1 - inst.p0;
    let len = length(d);
    var dir = vec2<f32>(0.0, 1.0);
    if (len > 1e-6) {
        dir = d / len;
    }
    let n = vec2<f32>(-dir.y, dir.x);
    let e = max(inst.half_width, 0.0) + 1.0;
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[vi % 6u];
    let base = select(inst.p0 - dir * e, inst.p1 + dir * e, c.x > 0.5);
    let p = base + n * (c.y * e);
    var out: VsOut;
    out.pos = vec4<f32>(p.x / g.screen_px.x * 2.0 - 1.0, 1.0 - p.y / g.screen_px.y * 2.0, 0.0, 1.0);
    out.a = inst.p0;
    out.b = inst.p1;
    out.clip_y = inst.clip_y;
    out.half_width = max(inst.half_width, 0.0);
    out.color = unpack_color(inst.color);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    let pa = p - in.a;
    let ba = in.b - in.a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-12), 0.0, 1.0);
    let dist = length(pa - ba * h);
    var cov = clamp(in.half_width + 0.5 - dist, 0.0, 1.0);
    cov = cov * clamp(p.y - in.clip_y.x + 0.5, 0.0, 1.0) * clamp(in.clip_y.y - p.y + 0.5, 0.0, 1.0);
    if (cov <= 0.0) {
        discard;
    }
    let c = in.color * cov;
    if (g.srgb_target == 1u) {
        return vec4<f32>(linear_from_gamma_rgb(c.rgb), c.a);
    }
    return c;
}
