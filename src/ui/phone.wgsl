struct Scene {
    body: vec4f,
    screen: vec4f,
    corners: vec2f,
    video: vec2f,
    turns: u32,
    format: u32,
    full_range: u32,
    samples: u32,
    brightness: f32,
    scale: f32,
    backdrop: f32,
    unused: f32,
}

@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var plane_y: texture_2d<f32>;
@group(0) @binding(2) var plane_u: texture_2d<f32>;
@group(0) @binding(3) var plane_v: texture_2d<f32>;
@group(0) @binding(4) var smooth_sampler: sampler;

@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i32(i & 1u) * 4 - 1), f32(i32(i >> 1u) * 4 - 1), 0.0, 1.0);
}

fn rounded_box(p: vec2f, half_size: vec2f, corner: f32) -> f32 {
    let q = abs(p) - half_size + corner;
    let outside = max(q, vec2f(0.0));
    let power = 2.4;
    let curve = pow(pow(outside.x, power) + pow(outside.y, power), 1.0 / power);
    return curve + min(max(q.x, q.y), 0.0) - corner;
}

fn turn(p: vec2f) -> vec2f {
    switch scene.turns {
        case 1u: { return vec2f(p.y, 1.0 - p.x); }
        case 2u: { return vec2f(1.0 - p.x, 1.0 - p.y); }
        case 3u: { return vec2f(1.0 - p.y, p.x); }
        default: { return p; }
    }
}

fn video_at(uv: vec2f) -> vec3f {
    var y = textureSampleLevel(plane_y, smooth_sampler, uv, 0.0).r;
    let chroma_uv = uv + vec2f(0.5 / scene.video.x, 0.0);
    var c = textureSampleLevel(plane_u, smooth_sampler, chroma_uv, 0.0).rg;
    if scene.format == 2u {
        c.y = textureSampleLevel(plane_v, smooth_sampler, chroma_uv, 0.0).r;
    }
    c -= 128.0 / 255.0;
    if scene.full_range == 0u {
        y = (y - 16.0 / 255.0) * (255.0 / 219.0);
        c *= 255.0 / 224.0;
    }
    return vec3f(y + 1.5748 * c.y, y - 0.1873 * c.x - 0.4681 * c.y, y + 1.8556 * c.x);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let p = position.xy;
    let to_body = rounded_box(p - scene.body.xy, scene.body.zw, scene.corners.x);
    let to_screen = rounded_box(p - scene.screen.xy, scene.screen.zw, scene.corners.y);
    let body = clamp(0.5 - to_body, 0.0, 1.0);
    let glass = clamp(0.5 - to_screen, 0.0, 1.0);

    let rim = smoothstep(-2.6 * scene.scale, -0.6 * scene.scale, to_body);
    var color = mix(vec3f(0.016), vec3f(0.27, 0.27, 0.29), rim);

    if glass > 0.0 {
        var picture = vec3f(0.07, 0.07, 0.078);
        if scene.format != 0u {
            picture = vec3f(0.0);
            for (var i = 0u; i < scene.samples; i++) {
                for (var j = 0u; j < scene.samples; j++) {
                    let within = (vec2f(f32(i), f32(j)) + 0.5) / f32(scene.samples) - 0.5;
                    let uv = (p + within - scene.screen.xy) / (scene.screen.zw * 2.0) + 0.5;
                    picture += video_at(turn(clamp(uv, vec2f(0.0), vec2f(1.0))));
                }
            }
            picture /= f32(scene.samples * scene.samples);
        }
        color = mix(color, clamp(picture, vec3f(0.0), vec3f(1.0)) * scene.brightness, glass);
    }
    return vec4f(color * body, max(body, scene.backdrop));
}
