// Official CS2 `compute_tile_cullbits.cs` (core VPK CRC 0xb69043b5, SID 0, dyn 0).
// Verbatim port of Valve's 8x4 workgroup coarse AABB + per-tile conic & plane light/probe/decal
// bitmask culling compute shader.

struct TileCategory {
    out_base_word: u32,
    words_per_tile: u32,
    item_start: u32,
    item_end: u32,
};

struct TileCullParams {
    tile_count_x: u32,
    tile_count_y: u32,
    _pad0: u32,
    _pad1: u32,
    tile_step: vec2<f32>,
    tile_origin: vec2<f32>,
    group_offsets: vec4<u32>,
    categories: array<TileCategory, 3>,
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

@group(0) @binding(0) var<uniform> params: TileCullParams;
@group(0) @binding(1) var<storage, read> cull_items: array<CullItem>;
@group(0) @binding(2) var<storage, read> cull_planes: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> out_bits: array<u32>;

var<workgroup> group_mask: atomic<u32>;

@compute @workgroup_size(8, 4, 1)
fn main(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(global_invocation_id) gid: vec3<u32>,
) {
    let cat = select(
        u32(wg_id.z >= params.group_offsets.y),
        2u,
        wg_id.z >= params.group_offsets.z,
    );
    let word_idx = wg_id.z - params.group_offsets[cat];
    let tile_half = abs(params.tile_step) * 0.5;
    let tile_pos = vec2<f32>(gid.xy) * params.tile_step + params.tile_origin;

    let group_base = wg_id.xy * vec2<u32>(8u, 4u);
    let g0 = vec2<f32>(group_base) * params.tile_step + params.tile_origin;
    let g1 = vec2<f32>(group_base + vec2<u32>(7u, 3u)) * params.tile_step + params.tile_origin;
    let group_center = (g1 + g0) * 0.5;
    let group_half = abs(g1 - g0) * 0.5;

    let local_idx = lid.y * 8u + lid.x;
    if (lid.x == 0u && lid.y == 0u && lid.z == 0u) {
        atomicStore(&group_mask, 0u);
    }

    let cat_info = params.categories[cat];
    let item_base = cat_info.item_start + word_idx * 32u;
    let item_idx = item_base + local_idx;

    var coarse_bit = 0u;
    if (item_idx < cat_info.item_end) {
        let item = cull_items[item_idx];
        let expanded_min = item.bounds_min_xy - group_half;
        let expanded_max = item.bounds_max_xy + group_half;
        if (all(group_center >= expanded_min) && all(expanded_max >= group_center)) {
            coarse_bit = 1u << local_idx;
        }
    }

    workgroupBarrier();
    if (coarse_bit != 0u) {
        atomicOr(&group_mask, coarse_bit);
    }
    workgroupBarrier();

    var tile_mask = 0u;
    var bits = atomicLoad(&group_mask);
    while (bits != 0u) {
        let bit = countTrailingZeros(bits);
        bits = bits & (bits - 1u);
        let idx = item_base + bit;
        let item = cull_items[idx];

        var passed = true;
        if (item.conic_enabled != 0.0) {
            let x = tile_pos.x;
            let y = tile_pos.y;
            let ax = item.conic_a * x;
            let by = item.conic_b * y;
            let cx = item.conic_c * x;
            let q = ax * x + by * y + cx * y
                + item.conic_d * x + item.conic_e * y + item.conic_f
                + abs(2.0 * ax + item.conic_c * y + item.conic_d) * tile_half.x
                + abs(2.0 * by + cx + item.conic_e) * tile_half.y;
            passed = q >= 0.0;
        }

        if (passed) {
            for (var k = 0u; k < item.plane_count_0; k = k + 1u) {
                let pl = cull_planes[item.plane_offset + k];
                if (dot(pl.xy, tile_pos) + pl.z < 0.0) {
                    passed = false;
                    break;
                }
            }
        }

        if (passed) {
            let plane_base_1 = item.plane_offset + item.plane_count_0;
            for (var k = 0u; k < item.plane_count_1; k = k + 1u) {
                let pl = cull_planes[plane_base_1 + k];
                if (dot(pl.xy, tile_pos) + pl.z < 0.0) {
                    passed = false;
                    break;
                }
            }
        }

        if (passed) {
            tile_mask = tile_mask | (1u << bit);
        }
    }

    if (gid.x < params.tile_count_x && gid.y < params.tile_count_y) {
        let out_idx = cat_info.out_base_word
            + (gid.y * params.tile_count_x + gid.x) * cat_info.words_per_tile
            + word_idx;
        out_bits[out_idx] = tile_mask;
    }
}
