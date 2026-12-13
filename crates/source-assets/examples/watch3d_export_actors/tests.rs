use super::*;

fn fixture(dir: &Path) -> Result<Value> {
    let vertices: [[f32; 8]; 3] = [
        [-5., -2., -3., 0., 0., 1., 0., 0.],
        [6., -2., 4., 0., 0., 1., 1., 0.],
        [0., 70., 0., 0., 0., 1., 0.5, 1.],
    ];
    let bytes: Vec<_> = vertices
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    fs::write(dir.join("mesh.bin"), bytes)?;
    let mut png = Vec::new();
    png::Encoder::new(&mut png, 1, 1)
        .write_header()?
        .write_image_data(&[128])?;
    fs::write(dir.join("albedo.png"), png)?;
    Ok(json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0},{"name":"hand","translation":[12,51,5]}],
        "meshes":[{"primitives":[{"material":0,"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2}}]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
        "textures":[{"source":0}],"images":[{"uri":"albedo.png"}],
        "buffers":[{"uri":"mesh.bin","byteLength":96}],
        "bufferViews":[{"buffer":0,"byteLength":96,"byteStride":32}],
        "accessors":[
            {"bufferView":0,"count":3,"type":"VEC3","componentType":5126,"min":[-5,-2,-3],"max":[6,70,4]},
            {"bufferView":0,"byteOffset":12,"count":3,"type":"VEC3","componentType":5126},
            {"bufferView":0,"byteOffset":24,"count":3,"type":"VEC2","componentType":5126}
        ]
    }))
}

#[test]
fn embeds_png_and_measures_source_space() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let out = dir.join("output");
    fs::write(dir.join("ct.gltf"), fixture(dir)?.to_string())?;
    export(dir, &out)?;
    let manifest: Value = serde_json::from_slice(&fs::read(out.join("manifest.json"))?)?;
    assert_eq!(manifest["ct"]["path"], "/actors/ct.glb");
    assert_eq!(manifest["ct"]["min"], json!([-5., -4., -2.]));
    assert_eq!(manifest["ct"]["dimensions"], json!([11., 7., 72.]));
    assert_eq!(manifest["ct"]["hand"], json!([12., -5., 51.]));
    let glb = fs::read(out.join("ct.glb"))?;
    let word = |at: usize| u32::from_le_bytes(glb[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&glb[..4], b"glTF");
    assert_eq!(word(4), 2);
    assert_eq!(word(8), glb.len());
    assert_eq!(&glb[16..20], b"JSON");
    let end = 20 + word(12);
    let doc: Value = serde_json::from_slice(&glb[20..end])?;
    assert_eq!(&glb[end + 4..end + 8], b"BIN\0");
    assert_eq!(end + 8 + word(end), glb.len());
    assert!(doc["buffers"][0].get("uri").is_none());
    let image = &doc["images"][0];
    assert!(image.get("uri").is_none());
    assert_eq!(image["mimeType"], "image/png");
    let view = &doc["bufferViews"][index(&image["bufferView"])?];
    let start = end + 8 + index(&view["byteOffset"])?;
    assert_eq!(start % 4, 0);
    assert_eq!(
        glb[start..start + index(&view["byteLength"])?],
        fs::read(dir.join("albedo.png"))?
    );
    Ok(())
}

#[test]
fn rejects_incomplete_inputs_before_publishing() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let out = dir.join("output");
    fs::create_dir(&out)?;
    fs::write(out.join("manifest.json"), "{}")?;
    let doc = fixture(dir)?;
    fs::write(dir.join("ct.gltf"), doc.to_string())?;
    for (key, replacement) in [
        ("/nodes/1/name", json!("absent")),
        ("/accessors/2/count", json!(4)),
        ("/bufferViews/0/byteLength", json!(84)),
        ("/nodes/0", json!({"mesh": 0, "scale": [2, 2, 2]})),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(key).unwrap() = replacement;
        fs::write(dir.join("t.gltf"), bad.to_string())?;
        assert!(export(dir, &out).is_err());
    }
    fs::write(dir.join("albedo.png"), b"not an image")?;
    assert!(pack(&dir.join("ct.gltf"), "ct.glb").is_err());
    assert!(!out.join("ct.glb").exists());
    assert_eq!(fs::read_to_string(out.join("manifest.json"))?, "{}");
    Ok(())
}
