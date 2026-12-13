use super::{Result, gltf::Writer};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    process::{Command, Stdio},
    thread,
};
use vibe_cs_source_assets::{Encoding, NativeMip, NativeTexture};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Color,
    Normal,
    Channel(u8),
}

#[derive(Default)]
pub(super) struct Images {
    lookup: HashMap<(usize, Kind), usize>,
    keys: Vec<(usize, Kind)>,
}

impl Images {
    pub(super) fn add(&mut self, index: usize, kind: Kind) -> usize {
        *self.lookup.entry((index, kind)).or_insert_with(|| {
            self.keys.push((index, kind));
            self.keys.len() - 1
        })
    }

    pub(super) fn write(self, writer: &mut Writer, textures: &[NativeTexture]) -> Result<()> {
        let mut groups = BTreeMap::new();
        let mut encoded = vec![Vec::new(); self.keys.len()];
        let mut webp = vec![false; self.keys.len()];
        for (id, &(index, kind)) in self.keys.iter().enumerate() {
            let edge = if kind == Kind::Color { 256 } else { 128 };
            let texture = &textures[index];
            let mip = texture
                .mips
                .iter()
                .find(|m| m.width.max(m.height) <= edge)
                .or_else(|| texture.mips.last())
                .ok_or("missing texture mip")?;
            webp[id] = kind == Kind::Color && mip.width.min(mip.height) >= 8;
            groups
                .entry((webp[id], mip.width, mip.height))
                .or_insert_with(Vec::new)
                .push((id, mip, texture, kind));
        }
        let jobs: Vec<_> = groups
            .iter()
            .flat_map(|(&dims, items)| items.chunks(64).map(move |chunk| (dims, chunk)))
            .collect();
        let results = jobs
            .into_par_iter()
            .map(|((lossy, w, h), items)| -> Result<_> {
                let mut pixels = Vec::new();
                let mut files = Vec::new();
                for &(_, mip, texture, kind) in items {
                    let mut data = rgba(texture.encoding, mip)?;
                    match kind {
                        Kind::Color if texture.linear => {
                            for p in &mut data {
                                for v in &mut p[..3] {
                                    *v = srgb(unit(*v));
                                }
                            }
                        }
                        Kind::Normal => {
                            for p in &mut data {
                                *p = normal(*p);
                            }
                        }
                        Kind::Channel(ch) => {
                            let values: Vec<_> = data.iter().map(|p| p[ch as usize]).collect();
                            files.push(png(w, h, png::ColorType::Grayscale, &values)?);
                            continue;
                        }
                        Kind::Color => (),
                    }
                    if lossy {
                        pixels.extend_from_slice(data.as_flattened());
                    } else {
                        files.push(png(w, h, png::ColorType::Rgba, data.as_flattened())?);
                    }
                }
                if lossy {
                    files = encode_webp(w, h, &pixels)?;
                }
                if files.len() != items.len() {
                    return Err("unexpected WebP frame count".into());
                }
                Ok(items.iter().map(|i| i.0).zip(files).collect::<Vec<_>>())
            })
            .collect::<Result<Vec<_>>>()?;
        for (id, data) in results.into_iter().flatten() {
            encoded[id] = data;
        }
        println!(
            "{} surface textures, {} bytes",
            encoded.len(),
            encoded.iter().map(Vec::len).sum::<usize>()
        );
        for ((data, lossy), (_, kind)) in encoded.into_iter().zip(webp).zip(self.keys) {
            writer.image(&data, lossy, false, kind != Kind::Color)?;
        }
        Ok(())
    }
}

// Batch equal-size raw frames to amortize codec startup. image2pipe emits independent RIFFs.
fn encode_webp(w: u32, h: u32, data: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{w}x{h}"),
            "-i",
            "pipe:0",
            "-threads",
            "1",
            "-c:v",
            "libwebp",
            "-quality",
            "85",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let output = thread::scope(|s| -> Result<_> {
        let send = s.spawn(move || input.write_all(data));
        let output = child.wait_with_output()?;
        send.join().unwrap()?;
        Ok(output)
    })?;
    if !output.status.success() {
        return Err("FFmpeg WebP encoding failed".into());
    }
    let mut bytes = output.stdout.as_slice();
    let mut files = Vec::new();
    while !bytes.is_empty() {
        if !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WEBP") {
            return Err("invalid WebP".into());
        }
        let len = u32::from_le_bytes(bytes[4..8].try_into()?) as usize + 8;
        let (image, tail) = bytes.split_at_checked(len).ok_or("truncated WebP")?;
        files.push(image.to_owned());
        bytes = tail;
    }
    Ok(files)
}

pub(super) fn png(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut encoder = png::Encoder::new(&mut output, w, h);
    encoder.set_color(color);
    encoder.write_header()?.write_image_data(data)?;
    Ok(output)
}

pub(super) fn rgba(encoding: Encoding, mip: &NativeMip) -> Result<Vec<[u8; 4]>> {
    let decoder = match encoding {
        Encoding::Bc1 => texture2ddecoder::decode_bc1,
        Encoding::Bc3 => texture2ddecoder::decode_bc3,
        Encoding::Bc7 => texture2ddecoder::decode_bc7,
        Encoding::Bc4 => texture2ddecoder::decode_bc4,
        Encoding::Bc5 => texture2ddecoder::decode_bc5,
        Encoding::R8 => return Ok(mip.data.iter().map(|&v| [v, 0, 0, 255]).collect()),
        Encoding::Rgba8 => return Ok(mip.data.as_chunks::<4>().0.to_vec()),
        Encoding::Bc6h => return Err("HDR data in an LDR texture".into()),
    };
    let (width, height) = (mip.width as usize, mip.height as usize);
    let mut data = vec![0; width * height];
    decoder(&mip.data, width, height, &mut data)?;
    Ok(data
        .into_iter()
        .map(|p| {
            let [b, g, r, a] = p.to_le_bytes();
            [r, g, b, a]
        })
        .collect())
}

pub(super) fn unit(v: u8) -> f32 {
    f32::from(v) / 255.
}
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "normalized byte"
)]
pub(super) fn byte(v: f32) -> u8 {
    (v.clamp(0., 1.) * 255.).round() as u8
}
pub(super) fn linear(v: u8) -> f32 {
    let x = unit(v);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
fn srgb(v: f32) -> u8 {
    byte(if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    })
}

// map_full.wgsl decode_hemi_oct_normal. glTF reads XYZ; keep roughness in A.
pub(super) fn normal([red, green, roughness, _]: [u8; 4]) -> [u8; 4] {
    let x = unit(red) + unit(green) - 256. / 255.;
    let y = unit(green) - unit(red);
    let z = (1. - x.abs() - y.abs()).max(0.001);
    let scale = 0.5 / (x * x + y * y + z * z).sqrt();
    [
        byte(0.5 + x * scale),
        byte(0.5 + y * scale),
        byte(0.5 + z * scale),
        roughness,
    ]
}
