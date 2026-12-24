// Directional depth for smoke_volume_depth, D_SMOKE_NEW_VISUALS.
// Draw the projected bounds in the same cascades as moving opaque geometry.
struct ShadowPass {
    light_view_proj: mat4x4f,
    clip_plane: vec4f,
    light_dir_flags: vec4f,
}

@group(1) @binding(0) var<uniform> light: ShadowPass;

const HE_CORE_RADIUS: f32 = 200.0;
const HE_FEATHER_RADIUS: f32 = 240.0;
const HE_INFLUENCE_RADIUS: f32 = 250.0;
const HE_RESIDUAL_DENSITY: f32 = 0.02;

struct ShadowRay {
    @builtin(position) position: vec4f,
    @location(0) origin: vec3f,
    @location(1) @interpolate(flat) slot: u32,
}

@vertex
fn vs_sun(@builtin(vertex_index) vertex: u32, @builtin(instance_index) slot: u32) -> ShadowRay {
    let cloud = scene.clouds[slot];
    let center = (cloud.aabb_min.xyz + cloud.aabb_max.xyz) * 0.5;
    let ext = (cloud.aabb_max.xyz - cloud.aabb_min.xyz) * 0.5;
    let clip = (light.light_view_proj * vec4f(center, 1.0)).xyz;
    let axes = transpose(light.light_view_proj);
    let dx = axes[0].xyz;
    let dy = axes[1].xyz;
    let dz = axes[2].xyz;
    let size = vec2f(dot(ext, abs(dx)), dot(ext, abs(dy)));
    let corner = vec2f(f32(vertex & 1u), f32(vertex >> 1u)) * 2.0 - 1.0;
    let xy = clamp(clip.xy + corner * size, vec2f(-1.0), vec2f(1.0));
    // The three rows of this orthographic light projection are orthogonal.
    let origin = center + dx * ((xy.x - clip.x) / dot(dx, dx))
                        + dy * ((xy.y - clip.y) / dot(dy, dy))
                        - dz * (clip.z / dot(dz, dz));
    return ShadowRay(vec4f(xy, 0.0, 1.0), origin, slot);
}

fn shadow_core(c: SmokeCloudGpu, uvw: vec3f) -> f32 {
    let data = textureSampleLevel(smoke_atlas_3d, linear_clamp, cloud_atlas_uvw(c.origin_slot.w, uvw), 0.0);
    return 3.0 * mix(data.b, data.a, c.aabb_min.w);
}

fn shadow_density(uvw: vec3f, core: f32, time: f32, erosion: f32) -> f32 {
    let q = low_noise_position((uvw - 0.5) * 7.0, time);
    let coord = (abs(q * 3.0) - smoke_noise_drift(time)) * 0.07;
    let rg = textureSampleLevel(smoke_noise_3d, linear_repeat, coord, 0.0).rg;
    let noise = dot(rg, vec2f(1.0, 0.9)) * (1.1 * 4.6);
    return (2.0 * core + saturate(noise) - 0.9) * saturate(saturate(noise - erosion) + 0.2);
}

// The depth pass carves HE at the selected light-space hit. Bullet tunnels
// contribute to view rays only. They do not modify the directional depth.
fn blast_keep(point: vec3f, age: f32) -> f32 {
    var p = point;
    var keep = 1.0;
    for (var i = 0u; i < MAX_BLAST_HOLES; i++) {
        let hole = scene.blasts[i];
        if (hole.pos_radius.w == 0.0) { break; }
        let dt = hole.params.y;
        if (dt >= age - 0.4) { continue; }
        let d = distance(p, hole.pos_radius.xyz);
        if (d >= HE_INFLUENCE_RADIUS) { continue; }
        let flash = pow(1.0 - smoothstep(0.0, 2.0, dt), 128.0);
        let pull = (1.0 - smoothstep(100.0, HE_INFLUENCE_RADIUS, d))
            * step(dt * 1250.0, d) * (1.0 - flash);
        p = mix(p, hole.pos_radius.xyz, vec3f(pull));
        keep = min(keep, smoothstep(HE_CORE_RADIUS, HE_FEATHER_RADIUS, d + flash * HE_INFLUENCE_RADIUS)
            + pow(smoothstep(0.5, 5.0, dt), 1.8));
    }
    return mix(HE_RESIDUAL_DENSITY, 1.0, keep);
}

@fragment
fn fs_sun(ray: ShadowRay) -> @builtin(frag_depth) f32 {
    let c = scene.clouds[ray.slot];
    let direction = -light.light_dir_flags.xyz;
    let safe = select(direction, vec3f(1e-5), direction == vec3f(0.0));
    let hit = intersect_aabb(ray.origin, 1.0 / safe, c.aabb_min.xyz, c.aabb_max.xyz);
    let entry = max(hit.x, 0.0);
    if (entry >= hit.y) { discard; }

    let pixel = vec2u(ray.position.xy) % textureDimensions(blue_noise);
    let random = fract(textureLoad(blue_noise, vec2i(pixel), 0).rgb);
    // The sun pass reaches full density in a second. The longer view
    // dissolve would let sunshine through a fully formed networked plume.
    let fade = select(c.light_flags.z,
        min(saturate(c.state.x), smoothstep(0.25, 1.0, c.aabb_max.w)),
        c.light_flags.y > 0.5);
    let scale = saturate(fade * 2.0);
    let offset = world_to_source(ray.origin + direction * entry - c.origin_slot.xyz);
    let relative = offset * select(1.0, 2.0 - scale, c.state.x <= 1.0);
    let start = clamp((relative + 320.0 + random * 2.0) * 0.05, vec3f(0.0), vec3f(31.0));
    let dir = world_to_source(direction);
    let stride = 1.0 / max(abs(dir), vec3f(1e-5));
    let side = step(vec3f(0.0), dir) - fract(start);
    let first = select(side * sign(dir), vec3f(hit.y - entry), dir == vec3f(0.0)) * stride;
    let time = c.state.w * 1.5;
    let erosion = (1.0 - pow(fade, 0.15)) * 8.0;
    let growth = select(1.0, mix(1.5, 1.0, scale), c.state.x <= 1.5);

    // The new volume advances all three cell faces together, skipping the
    // entry and the first two intersections. The first face tests index 2.
    var depth = -1.0;
    for (var i = 2; i < 15; i++) {
        let dist = first + stride * f32(i);
        let pos = start + dir * min(dist.x, min(dist.y, dist.z));
        let uvw = (pos / 32.0 - 0.5) * growth + 0.5;
        if (any(abs(uvw - 0.5) > vec3f(0.5))) { break; }
        let core = shadow_core(c, uvw);
        if (core <= 0.05) { continue; }

        var sum = shadow_density(uvw, core, time, erosion);
        var blocker = start;
        var found = false;
        for (var tap = 1; tap <= 3; tap++) {
            let sample_pos = pos + dir * (1.5 * f32(tap));
            let sample_uv = sample_pos / 32.0;
            if (any(abs(sample_uv - 0.5) > vec3f(0.5))) { break; }
            sum += shadow_density(sample_uv, shadow_core(c, sample_uv), time, erosion);
            if (!found && sum > 0.05) {
                blocker = sample_pos;
                found = true;
            }
        }
        if (sum <= 0.0) { break; }

        let src = (blocker - 16.0) * 20.0 - 5.0 * dir;
        let point = c.origin_slot.xyz + vec3f(src.x, src.z, -src.y);
        let strength = (saturate(sum) + 0.3) * saturate(fade * 3.0) * blast_keep(point, c.state.x);
        let alpha = mix(strength, saturate((strength - 0.7) * 10.0), fade);
        if (2.0 * alpha - 1.5 + fract(random.y + 0.618034 * c.state.w) < 0.0) { break; }
        let jitter = (random - 0.5) * 8.0;
        let world = point + vec3f(jitter.x, jitter.z, -jitter.y);
        let clip = light.light_view_proj * vec4f(world, 1.0);
        depth = saturate(clip.z - 0.0004);
        break;
    }
    // FXC requires an explicit SV_Depth return even when the miss discards.
    if (depth < 0.0) { discard; }
    return depth;
}
