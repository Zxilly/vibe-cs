// Shared depth reconstruction and D_INFERNO_ENVIRONMENT material response.
// The native world shader consumes the fuel and scorch masks before lighting.
// Here we approximate the nonmetal albedo change on the lit HDR receiver.

struct FireFrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,          // xyz = eye world pos, w = time_sec
    depth_params: vec4<f32>,     // x = z_near, y = z_far, z = soft_depth_enabled, w = has_smoke_moments
    viewport_rect: vec4<f32>,    // x = vp_x, y = vp_y, z = vp_w, w = vp_h
    clip_plane: vec4<f32>,       // cutaway clip plane
    molotov_radiance: vec4<f32>, // x = warm_direct, y = warm_bloom, z = gas_direct, w = gas_bloom
    sprite_sun: vec4<f32>,       // xyz = spritecard per-vertex sun (no N.L)
    sprite_ambient: vec4<f32>,   // xyz = spritecard isotropic ambient, w = m_flDiffuseAmount
};

const INFERNO_MAX_SITES: u32 = 64u;

struct InfernoFieldUniforms {
    sites: array<vec4<f32>, INFERNO_MAX_SITES>, // Y-up positions and birth offsets in seconds
    params: vec4<f32>, // site count, fire age, lifecycle fade, unused
    box_min: vec4<f32>,
    box_max: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FireFrameUniforms;
@group(0) @binding(2) var fire_noise: texture_2d<f32>;
@group(1) @binding(2) var<uniform> field_u: InfernoFieldUniforms;

// materials/dev/fire.vtex_c repeats every 128 Source units on each projection.
fn sample_fire_noise(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec2<f32> {
    let angle = radians(37.0);
    let c = cos(angle);
    let s = sin(angle);
    let basis = mat2x2<f32>(vec2<f32>(c, s), vec2<f32>(-s, c)) * (1.0 / 128.0);
    return textureSampleGrad(fire_noise, linear_repeat, basis * p, basis * dx, basis * dy).rb;
}

fn eval_inferno_at_depth(uv: vec2<f32>, depth: f32) -> vec4<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let world_h = frame.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    let receiver = world_h.xyz / world_h.w;
    let source = vec3<f32>(receiver.x, -receiver.z, receiver.y);
    let dx = dpdx(source);
    let dy = dpdy(source);
    if (depth >= 0.9999 || dot(receiver, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0 ||
        any(receiver < field_u.box_min.xyz) || any(receiver > field_u.box_max.xyz)) {
        discard;
    }

    let site_count = min(u32(field_u.params.x + 0.5), INFERNO_MAX_SITES);
    let fire_age = field_u.params.y;
    let origin = field_u.sites[0].xyz;
    let vertical_scale = vec3<f32>(1.0, 2.0, 1.0);
    let ground_noise = sample_fire_noise(source.xy, dx.xy, dy.xy);
    var scorch_dist = 112.0;
    var slick = 0.0;
    for (var i = 0u; i < site_count; i++) {
        let site = field_u.sites[i];
        let age = fire_age - site.w;
        let distance = length((receiver - site.xyz) * vertical_scale);
        let grow = 1.0 - clamp(age / 6.0, 0.0, 1.0);
        let falloff = distance + max(7.0 - age, 0.0);
        let delay = max(grow * grow * grow, clamp(site.w - 5.5, 0.0, 1.0));
        scorch_dist = min(scorch_dist, falloff + 112.0 * delay);

        // Fuel spreads along the last quarter of the segment to each new site.
        if (age >= 0.0 && age < 5.0) {
            let late = clamp(site.w * (2.0 / 3.0), 0.0, 1.0);
            let duration = mix(0.6, 3.0, late);
            let t = 1.0 - clamp(age / duration, 0.0, 1.0);
            let remaining = t * t * t;
            let start = mix(site.xyz, origin, 0.75);
            let edge = (site.xyz - start) * (1.0 - remaining);
            let delta = receiver - start;
            let along = clamp(dot(delta, edge) / max(dot(edge, edge), 1e-4), 0.0, 1.0);
            let radial = length((delta - edge * along) * vec3<f32>(1.0, 4.0, 1.0));
            let fade = clamp((age - duration) * 0.5, 0.0, 1.0);
            let width = mix(0.05, 0.25, fade);
            let coverage = 1.0 - radial / 60.0 - remaining + (ground_noise.x - 0.5) * 0.25;
            let mask = smoothstep(-width, width, coverage);
            slick = max(slick, mask * (1.0 - fade) * mix(1.0, 0.4, late));
        }
    }
    if (scorch_dist >= 112.0 && slick == 0.0) {
        discard;
    }
    let first = 1.0 - clamp((fire_age - field_u.sites[0].w) / 6.0, 0.0, 1.0);
    let reach = max(120.0 * (1.0 - first * first * first), 1.0);
    let scorch = (1.0 - smoothstep(56.0, 112.0, scorch_dist)) *
        (1.0 - 0.5 * smoothstep(0.0, reach, length((receiver - origin) * vertical_scale)));

    // Estimate the surface basis from scene depth for the world's triplanar noise.
    let normal = abs(normalize(cross(dx, dy)));
    let powers = pow(normal, vec3<f32>(8.0));
    let weights = powers / dot(powers, vec3<f32>(1.0));
    let major = weights * step(vec3<f32>(0.15), weights);
    let planes = major / dot(major, vec3<f32>(1.0));
    var noise = planes.z * ground_noise;
    if (planes.x > 0.0) {
        noise += planes.x * sample_fire_noise(source.yz, dx.yz, dy.yz);
    }
    if (planes.y > 0.0) {
        noise += planes.y * sample_fire_noise(source.xz, dx.xz, dy.xz);
    }

    let wet = clamp(slick * mix(1.0, noise.x * 2.0, 0.175), 0.0, 1.0);
    let fuel = mix(vec3<f32>(1.0), vec3<f32>(0.75, 0.62, 0.28), wet * 0.5) * mix(1.0, 0.65, wet);
    let t = min(2.0 * scorch, 1.0);
    let charred = clamp(t + (noise.x - 0.5) * 0.7 * min(t * 4.0, 1.0), 0.0, 1.0);
    let heat = clamp(charred * 1.6 - 0.4, 0.0, 1.0) * mix(0.6, 1.0, smoothstep(0.4, 0.8, normal.z));
    let scorch_filter = mix(1.0, 0.6 * (0.5 + noise.y), heat) *
        mix(1.0, 0.2, max(2.0 * scorch - 1.0, 0.0) * heat);
    let loss = (vec3<f32>(1.0) - fuel * scorch_filter) * field_u.params.z;
    return vec4<f32>(loss, max(max(loss.r, loss.g), loss.b));
}
