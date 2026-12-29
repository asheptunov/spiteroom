// Packed by ExposurePreview::prepare and float_sharpen::preview.
// Use arrays for the tightly packed triples, since vec3 would add padding.
struct Look {
    matrix: array<f32, 9>,
    knee: f32,
    softness: f32,
    chroma: f32,
    by_luma: array<f32, 4>,
    width: f32,
    height: f32,
    inner_radius: f32,
    outer_radius: f32,
    amount: f32,
    texture_gain: f32,
    room: f32,
    light_limit: f32,
    dark_limit: f32,
    shadow: f32,
    local_squared: f32,
    color_share: f32,
    strength: array<vec2f, 9>,
    // Two odd-length normalized Gaussian kernels followed by the tone curve.
    values: array<f32>,
}

// No dispatch reads neighboring values in a field it also writes.
struct Pixel {
    rgb: vec3f,
    y: f32,
    row: f32,
    blurred: f32,
    square: f32,
    around_row: f32,
}

@group(0) @binding(0) var<storage, read> camera: array<f32>;
@group(0) @binding(1) var<storage, read> look: Look;
@group(0) @binding(2) var<uniform> gain: f32;
@group(0) @binding(3) var<storage, read_write> rgba: array<u32>;
@group(0) @binding(4) var<storage, read_write> work: array<Pixel>;

fn row(i: u32, rgb: vec3f) -> f32 {
    return rgb.r * look.matrix[i] + rgb.g * look.matrix[i+1u] + rgb.b * look.matrix[i+2u];
}

fn luma(rgb: vec3f) -> f32 {
    return rgb.r * 0.2126 + rgb.g * 0.7152 + rgb.b * 0.0722;
}

fn tone(value: f32) -> f32 {
    let first = 2u * (u32(look.inner_radius + look.outer_radius) + 1u);
    let last = arrayLength(&look.values) - first - 1u;
    let index = u32(clamp(value, 0.0, 1.0) * f32(last) + 0.5);
    return look.values[first + index];
}

@compute @workgroup_size(64)
fn expose(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&rgba) { return; }
    let i = id.x * 3u;
    let cam = vec3f(camera[i], camera[i+1u], camera[i+2u]) * gain;
    let linear = vec3f(row(0u, cam), row(3u, cam), row(6u, cam));

    // Per-channel shoulder and Camera white transition before tone.
    let delta = max(linear - vec3f(look.knee), vec3f(0.0));
    let rolled = min(linear, vec3f(look.knee)) + delta / (vec3f(1.0) + look.softness * delta);
    let excess = max(max(rolled.r, max(rolled.g, rolled.b)) - 1.0, 0.0);
    let wash = excess / (excess + 0.08);
    let v = clamp(rolled, vec3f(0.0), vec3f(1.0));
    let gamma = select(pow(v, vec3f(1.0 / 2.4)) * 1.055 - vec3f(0.055),
                       v * 12.92, v <= vec3f(0.0031308));
    let display = gamma + (vec3f(1.0) - gamma) * (wash * wash);
    let rgb = vec3f(tone(display.r), tone(display.g), tone(display.b));

    let y = luma(rgb);
    let t = clamp(y * 3.0, 0.0, 2.999);
    let a = u32(t);
    let factor = look.chroma * mix(look.by_luma[a], look.by_luma[a+1u], fract(t));
    let color = clamp(vec3f(y) + (rgb - vec3f(y)) * max(0.0, factor), vec3f(0.), vec3f(1.));
    if look.amount == 0.0 {
        rgba[id.x] = pack4x8unorm(vec4f(color, 1.0));
        return;
    }
    work[id.x].rgb = color;
    work[id.x].y = luma(color);
}

// Mirror blur.rs at image boundaries, even for one-pixel-wide crops.
fn tap(i: u32, offset: i32, vertical: bool) -> u32 {
    let width = u32(look.width);
    let col = i % width;
    let line = i / width;
    if vertical {
        return u32(clamp(i32(line) + offset, 0, i32(look.height) - 1)) * width + col;
    }
    return line * width + u32(clamp(i32(col) + offset, 0, i32(width) - 1));
}

@compute @workgroup_size(64)
fn horizontal(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&rgba) { return; }
    let r = i32(look.inner_radius);
    var sum = 0.0;
    for (var k = -r; k <= r; k++) {
        sum += work[tap(id.x, k, false)].y * look.values[u32(k + r)];
    }
    work[id.x].row = sum;
}

@compute @workgroup_size(64)
fn vertical(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&rgba) { return; }
    let r = i32(look.inner_radius);
    var sum = 0.0;
    for (var k = -r; k <= r; k++) {
        sum += work[tap(id.x, k, true)].row * look.values[u32(k + r)];
    }
    work[id.x].blurred = sum;
    let high = work[id.x].y - sum;
    work[id.x].square = high * high;
}

fn around(i: u32, along_y: bool) -> f32 {
    let start = 2u * u32(look.inner_radius) + 1u;
    let r = i32(look.outer_radius);
    var sum = 0.0;
    for (var k = -r; k <= r; k++) {
        let j = tap(i, k, along_y);
        var sample_value: f32;
        if along_y {
            sample_value = work[j].around_row;
        } else {
            sample_value = work[j].square;
        }
        sum += sample_value * look.values[start + u32(k + r)];
    }
    return sum;
}

@compute @workgroup_size(64)
fn neighborhood(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&rgba) { return; }
    work[id.x].around_row = around(id.x, false);
}

fn strength(value: f32) -> f32 {
    var i = 1u;
    while i < 8u && look.strength[i].x < value { i++; }
    let a = look.strength[i-1u];
    let b = look.strength[i];
    return a.y + (b.y - a.y) * clamp((value - a.x) / (b.x - a.x), 0., 1.);
}

// Precision response from float_sharpen_response.rs, before quantization.
@compute @workgroup_size(64)
fn sharpen(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&rgba) { return; }
    if look.amount == 0.0 { return; }
    let pixel = work[id.x];
    let high = pixel.y - pixel.blurred;
    var color = pixel.rgb;
    if abs(high) >= 1e-6 {
        let dark = look.dark_limit * clamp(pixel.blurred / look.shadow, 0.05, 1.);
        let limit = select(dark, look.light_limit, high > 0.);
        let over = pixel.square / (limit * limit)
            + pixel.square / (look.local_squared * around(id.x, true) + 1e-9);
        let d = look.amount * strength(pixel.blurred) * look.texture_gain * high
            / sqrt(1. + over / look.room);
        let scale = max(0., (pixel.y + d) / max(pixel.y, 1e-4));
        let factor = 1. + look.color_share * (scale - 1.);
        color = color * factor + vec3f((1. - look.color_share) * d);
    }
    rgba[id.x] = pack4x8unorm(vec4f(color, 1.));
}
