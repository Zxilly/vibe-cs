use super::{AssetSource, Kv3Value, Result, entity, read_entities};
use crate::{NativeCableMaterial, map_render::model::Model, material::srgb_to_linear};

const MATERIAL: &str = "materials/cable/test.vmat";

struct CableAssets {
    shader: &'static str,
}

impl AssetSource for CableAssets {
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        let text = |value: &str| Kv3Value::String(value.to_owned());
        let object = |entries: &[(&str, Kv3Value)]| {
            Kv3Value::Object(
                entries
                    .iter()
                    .map(|(key, value)| ((*key).into(), value.clone()))
                    .collect(),
            )
        };
        let texture = |name, path| object(&[("m_name", text(name)), ("m_pValue", text(path))]);
        Ok((name == MATERIAL).then(|| {
            object(&[
                ("m_shaderName", text(self.shader)),
                (
                    "m_textureParams",
                    Kv3Value::Array(vec![
                        texture("g_tColor", "cable_color.vtex"),
                        texture("g_tNormal", "cable_normal.vtex_c"),
                        texture("g_tAmbientOcclusion", "cable_ao.vtex"),
                    ]),
                ),
                (
                    "m_floatParams",
                    Kv3Value::Array(vec![object(&[
                        ("m_name", text("g_flReflectance")),
                        ("m_flValue", Kv3Value::Float(0.125)),
                    ])]),
                ),
            ])
        }))
    }

    fn model(&mut self, _: &str) -> Result<Option<Model>> {
        Ok(None)
    }

    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(match name {
            MATERIAL => Some(Vec::new()),
            "cable_color.vtex" => Some(rgba_vtex([128, 64, 192, 32])),
            "cable_normal.vtex" => Some(rgba_vtex([96, 160, 224, 1])),
            "cable_ao.vtex" => Some(rgba_vtex([48, 150, 200, 250])),
            _ => None,
        })
    }
}

fn rgba_vtex(pixel: [u8; 4]) -> Vec<u8> {
    let mut resource = Vec::new();
    resource.extend(68_u32.to_le_bytes()); // header, block directory and DATA size
    resource.extend(12_u16.to_le_bytes()); // resource version
    resource.extend(1_u16.to_le_bytes());
    resource.extend(8_u32.to_le_bytes()); // block directory offset
    resource.extend(1_u32.to_le_bytes()); // one block
    resource.extend(b"DATA");
    resource.extend(8_u32.to_le_bytes()); // DATA offset from this field
    resource.extend(40_u32.to_le_bytes());
    resource.extend(1_u16.to_le_bytes()); // VTEX version
    resource.extend([0; 18]); // flags and reflectivity
    resource.extend([1, 0, 1, 0, 1, 0, 4, 1]); // 1x1x1 RGBA8 with one mip
    resource.extend([0; 12]);
    resource.extend(pixel);
    resource
}

#[test]
fn extracts_typed_cable_material_and_preserves_the_vmat_path() {
    let rope = entity(
        "path_particle_rope_clientside",
        &[
            ("origin", "0 0 0"),
            (
                "pathNodes",
                "[[0,0,0,0,0,0,0,0,0], [40,0,0,0,0,0,0,0,0], [80,5,0,0,0,0,0,0,0]]",
            ),
            ("RopeMaterial", MATERIAL),
        ],
    );
    let mut assets = CableAssets {
        shader: "cables.vfx",
    };
    let bundle = read_entities(&mut assets, std::slice::from_ref(&rope)).unwrap();
    let [first, second] = bundle.ropes.as_slice() else {
        panic!("expected two cable spans")
    };
    let unit = |byte| f32::from(byte) / 255.0;
    let expected = NativeCableMaterial {
        albedo_tint: [128_u8, 64, 192].map(|byte| srgb_to_linear(unit(byte))),
        metalness: unit(32),
        normal_octahedral: [unit(96), unit(160)],
        roughness: unit(224),
        reflectance: 0.125,
        ambient_occlusion: unit(48),
    };
    for span in [first, second] {
        assert_eq!(span.material.as_deref(), Some(MATERIAL));
        assert_eq!(span.cable_material, Some(expected));
    }
    let encoded = serde_json::to_vec(first).unwrap();
    assert_eq!(
        serde_json::from_slice::<crate::NativeRopeSegment>(&encoded).unwrap(),
        *first
    );

    assets.shader = "csgo_simple.vfx";
    let bundle = read_entities(&mut assets, &[rope]).unwrap();
    assert!(
        bundle
            .ropes
            .iter()
            .all(|span| span.cable_material.is_none())
    );
}
