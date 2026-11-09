// Spectrogram tile: a time × frequency grid of dB values (R32Float, one row
// per time step, one texel per frequency bin) mapped through a 256-entry
// colour-map LUT. Time rows are aligned to the shared time axis; frequency
// may be linear or logarithmic. Missing cells (stored as < -1e37) are not drawn.

struct U {
    rect: vec4<f32>,          // x0, y0, x1, y1 of the plot, physical px
    screen_px: vec2<f32>,
    row_at_x0: f32,           // global (fractional) row index at x0
    rows_per_px: f32,
    fmin: f32,                // displayed frequency range (bottom, top)
    fmax: f32,
    f0: f32,                  // centre frequency of bin 0
    df: f32,                  // bin spacing
    db_min: f32,
    db_max: f32,
    row0: f32,                // first global row held by this tile
    rows: f32,                // rows held by this tile
    n_freq: f32,
    log_freq: u32,
    bilinear: u32,
    srgb_target: u32,
    corner_px: f32,           // rounded-corner radius of the plot
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var data: texture_2d<f32>;
@group(0) @binding(2) var lut: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[vi % 6u];
    let p = vec2<f32>(mix(u.rect.x, u.rect.z, c.x), mix(u.rect.y, u.rect.w, c.y));
    var out: VsOut;
    out.pos = vec4<f32>(p.x / u.screen_px.x * 2.0 - 1.0, 1.0 - p.y / u.screen_px.y * 2.0, 0.0, 1.0);
    return out;
}

const NO_DATA: f32 = -1e37;

fn cell(bin: i32, row: i32) -> f32 {
    let nf = i32(u.n_freq);
    let nr = i32(u.rows);
    let b = clamp(bin, 0, nf - 1);
    let r = clamp(row, 0, nr - 1);
    return textureLoad(data, vec2<i32>(b, r), 0).r;
}

fn linear_from_gamma_rgb(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    // Rounded corners: discard outside the rounded plot rectangle.
    let half = 0.5 * vec2<f32>(u.rect.z - u.rect.x, u.rect.w - u.rect.y);
    let centre = 0.5 * vec2<f32>(u.rect.x + u.rect.z, u.rect.y + u.rect.w);
    let r = min(u.corner_px, min(half.x, half.y));
    let q = abs(p - centre) - half + vec2<f32>(r);
    if (length(max(q, vec2<f32>(0.0))) > r) {
        discard;
    }
    let row = u.row_at_x0 + (p.x - u.rect.x) * u.rows_per_px - u.row0;
    if (row < 0.0 || row >= u.rows) {
        discard;
    }
    let v = 1.0 - (p.y - u.rect.y) / max(u.rect.w - u.rect.y, 1.0);
    var f = u.fmin + v * (u.fmax - u.fmin);
    if (u.log_freq == 1u) {
        f = u.fmin * pow(u.fmax / u.fmin, v);
    }
    let bin = (f - u.f0) / u.df;
    if (bin < -0.5 || bin > u.n_freq - 0.5) {
        discard;
    }
    var db: f32;
    if (u.bilinear == 1u) {
        let tr = row - 0.5;
        let r0 = i32(floor(tr));
        let fr = tr - floor(tr);
        let b0 = i32(floor(bin));
        let fb = bin - floor(bin);
        let c00 = cell(b0, r0);
        let c10 = cell(b0 + 1, r0);
        let c01 = cell(b0, r0 + 1);
        let c11 = cell(b0 + 1, r0 + 1);
        if (min(min(c00, c10), min(c01, c11)) < NO_DATA) {
            db = cell(i32(round(bin)), i32(floor(row)));
        } else {
            db = mix(mix(c00, c10, fb), mix(c01, c11, fb), fr);
        }
    } else {
        db = cell(i32(round(bin)), i32(floor(row)));
    }
    if (db < NO_DATA) {
        discard;
    }
    let t = clamp((db - u.db_min) / max(u.db_max - u.db_min, 1e-6), 0.0, 1.0);
    let c = textureLoad(lut, vec2<i32>(i32(round(t * 255.0)), 0), 0);
    if (u.srgb_target == 1u) {
        return vec4<f32>(linear_from_gamma_rgb(c.rgb), 1.0);
    }
    return vec4<f32>(c.rgb, 1.0);
}
