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

struct ResolveOut {
    @location(0) hdr_color: vec4<f32>,
    @location(1) smoke_mask: vec4<f32>,
};

@fragment
fn fs_main(in: VsOut) -> ResolveOut {
    if (resolve.depth.w < 0.5) {
        discard;
    }

    let full_dims = vec2<i32>(i32(max(resolve.dims.x, 1.0)), i32(max(resolve.dims.y, 1.0)));
    let half_dims = vec2<i32>(i32(max(resolve.dims.z, 1.0)), i32(max(resolve.dims.w, 1.0)));
    let full_pix = clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), full_dims - vec2<i32>(1));

    let z_near = max(resolve.depth.x, 0.5);
    let z_far = max(resolve.depth.y, z_near + 10.0);
    let raw_d = textureLoad(scene_depth, full_pix, 0);
    let dst_z = select(linearize_depth(raw_d, z_near, z_far), z_far, raw_d >= 0.9999);
    let dst_metric = bilateral_metric(dst_z, z_near, z_far);

    // Map full-res pixel center into half-res continuous coordinates.
    let half_pos = (vec2<f32>(full_pix) + 0.5) * 0.5 - 0.5;
    let base = vec2<i32>(floor(half_pos));
    let f = clamp(half_pos - vec2<f32>(base), vec2<f32>(0.0), vec2<f32>(1.0));

    // Matches `08e0becc:smokeResolveShader.ts`: `sigmaBase = 0.0009`, `sigmaNearStart = 0.9`,
    // `sigmaNearSpan = 0.1`, `sigmaNearDrop = 0.00084`.
    let near_t = clamp((dst_metric - 0.9) / 0.1, 0.0, 1.0);
    let sigma = max(0.0009 - near_t * 0.00084, 0.00006);
    let inv_2sigma2 = 1.0 / (2.0 * sigma * sigma);

    var accum_color: vec4<f32> = vec4<f32>(0.0);
    var total_weight: f32 = 0.0;
    var any_smoke: bool = false;
    var all_behind_smoke: bool = true;
    var any_in_front: bool = false;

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

    var cols: array<vec4<f32>, 4>;
    var moms: array<vec4<f32>, 4>;
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let tap = clamp(base + offsets[i], vec2<i32>(0), half_dims - vec2<i32>(1));
        cols[i] = textureLoad(half_color, tap, 0);
        moms[i] = textureLoad(half_depth_moments, tap, 0);
        if (moms[i].w > 0.001) {
            any_smoke = true;
            if (dst_z < moms[i].y - 2.0) {
                all_behind_smoke = false;
            }
            if (dst_z <= moms[i].z + 1.0) {
                any_in_front = true;
            }
        } else {
            all_behind_smoke = false;
        }
    }

    if (!any_smoke) {
        discard;
    }

    // Fast path matching `smokeResolveShader.ts`: when every tap carries smoke and the full-res
    // surface lies strictly behind all smoke exit bounds (walls, crates, players, or sky behind
    // the cloud), depth discontinuities behind the cloud cannot affect smoke occlusion.
    if (all_behind_smoke) {
        let resolved = cols[0] * bweights[0]
            + cols[1] * bweights[1]
            + cols[2] * bweights[2]
            + cols[3] * bweights[3];
        if (resolved.a <= 0.0005) {
            discard;
        }
        return ResolveOut(resolved, vec4<f32>(clamp(resolved.a, 0.0, 1.0), 0.0, 0.0, 1.0));
    }

    var nearest_compat: vec4<f32> = vec4<f32>(0.0);
    var nearest_err: f32 = 1e9;
    var found_compat: bool = false;

    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let col = cols[i];
        let mom = moms[i];
        let tap_z = mom.x;
        let exit_z = mom.y;
        let enter_z = mom.z;
        let has_tap_smoke = mom.w > 0.001;

        if (has_tap_smoke) {
            // Pixel is completely in front of this tap's smoke slab -> reject to keep foreground sharp.
            if (dst_z <= enter_z + 1.0) {
                continue;
            }
            // Pixel is completely behind this tap's smoke slab -> fully compatible regardless of
            // background depth differences (prevents see-through player/wall silhouettes behind smoke).
            if (dst_z >= exit_z - 2.0) {
                let w = bweights[i];
                accum_color = accum_color + col * w;
                total_weight = total_weight + w;
                if (0.0 < nearest_err) {
                    nearest_err = 0.0;
                    nearest_compat = col;
                    found_compat = true;
                }
                continue;
            }
            // Pixel lies inside the smoke depth slab [enter_z, exit_z]: modulate smoothly by depth
            // compatibility and partial slab penetration when the half-res ray marched deeper.
            let tap_metric = bilateral_metric(tap_z, z_near, z_far);
            let rel_err = abs(dst_metric - tap_metric) / max(dst_metric, 0.02);
            let w_depth = exp(-rel_err * rel_err * inv_2sigma2);
            let slab = max(exit_z - enter_z, 8.0);
            let frac = clamp((dst_z - enter_z) / slab, 0.0, 1.0);
            let scaled_col = select(col, col * frac, tap_z > dst_z + 6.0);
            let w = bweights[i] * max(w_depth, 0.08 * frac);
            accum_color = accum_color + scaled_col * w;
            total_weight = total_weight + w;
            if (rel_err < nearest_err) {
                nearest_err = rel_err;
                nearest_compat = scaled_col;
                found_compat = true;
            }
        } else {
            // Empty tap (no smoke): only blend at true outer cloud edges, never letting a
            // foreground-occluded empty tap punch through smoke over a background pixel.
            let tap_metric = bilateral_metric(tap_z, z_near, z_far);
            let rel_err = abs(dst_metric - tap_metric) / max(dst_metric, 0.02);
            let w_depth = exp(-rel_err * rel_err * inv_2sigma2);
            let w = bweights[i] * w_depth;
            total_weight = total_weight + w;
            if (!any_in_front && rel_err < nearest_err) {
                nearest_err = rel_err;
                nearest_compat = col;
                found_compat = true;
            }
        }
    }

    var resolved: vec4<f32>;
    if (total_weight > 1e-4) {
        resolved = accum_color / total_weight;
    } else if (found_compat) {
        resolved = nearest_compat;
    } else {
        discard;
    }

    if (resolved.a <= 0.0005) {
        discard;
    }
    return ResolveOut(resolved, vec4<f32>(clamp(resolved.a, 0.0, 1.0), 0.0, 0.0, 1.0));
}
