use std::{fs, path::Path};

use super::{
    Result,
    bc6h::decode_bc6h_block,
    gltf::Writer,
    textures::{byte, png, rgba},
};
use rayon::prelude::*;
use serde_json::{Value, json};
use vibe_cs_source_assets::{NativeBackdrop, NativeMapScene, NativeTexture};

/// Keep the native RGBA8 volume byte-for-byte, with red varying fastest.
pub(super) fn write_color_lut(output: &Path, scene: &NativeMapScene) -> Result<Value> {
    let Some(lut) = scene.lighting.color_correction.as_ref() else {
        return Ok(Value::Null);
    };
    if lut.size < 2 {
        return Ok(Value::Null);
    }
    let uri = "color.lut";
    fs::write(output.join(uri), &lut.data)?;
    Ok(json!({ "uri": uri, "size": lut.size }))
}

pub(super) fn write(writer: &mut Writer, scene: &NativeMapScene) -> Result<Value> {
    let lm = scene
        .lighting
        .lightmap
        .as_ref()
        .ok_or("missing baked irradiance")?;
    let color = &scene.textures[lm.irradiance].mips[0];
    let shadow = &scene.textures[lm.shadow];
    let mask = lm.shadow_mask.iter().position(|&x| x > 0.);
    let sun = mask
        .map(|_| rgba(shadow.encoding, &shadow.mips[0]))
        .transpose()?;
    let (sw, sh) = (
        shadow.mips[0].width as usize,
        shadow.mips[0].height as usize,
    );
    let w = color.width as usize;
    let h = color.height as usize;
    let scale = w.max(h).div_ceil(4096).max(1);
    let (width, height) = (w / scale, h / scale);
    let mut pixels = vec![[0; 4]; width * height];
    // Decode block rows once. Filter HDR before encoding, never clamp to display white.
    pixels
        .par_chunks_mut(width * (4 / scale))
        .enumerate()
        .for_each(|(by, rows)| {
            for bx in 0..w / 4 {
                let block = decode_bc6h_block(&color.data.as_chunks::<16>().0[by * (w / 4) + bx]);
                for y in 0..4 / scale {
                    for x in 0..4 / scale {
                        let col = bx * 4 / scale + x;
                        let row = by * 4 / scale + y;
                        let mut sum = [0.; 3];
                        for dy in 0..scale {
                            for dx in 0..scale {
                                let rgb = block[(y * scale + dy) * 4 + x * scale + dx];
                                for i in 0..3 {
                                    sum[i] += rgb[i];
                                }
                            }
                        }
                        let radiance = sum.map(|v| {
                            byte(v.sqrt() / (5. * f32::from(u8::try_from(scale).unwrap())))
                        });
                        let mut visibility = 255;
                        if let (Some(atlas), Some(ch)) = (&sun, mask) {
                            let sx = (2 * col + 1) * sw / (2 * width);
                            let sy = (2 * row + 1) * sh / (2 * height);
                            visibility -= atlas[sy * sw + sx][ch];
                        }
                        let pixel = &mut rows[y * width + col];
                        pixel[..3].copy_from_slice(&radiance);
                        pixel[3] = visibility;
                    }
                }
            }
        });
    let data = png(
        width.try_into()?,
        height.try_into()?,
        png::ColorType::Rgba,
        pixels.as_flattened(),
    )?;
    println!("lightmap {width}x{height}: {} bytes", data.len());
    let light = writer.image(&data, false, true, false)?;
    let direction = lm
        .directional
        .map(|i| directional(writer, &scene.textures[i]))
        .transpose()?;
    let env = match scene
        .backdrop
        .as_ref()
        .or(scene.lighting.fog.fog_backdrop.as_ref())
    {
        Some(bd) => environment(writer, bd)?,
        None => probe(writer, scene)?,
    };
    Ok(json!({"lightMap":light,"directional":direction,"environment":env}))
}

// Without a sky cube use the capture covering the largest volume. Keep the
// octahedral tile's border and RGB9_E5 packing for lossless transport.
fn probe(writer: &mut Writer, scene: &NativeMapScene) -> Result<Value> {
    let ibl = scene
        .lighting
        .local_ibl
        .as_ref()
        .ok_or("no reflection probes")?;
    let capture = ibl
        .probes
        .iter()
        .max_by(|a, b| {
            let volume = |p: &vibe_cs_source_assets::NativeReflectionProbe| {
                (0..3).map(|i| p.maxs[i] - p.mins[i]).product::<f32>()
            };
            volume(a).total_cmp(&volume(b))
        })
        .ok_or("empty reflection probes")?;
    let mip = &ibl.mips[0];
    let size = mip.tile_edge as usize;
    let column = usize::from(capture.slice) % ibl.columns as usize;
    let row = usize::from(capture.slice) / ibl.columns as usize;
    let mut bytes = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        let offset = ((row * size + y) * mip.width as usize + column * size) * 4;
        bytes.extend_from_slice(&mip.data[offset..offset + size * 4]);
    }
    let view = writer.raw(&bytes)?;
    Ok(json!({"size":size,"bufferView":view,"probe":true,"yaw":0}))
}

fn directional(writer: &mut Writer, tex: &NativeTexture) -> Result<usize> {
    let m = &tex.mips[0];
    let pixels = rgba(tex.encoding, m)?;
    let scale = m.width.max(m.height).div_ceil(2048);
    let mut rgb = Vec::new();
    for row in pixels
        .chunks_exact(m.width as usize)
        .step_by(scale as usize)
    {
        for p in row.iter().step_by(scale as usize) {
            rgb.extend_from_slice(&p[..3]);
        }
    }
    writer.image(
        &png(m.width / scale, m.height / scale, png::ColorType::Rgb, &rgb)?,
        false,
        true,
        true,
    )
}

// Preserve the six linear HDR faces for Three's PMREM prefilter, including map-specific gain.
fn environment(writer: &mut Writer, bd: &NativeBackdrop) -> Result<Value> {
    let (level, blocks) = bd
        .levels
        .iter()
        .enumerate()
        .find(|(i, _)| bd.size >> i <= 128)
        .ok_or("missing sky mip")?;
    let size = (bd.size >> level) as usize;
    let mut pixels = vec![[0.0_f32; 4]; size * size * 6];
    for (i, block) in blocks.as_chunks::<16>().0.iter().enumerate() {
        let start = i / (size / 4) * 4 * size + i % (size / 4) * 4;
        for (j, rgb) in decode_bc6h_block(block).into_iter().enumerate() {
            let pixel = &mut pixels[start + j / 4 * size + j % 4];
            for c in 0..3 {
                pixel[c] = rgb[c] * bd.intensity[c];
            }
            pixel[3] = 1.;
        }
    }
    let view = writer.raw(bytemuck::cast_slice(&pixels))?;
    Ok(json!({"size":size,"bufferView":view,"yaw":bd.yaw.to_radians()}))
}
