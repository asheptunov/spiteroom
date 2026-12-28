// The probe uses storage buffers of tightly packed floats, including RGB
// triples. An array of vec3 would read every fourth float as padding.
@group(0) @binding(0) var<storage, read> camera: array<f32>;
@group(0) @binding(1) var<storage, read> look: array<f32>;
@group(0) @binding(2) var<uniform> gain: f32;
@group(0) @binding(3) var<storage, read_write> rgba: array<u32>;

fn row(i: u32, rgb: vec3f) -> f32 {
    return rgb.r * look[i] + rgb.g * look[i+1u] + rgb.b * look[i+2u];
}

fn tone(value: f32) -> f32 {
    let index = u32(clamp(value, 0.0, 1.0) * f32(arrayLength(&look) - 17u) + 0.5);
    return look[16u + index];
}

@compute @workgroup_size(64)
fn expose(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&rgba) { return; }
    let i = id.x * 3u;
    let cam = vec3f(camera[i], camera[i+1u], camera[i+2u]) * gain;
    let linear = vec3f(row(0u, cam), row(3u, cam), row(6u, cam));

    // Per-channel shoulder and Camera white transition before tone.
    let delta = max(linear - vec3f(look[9]), vec3f(0.0));
    let rolled = min(linear, vec3f(look[9])) + delta / (vec3f(1.0) + look[10] * delta);
    let excess = max(max(rolled.r, max(rolled.g, rolled.b)) - 1.0, 0.0);
    let wash = excess / (excess + 0.08);
    let v = clamp(rolled, vec3f(0.0), vec3f(1.0));
    let gamma = select(pow(v, vec3f(1.0 / 2.4)) * 1.055 - vec3f(0.055),
                       v * 12.92, v <= vec3f(0.0031308));
    let display = gamma + (vec3f(1.0) - gamma) * (wash * wash);
    let rgb = vec3f(tone(display.r), tone(display.g), tone(display.b));

    // Profile chroma gain around Rec. 709 luma.
    let y = dot(rgb, vec3f(0.2126, 0.7152, 0.0722));
    let t = clamp(y * 3.0, 0.0, 2.999);
    let a = 12u + u32(t);
    let factor = look[11] * mix(look[a], look[a+1u], fract(t));
    let color = vec3f(y) + (rgb - vec3f(y)) * max(0.0, factor);
    rgba[id.x] = pack4x8unorm(vec4f(color, 1.0));
}
