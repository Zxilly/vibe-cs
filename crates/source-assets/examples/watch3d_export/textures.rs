use super::{Result, gltf::Writer};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};
use vibe_cs_source_assets::{Encoding, NativeMip, NativeTexture};

#[path = "hd_textures.rs"]
mod hd_textures;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Color,
    Normal,
    Channel(u8),
}

impl Kind {
    fn base_edge(self) -> u32 {
        if self == Self::Color { 256 } else { 128 }
    }
}

fn select_mip(texture: &NativeTexture, edge: u32) -> Result<&NativeMip> {
    texture
        .mips
        .iter()
        .find(|m| m.width.max(m.height) <= edge)
        .or_else(|| texture.mips.last())
        .ok_or_else(|| "missing texture mip".into())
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
        let files = self.encode(textures, Quality::Base)?;
        println!(
            "{} surface textures, {} bytes",
            files.len(),
            files.iter().map(|file| file.data.len()).sum::<usize>()
        );
        for file in files {
            writer.image(
                &file.data,
                file.webp,
                false,
                self.keys[file.id].1 != Kind::Color,
            )?;
        }
        Ok(())
    }

    pub(super) fn write_hd(
        &self,
        textures: &[NativeTexture],
        output: &std::path::Path,
    ) -> Result<serde_json::Value> {
        hd_textures::pack(output, self.encode(textures, Quality::Hd)?)
    }

    fn encode(&self, textures: &[NativeTexture], quality: Quality) -> Result<Vec<Encoded>> {
        let mut groups = BTreeMap::new();
        let mut total = 0;
        for (id, &(index, kind)) in self.keys.iter().enumerate() {
            let texture = &textures[index];
            let Some(mip) = quality.mip(texture, kind)? else {
                continue;
            };
            let codec = match kind {
                Kind::Color if mip.width.min(mip.height) >= 8 => Codec::Color,
                Kind::Normal | Kind::Channel(_) if quality == Quality::Hd => Codec::Lossless,
                _ => Codec::Png,
            };
            groups
                .entry((codec, mip.width, mip.height))
                .or_insert_with(Vec::new)
                .push((id, mip, texture, kind));
            total += 1;
        }
        let jobs: Vec<_> = groups
            .iter()
            .flat_map(|(&dims, items)| {
                // Bound the raw RGBA frames held by each concurrent codec job.
                let count = (4 * 1024 * 1024 / dims.1 / dims.2).clamp(1, 64);
                items.chunks(count as usize).map(move |chunk| (dims, chunk))
            })
            .collect();
        let completed = AtomicUsize::new(0);
        if quality == Quality::Hd {
            println!(
                "Encoding {total} higher-resolution textures ({} already at full size)",
                self.keys.len() - total
            );
        }
        let results = jobs
            .into_par_iter()
            .map(|((codec, width, height), items)| -> Result<_> {
                let files = encode_batch(codec, width, height, items)?;
                if quality == Quality::Hd {
                    let prev = completed.fetch_add(items.len(), Ordering::Relaxed);
                    let done = prev + items.len();
                    if prev / 64 != done / 64 || done == total {
                        println!("HD textures encoded {done}/{total}");
                    }
                }
                Ok(files)
            })
            .collect::<Result<Vec<_>>>()?;
        // Preserve the first-use order from material::describe. Batches using
        // the same surfaces fetch their colour, normals and AO together.
        let mut files: Vec<_> = results.into_iter().flatten().collect();
        files.sort_unstable_by_key(|file| file.id);
        Ok(files)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quality {
    Base,
    Hd,
}

impl Quality {
    fn mip(self, texture: &NativeTexture, kind: Kind) -> Result<Option<&NativeMip>> {
        let base = select_mip(texture, kind.base_edge())?;
        if self == Self::Base {
            return Ok(Some(base));
        }
        // A texture with a single shipped level may already exceed the base
        // budget. Never duplicate it in the optional download or downsample it.
        let cap = if kind == Kind::Color { 1024 } else { 512 };
        let higher = select_mip(texture, cap)?;
        Ok((higher.width.max(higher.height) > base.width.max(base.height)).then_some(higher))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Codec {
    Png,
    Color,
    Lossless,
}

struct Encoded {
    id: usize,
    width: u32,
    height: u32,
    webp: bool,
    data: Vec<u8>,
}

fn encode_batch(
    codec: Codec,
    width: u32,
    height: u32,
    items: &[(usize, &NativeMip, &NativeTexture, Kind)],
) -> Result<Vec<Encoded>> {
    let mut pixels = Vec::new();
    let mut frames = Vec::new();
    let mut files = Vec::with_capacity(items.len());
    for &(id, mip, texture, kind) in items {
        let mut data = rgba(texture.encoding, mip)?;
        match kind {
            Kind::Color if texture.linear => {
                for pixel in &mut data {
                    for v in &mut pixel[..3] {
                        *v = srgb(unit(*v));
                    }
                }
            }
            Kind::Normal => {
                for pixel in &mut data {
                    *pixel = normal(*pixel);
                }
            }
            Kind::Channel(ch) => {
                for pixel in &mut data {
                    let v = pixel[usize::from(ch)];
                    *pixel = [v, v, v, 255];
                }
            }
            Kind::Color => (),
        }

        let encoded = if codec == Codec::Color {
            Vec::new()
        } else if matches!(kind, Kind::Channel(_)) {
            let values: Vec<_> = data.iter().map(|p| p[0]).collect();
            png(width, height, png::ColorType::Grayscale, &values)?
        } else {
            png(width, height, png::ColorType::Rgba, data.as_flattened())?
        };
        // WebP may clear RGB where alpha is zero. On a normal map those
        // channels still carry direction even at zero roughness.
        if codec == Codec::Color || (codec == Codec::Lossless && data.iter().all(|p| p[3] != 0)) {
            frames.push(files.len());
            pixels.extend_from_slice(data.as_flattened());
        }
        files.push(Encoded {
            id,
            width,
            height,
            webp: false,
            data: encoded,
        });
    }
    if !frames.is_empty() {
        let images = encode_webp(width, height, &pixels, codec == Codec::Lossless)?;
        if images.len() != frames.len() {
            return Err("unexpected WebP frame count".into());
        }
        for (index, image) in frames.into_iter().zip(images) {
            let file = &mut files[index];
            if codec == Codec::Color || image.len() < file.data.len() {
                file.webp = true;
                file.data = image;
            }
        }
    }
    Ok(files)
}

// Batch equal-size raw frames to amortize codec startup. image2pipe emits independent RIFFs.
fn encode_webp(w: u32, h: u32, data: &[u8], lossless: bool) -> Result<Vec<Vec<u8>>> {
    let mut command = Command::new("ffmpeg");
    command.args([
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
    ]);
    if lossless {
        // Avoid a YUV conversion on linear data. Quality controls compression
        // effort, not pixel values, in lossless mode.
        command.args(["-pix_fmt", "bgra", "-lossless", "1", "-quality", "35"]);
    } else {
        command.args(["-quality", "85"]);
    }
    let mut child = command
        .args(["-f", "image2pipe", "pipe:1"])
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
