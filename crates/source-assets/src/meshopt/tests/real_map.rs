use super::super::*;
use super::Decode;
use crate::{Kv3Value, Resource, decode_kv3};

const POSITION_FORMAT_RGB32_FLOAT: u64 = 6;

fn index(value: &Kv3Value, name: &str) -> usize {
    value.field(name).and_then(Kv3Value::index).expect(name)
}

fn array<'a>(value: &'a Kv3Value, name: &str) -> &'a [Kv3Value] {
    value.field(name).and_then(Kv3Value::array).expect(name)
}

fn flag(value: &Kv3Value, name: &str) -> bool {
    value.field(name).and_then(Kv3Value::boolean).expect(name)
}

fn bounds(value: &Kv3Value) -> [[f32; 3]; 2] {
    ["m_vMinBounds", "m_vMaxBounds"].map(|name| {
        value
            .field(name)
            .and_then(Kv3Value::vector::<3>)
            .expect(name)
    })
}

const EMPTY: [[f32; 3]; 2] = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];

fn grow(total: &mut [[f32; 3]; 2], point: [f32; 3]) {
    for (axis, value) in point.into_iter().enumerate() {
        total[0][axis] = total[0][axis].min(value);
        total[1][axis] = total[1][axis].max(value);
    }
}

/// Largest per-axis gap between computed and stored bounds, after
/// requiring the geometry to lie inside them.
fn compare(computed: [[f32; 3]; 2], stored: [[f32; 3]; 2], what: &str) -> f32 {
    let mut gap = 0.0_f32;
    for axis in 0..3 {
        assert!(
            computed[0][axis] >= stored[0][axis] - 0.01
                && computed[1][axis] <= stored[1][axis] + 0.01,
            "{what}: {computed:?} outside {stored:?}"
        );
        gap = gap
            .max((computed[0][axis] - stored[0][axis]).abs())
            .max((computed[1][axis] - stored[1][axis]).abs());
    }
    gap
}

struct Buffer {
    bytes: Vec<u8>,
    count: usize,
    size: usize,
    position: Option<usize>,
    compressed: bool,
}

#[derive(Debug, Default)]
struct Totals {
    models: usize,
    meshes: usize,
    vertex_blocks: usize,
    raw_vertex_blocks: usize,
    index_blocks: usize,
    raw_index_blocks: usize,
    encoded_bytes: usize,
    decoded_bytes: usize,
    largest_decoded: usize,
    vertices: usize,
    draw_calls: usize,
    draw_calls_with_bounds: usize,
    scene_objects: usize,
    indices_checked: usize,
    largest_draw_bounds_gap: f32,
    largest_object_bounds_gap: f32,
}

fn read_buffer(record: &Kv3Value, block: &[u8], vertex: bool, totals: &mut Totals) -> Buffer {
    let count = index(record, "m_nElementCount");
    let size = index(record, "m_nElementSizeInBytes");
    // Neither wrapping is used by this map; fail loudly if that changes.
    assert!(!flag(record, "m_bCompressedZSTD"));
    assert!(!flag(record, "m_bMeshoptIndexSequence"));
    let compressed = flag(record, "m_bMeshoptCompressed");
    let bytes = if compressed {
        let decode: Decode = if vertex {
            decode_meshopt_vertex_buffer
        } else {
            decode_meshopt_index_buffer
        };
        let decoded = decode(block, count, size).unwrap();
        totals.encoded_bytes += block.len();
        totals.decoded_bytes += decoded.len();
        totals.largest_decoded = totals.largest_decoded.max(decoded.len());
        decoded
    } else {
        block.to_vec()
    };
    assert_eq!(bytes.len(), count * size);
    *match (vertex, compressed) {
        (true, true) => &mut totals.vertex_blocks,
        (true, false) => &mut totals.raw_vertex_blocks,
        (false, true) => &mut totals.index_blocks,
        (false, false) => &mut totals.raw_index_blocks,
    } += 1;
    let mut position = None;
    if vertex {
        for input in array(record, "m_inputLayoutFields") {
            let semantic = input.field("m_pSemanticName").and_then(Kv3Value::string);
            if semantic.expect("semantic name") == "POSITION" {
                let format = input.field("m_Format").and_then(Kv3Value::unsigned);
                assert_eq!(format.expect("format"), POSITION_FORMAT_RGB32_FLOAT);
                position = Some(index(input, "m_nOffset"));
            }
        }
    }
    Buffer {
        bytes,
        count,
        size,
        position,
        compressed,
    }
}

fn point(buffer: &Buffer, vertex: usize) -> [f32; 3] {
    let at = vertex * buffer.size + buffer.position.unwrap();
    std::array::from_fn(|axis| {
        let start = at + axis * 4;
        f32::from_le_bytes(buffer.bytes[start..start + 4].try_into().unwrap())
    })
}

fn check_model(bytes: &[u8], name: &str, totals: &mut Totals) {
    let resource = Resource::parse(bytes).unwrap();
    let Some(control) = resource.unique(*b"CTRL").unwrap() else {
        return;
    };
    let control = decode_kv3(control.data).unwrap();
    if control.get("embedded_meshes").is_none() {
        return;
    }
    totals.models += 1;
    for mesh in array(&control, "embedded_meshes") {
        totals.meshes += 1;
        let mut buffers = |key: &str, vertex: bool| -> Vec<Buffer> {
            array(mesh, key)
                .iter()
                .map(|record| {
                    let block = resource.block(index(record, "m_nBlockIndex")).unwrap();
                    read_buffer(record, block, vertex, totals)
                })
                .collect()
        };
        let vertex_buffers = buffers("m_vertexBuffers", true);
        let index_buffers = buffers("m_indexBuffers", false);
        for buffer in vertex_buffers.iter().filter(|b| b.position.is_some()) {
            totals.vertices += buffer.count;
            for vertex in 0..buffer.count {
                assert!(
                    point(buffer, vertex).iter().all(|value| value.is_finite()),
                    "{name}: non-finite position"
                );
            }
        }
        let mut covered: Vec<Vec<bool>> = index_buffers
            .iter()
            .map(|buffer| vec![false; buffer.count])
            .collect();
        let data = resource.block(index(mesh, "m_nDataBlock")).unwrap();
        let data = decode_kv3(data).unwrap();
        for object in array(&data, "m_sceneObjects") {
            totals.scene_objects += 1;
            let draw_bounds = object
                .get("m_drawBounds")
                .map_or(&[][..], |value| value.array().expect("draw bounds"));
            let mut object_total = EMPTY;
            for (call_index, call) in array(object, "m_drawCalls").iter().enumerate() {
                totals.draw_calls += 1;
                let vertices = array(call, "m_vertexBuffers")
                    .iter()
                    .map(|binding| {
                        assert_eq!(index(binding, "m_nBindOffsetBytes"), 0);
                        &vertex_buffers[index(binding, "m_hBuffer")]
                    })
                    .find(|buffer| buffer.position.is_some())
                    .unwrap_or_else(|| panic!("{name}: draw call without POSITION"));
                let binding = call.field("m_indexBuffer").expect("index binding");
                assert_eq!(index(binding, "m_nBindOffsetBytes"), 0);
                let handle = index(binding, "m_hBuffer");
                let indices = &index_buffers[handle];
                let start = index(call, "m_nStartIndex");
                let count = index(call, "m_nIndexCount");
                let base = index(call, "m_nBaseVertex");
                let vertex_count = index(call, "m_nVertexCount");
                assert!(base + vertex_count <= vertices.count, "{name}");
                let mut total = EMPTY;
                for element in start..start + count {
                    let at = element * indices.size;
                    let mut wide = [0; 4];
                    wide[..indices.size].copy_from_slice(&indices.bytes[at..at + indices.size]);
                    let vertex = u32::from_le_bytes(wide) as usize;
                    assert!(
                        vertex < vertex_count,
                        "{name}: index {vertex} of {vertex_count} vertices (compressed {})",
                        indices.compressed
                    );
                    grow(&mut total, point(vertices, base + vertex));
                }
                covered[handle][start..start + count].fill(true);
                totals.indices_checked += count;
                grow(&mut object_total, total[0]);
                grow(&mut object_total, total[1]);
                if let Some(stored) = draw_bounds.get(call_index) {
                    totals.draw_calls_with_bounds += 1;
                    totals.largest_draw_bounds_gap =
                        totals
                            .largest_draw_bounds_gap
                            .max(compare(total, bounds(stored), name));
                }
            }
            totals.largest_object_bounds_gap =
                totals
                    .largest_object_bounds_gap
                    .max(compare(object_total, bounds(object), name));
        }
        assert!(
            covered.iter().flatten().all(|&used| used),
            "{name}: decoded indices no draw call reads"
        );
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn decodes_every_mesh_buffer_of_the_mirage_models() {
    let root =
        std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    let archive = crate::VpkArchive::open(root.join("game/csgo/maps/de_mirage.vpk")).unwrap();
    let models: Vec<String> = archive
        .entries()
        .map(|entry| entry.path().to_owned())
        .filter(|path| path.ends_with(".vmdl_c"))
        .collect();
    let mut totals = Totals::default();
    for path in &models {
        check_model(&archive.read(path).unwrap(), path, &mut totals);
    }
    println!("{} .vmdl_c entries; {totals:#?}", models.len());
    assert!(totals.vertex_blocks > 500 && totals.index_blocks > 300);
    assert!(totals.draw_calls_with_bounds > 1000);
}
