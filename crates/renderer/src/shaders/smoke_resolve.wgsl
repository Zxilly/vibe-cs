// Full-resolution Depth-Aware Bilateral Upsample & Composite pass for Volumetric Smoke.
//
// Reads the half-resolution smoke raymarch radiance (`half_color`) and depth/moments
// (`half_depth_moments`) alongside the full-resolution scene `Depth32Float`, weights the
// 2x2 bilateral neighborhood by inverse-depth compatibility so foreground weapons/players
// have crisp silhouettes with zero smoke haloing, and composites premultiplied HDR onto
// the HDR scene render target.

struct ResolveUniforms {
    dims: vec4<f32>,   // x = full_w, y = full_h, z = half_w, w = half_h
    depth: vec4<f32>,  // x = z_near, y = z_far, z = bilateral_sigma, w = enabled
};

@group(0) @binding(0) var<uniform> resolve: ResolveUniforms;
@group(0) @binding(1) var half_color: texture_2d<f32>;
@group(0) @binding(2) var half_depth_moments: texture_2d<f32>;
@group(0) @binding(3) var scene_depth: texture_depth_2d;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    let p = positions[idx];
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn linearize_depth(raw_d: f32, z_near: f32, z_far: f32) -> f32 {
    let denom = max(z_far - raw_d * (z_far - z_near), 1e-4);
    return (z_near * z_far) / denom;
}

fn bilateral_metric(z: f32, z_near: f32, z_far: f32) -> f32 {
    let inv_near = 1.0 / max(z_near, 0.5);
    let inv_far = 1.0 / max(z_far, z_near + 10.0);
    let span = max(inv_near - inv_far, 1e-6);
    return clamp((inv_near - 1.0 / max(z, z_near)) / span, 0.0, 1.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (resolve.depth.w < 0.5) {
        discard;
    }

    let full_dims = vec2<i32>(i32(max(resolve.dims.x, 1.0)), i32(max(resolve.dims.y, 1.0)));
    let half_dims = vec2<i32>(i32(max(resolve.dims.z, 1.0)), i32(max(resolve.dims.w, 1.0)));
    let full_pix = clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), full_dims - vec2<i32>(1));

    let z_near = max(resolve.depth.x, 0.5);
    let z_far = max(resolve.depth.y, z_near + 10.0);
    let raw_d = textureLoad(scene_depth, full_pix, 0);
    let dst_z = linearize_depth(raw_d, z_near, z_far);
    let dst_metric = bilateral_metric(dst_z, z_near, z_far);

    // Map full-res pixel center into half-res continuous coordinates.
    let half_pos = (vec2<f32>(full_pix) + 0.5) * 0.5 - 0.5;
    let base = vec2<i32>(floor(half_pos));
    let f = clamp(half_pos - vec2<f32>(base), vec2<f32>(0.0), vec2<f32>(1.0));

    let sigma = max(resolve.depth.z, 0.0004);
    let inv_2sigma2 = 1.0 / (2.0 * sigma * sigma);

    var accum_color: vec4<f32> = vec4<f32>(0.0);
    var total_weight: f32 = 0.0;
    var nearest_color: vec4<f32> = vec4<f32>(0.0);
    var nearest_err: f32 = 1e9;

    let offsets = array<vec2<i32>, 4>(
        vec2<i32>(0, 0),
        vec2<i32>(1, 0),
        vec2<i32>(0, 1),
        vec2<i32>(1, 1),
    );
    let bweights = array<f32, 4>(
        (1.0 - f.x) * (1.0 - f.y),
        f.x * (1.0 - f.y),
        (1.0 - f.x) * f.y,
        f.x * f.y,
    );

    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let tap = clamp(base + offsets[i], vec2<i32>(0), half_dims - vec2<i32>(1));
        let col = textureLoad(half_color, tap, 0);
        let mom = textureLoad(half_depth_moments, tap, 0);
        let tap_z = mom.x;
        let tap_metric = bilateral_metric(tap_z, z_near, z_far);
        let rel_err = abs(dst_metric - tap_metric) / max(dst_metric, 0.02);

        // Moment-aware occlusion: `mom.z` (tau) tells how quickly the tap's smoke saturates. Dense
        // smoke concentrates its opacity near the front of the slab, so geometry in front of the mean
        // smoke depth is quickly rejected; thin smoke spreads deeper and fades more gently.
        let gap = max(mom.y - dst_z, 0.0);
        let spread = 12.0 + 96.0 / (1.0 + max(mom.z, 0.0));
        let behind_geo = mix(1.0, exp(-gap / spread), smoothstep(0.0, 0.05, mom.w));
        let w_depth = exp(-rel_err * rel_err * inv_2sigma2) * behind_geo;
        let w = bweights[i] * w_depth;

        accum_color = accum_color + col * w;
        total_weight = total_weight + w;

        if (rel_err < nearest_err) {
            nearest_err = rel_err;
            nearest_color = col;
        }
    }

    var resolved: vec4<f32>;
    if (total_weight > 1e-4) {
        resolved = accum_color / total_weight;
    } else {
        resolved = nearest_color;
    }

    if (resolved.a <= 0.0005) {
        discard;
    }
    return resolved;
}
