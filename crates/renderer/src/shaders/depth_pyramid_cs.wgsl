// Official CS2 GPU Hi-Z Depth Pyramid (`core/shaders_vulkan_dir.vpk` ->
// `depth_pyramid_cs_vulkan_50_cs.vcs`, CRC32 `c120ced0`, `D_REVERSE_DEPTH = 0`).
//
// Standard forward depth [0, 1] (near = 0, far = 1): every 2x2 mip reduction takes the
// conservative maximum depth (`max(max(d00, d01), max(d10, d11))`, vfx:100,141,174..349).
// For odd parent dimensions, the trailing row/column is conservatively included so no
// occludee can ever be falsely rejected.

@group(0) @binding(0) var depth_in_1x: texture_depth_2d;
@group(0) @binding(1) var depth_out_mip0: texture_storage_2d<r32float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_mip0_single(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(depth_out_mip0);
    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let src_dims = vec2<i32>(textureDimensions(depth_in_1x, 0));
    let base = vec2<i32>(gid.xy) * 2;
    let max_coord = src_dims - vec2<i32>(1);

    let d00 = textureLoad(depth_in_1x, clamp(base, vec2<i32>(0), max_coord), 0);
    let d10 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0);
    let d01 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0);
    let d11 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0);
    var m = max(max(d00, d01), max(d10, d11));

    // Conservative odd-edge reduction when parent width or height is odd.
    let odd_x = (src_dims.x & 1) != 0 && (i32(gid.x) == i32(dst_dims.x) - 1);
    let odd_y = (src_dims.y & 1) != 0 && (i32(gid.y) == i32(dst_dims.y) - 1);
    if (odd_x) {
        let d20 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(2, 0), vec2<i32>(0), max_coord), 0);
        let d21 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(2, 1), vec2<i32>(0), max_coord), 0);
        m = max(m, max(d20, d21));
    }
    if (odd_y) {
        let d02 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(0, 2), vec2<i32>(0), max_coord), 0);
        let d12 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(1, 2), vec2<i32>(0), max_coord), 0);
        m = max(m, max(d02, d12));
    }
    if (odd_x && odd_y) {
        let d22 = textureLoad(depth_in_1x, clamp(base + vec2<i32>(2, 2), vec2<i32>(0), max_coord), 0);
        m = max(m, d22);
    }

    textureStore(depth_out_mip0, vec2<i32>(gid.xy), vec4<f32>(m, 0.0, 0.0, 0.0));
}

@group(0) @binding(2) var depth_in_msaa: texture_depth_multisampled_2d;

fn max_msaa_texel(coord: vec2<i32>, sample_count: u32) -> f32 {
    var m = textureLoad(depth_in_msaa, coord, 0);
    for (var s: u32 = 1u; s < sample_count; s = s + 1u) {
        m = max(m, textureLoad(depth_in_msaa, coord, i32(s)));
    }
    return m;
}

@compute @workgroup_size(8, 8, 1)
fn cs_mip0_msaa(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(depth_out_mip0);
    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let src_dims = vec2<i32>(textureDimensions(depth_in_msaa));
    let samples = textureNumSamples(depth_in_msaa);
    let base = vec2<i32>(gid.xy) * 2;
    let max_coord = src_dims - vec2<i32>(1);

    let d00 = max_msaa_texel(clamp(base, vec2<i32>(0), max_coord), samples);
    let d10 = max_msaa_texel(clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord), samples);
    let d01 = max_msaa_texel(clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord), samples);
    let d11 = max_msaa_texel(clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord), samples);
    var m = max(max(d00, d01), max(d10, d11));

    let odd_x = (src_dims.x & 1) != 0 && (i32(gid.x) == i32(dst_dims.x) - 1);
    let odd_y = (src_dims.y & 1) != 0 && (i32(gid.y) == i32(dst_dims.y) - 1);
    if (odd_x) {
        let d20 = max_msaa_texel(clamp(base + vec2<i32>(2, 0), vec2<i32>(0), max_coord), samples);
        let d21 = max_msaa_texel(clamp(base + vec2<i32>(2, 1), vec2<i32>(0), max_coord), samples);
        m = max(m, max(d20, d21));
    }
    if (odd_y) {
        let d02 = max_msaa_texel(clamp(base + vec2<i32>(0, 2), vec2<i32>(0), max_coord), samples);
        let d12 = max_msaa_texel(clamp(base + vec2<i32>(1, 2), vec2<i32>(0), max_coord), samples);
        m = max(m, max(d02, d12));
    }
    if (odd_x && odd_y) {
        let d22 = max_msaa_texel(clamp(base + vec2<i32>(2, 2), vec2<i32>(0), max_coord), samples);
        m = max(m, d22);
    }

    textureStore(depth_out_mip0, vec2<i32>(gid.xy), vec4<f32>(m, 0.0, 0.0, 0.0));
}

@group(0) @binding(3) var prev_mip: texture_2d<f32>;

@compute @workgroup_size(8, 8, 1)
fn cs_downsample(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(depth_out_mip0);
    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let src_dims = vec2<i32>(textureDimensions(prev_mip, 0));
    let base = vec2<i32>(gid.xy) * 2;
    let max_coord = src_dims - vec2<i32>(1);

    let d00 = textureLoad(prev_mip, clamp(base, vec2<i32>(0), max_coord), 0).x;
    let d10 = textureLoad(prev_mip, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0).x;
    let d01 = textureLoad(prev_mip, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0).x;
    let d11 = textureLoad(prev_mip, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0).x;
    var m = max(max(d00, d01), max(d10, d11));

    let odd_x = (src_dims.x & 1) != 0 && (i32(gid.x) == i32(dst_dims.x) - 1);
    let odd_y = (src_dims.y & 1) != 0 && (i32(gid.y) == i32(dst_dims.y) - 1);
    if (odd_x) {
        let d20 = textureLoad(prev_mip, clamp(base + vec2<i32>(2, 0), vec2<i32>(0), max_coord), 0).x;
        let d21 = textureLoad(prev_mip, clamp(base + vec2<i32>(2, 1), vec2<i32>(0), max_coord), 0).x;
        m = max(m, max(d20, d21));
    }
    if (odd_y) {
        let d02 = textureLoad(prev_mip, clamp(base + vec2<i32>(0, 2), vec2<i32>(0), max_coord), 0).x;
        let d12 = textureLoad(prev_mip, clamp(base + vec2<i32>(1, 2), vec2<i32>(0), max_coord), 0).x;
        m = max(m, max(d02, d12));
    }
    if (odd_x && odd_y) {
        let d22 = textureLoad(prev_mip, clamp(base + vec2<i32>(2, 2), vec2<i32>(0), max_coord), 0).x;
        m = max(m, d22);
    }

    textureStore(depth_out_mip0, vec2<i32>(gid.xy), vec4<f32>(m, 0.0, 0.0, 0.0));
}
