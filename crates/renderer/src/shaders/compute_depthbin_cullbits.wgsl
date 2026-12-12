// Official CS2 `compute_depthbin_cullbits.cs` (core VPK CRC 0x99275a4a, SID 0, dyn 0).
// Verbatim port of Valve's 32-wide depth-bin overlap bitmask compute shader.

struct DepthBinCategory {
    out_base_word: u32,
    words_per_bin: u32,
    item_start: u32,
    item_end: u32,
};

struct DepthBinCullParams {
    bin_count: u32,
    depth_step: f32,
    depth_pad: f32,
    depth_origin: f32,
    group_offsets: vec4<u32>,
    categories: array<DepthBinCategory, 3>,
};

// Matches Valve's 80-byte `g_CullItems` record (`_1935`).
struct CullItem {
    plane_offset: u32,
    flags: u32,
    plane_count_0: u32,
    plane_count_1: u32,
    bounds_min_xy: vec2<f32>,
    bounds_max_xy: vec2<f32>,
    depth_min: f32,
    depth_max: f32,
    _pad0: vec2<f32>,
    conic_a: f32,
    conic_b: f32,
    conic_c: f32,
    conic_d: f32,
    conic_e: f32,
    conic_f: f32,
    conic_enabled: f32,
    _pad1: f32,
};

@group(0) @binding(0) var<uniform> params: DepthBinCullParams;
@group(0) @binding(1) var<storage, read> cull_items: array<CullItem>;
@group(0) @binding(2) var<storage, read_write> out_bits: array<u32>;

@compute @workgroup_size(32, 1, 1)
fn main(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(global_invocation_id) gid: vec3<u32>,
) {
    if (gid.x >= params.bin_count) {
        return;
    }
    let cat = select(
        u32(wg_id.y >= params.group_offsets.y),
        2u,
        wg_id.y >= params.group_offsets.z,
    );
    let word_idx = wg_id.y - params.group_offsets[cat];
    let depth_lo = (params.depth_origin + f32(gid.x) * params.depth_step) - params.depth_pad;
    let depth_hi = (params.depth_origin + f32(gid.x + 1u) * params.depth_step) + params.depth_pad;

    let cat_info = params.categories[cat];
    let item_base = cat_info.item_start + word_idx * 32u;
    let item_end = min(cat_info.item_end, item_base + 32u);

    var mask = 0u;
    for (var i = item_base; i < item_end; i = i + 1u) {
        let item = cull_items[i];
        if (item.depth_min <= depth_hi && item.depth_max >= depth_lo) {
            mask = mask | (1u << (i - item_base));
        }
    }

    let out_idx = cat_info.out_base_word + gid.x * cat_info.words_per_bin + word_idx;
    out_bits[out_idx] = mask;
}
