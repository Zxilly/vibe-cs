//! `cargo run --release -p vibe-cs-source-assets --example watch3d_export_nav -- GAME_DIR [MAPS_DIR]`
//! Rasterizes Valve CS2 `.nav` (v36) walkable polygons into a 256x256 RGBA8 mask per Active Duty map
//! (`R` = playable mask dilated for interior ceilings, `G` = min walkable floor Z, `B` = max walkable floor Z)
//! and updates `manifest.json` with `navMaskUrl` + `navMaskBounds`.

use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{self, BufWriter, ErrorKind, Read},
    path::{Path, PathBuf},
};

use serde_json::Value;
use vibe_cs_source_assets::{Cs2AssetStore, VpkArchive};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

const GRID: usize = 256;
const PAD_XY: f32 = 256.0;
const DILATE_WORLD_UNITS: f32 = 28.0;

fn word(bytes: &mut &[u8]) -> io::Result<u32> {
    let mut value = [0; 4];
    bytes.read_exact(&mut value)?;
    Ok(u32::from_le_bytes(value))
}

fn byte(bytes: &mut &[u8]) -> io::Result<u8> {
    let mut value = [0; 1];
    bytes.read_exact(&mut value)?;
    Ok(value[0])
}

struct NavMesh {
    vertices: Vec<[f32; 3]>,
    polygons: Vec<Vec<usize>>,
    min: [f32; 3],
    max: [f32; 3],
}

fn parse_polygons(mut data: &[u8], polygon_count: usize, vertex_count: usize, trailing_u32: bool) -> Option<Vec<Vec<usize>>> {
    let mut polygons = Vec::with_capacity(polygon_count);
    for _ in 0..polygon_count {
        let count = byte(&mut data).ok()? as usize;
        if !(3..=64).contains(&count) {
            return None;
        }
        let mut poly = Vec::with_capacity(count);
        for _ in 0..count {
            let idx = word(&mut data).ok()? as usize;
            if idx >= vertex_count {
                return None;
            }
            poly.push(idx);
        }
        if trailing_u32 {
            let _ = word(&mut data).ok()?;
        }
        polygons.push(poly);
    }
    Some(polygons)
}

fn parse_nav_v36(mut data: &[u8]) -> io::Result<NavMesh> {
    let invalid = || io::Error::new(ErrorKind::InvalidData, "invalid or unsupported CS2 NAV");
    if word(&mut data)? != 0xfeed_face || word(&mut data)? != 36 {
        return Err(invalid());
    }
    let (flags, settings) = data.split_first_chunk::<8>().ok_or_else(invalid)?;
    if flags[5..7] != [0, 0] {
        return Err(invalid());
    }
    let (kv, payload) = settings.split_first_chunk::<120>().ok_or_else(invalid)?;
    let header = kv.as_chunks::<4>().0;
    let magic = u32::from_le_bytes(header[0]);
    let compression = u32::from_le_bytes(header[5]);
    let size = u32::from_le_bytes(header[12]);
    let blobs = u32::from_le_bytes(header[14]);
    if magic != 0x4b56_3305 || compression != 0 || blobs != 0 {
        return Err(invalid());
    }
    data = payload.get(size as usize..).ok_or_else(invalid)?;
    let vertex_count = word(&mut data)? as usize;
    if !(3..=200_000).contains(&vertex_count) {
        return Err(invalid());
    }
    let mut vertices = Vec::with_capacity(vertex_count);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for _ in 0..vertex_count {
        let mut point = [0.0f32; 3];
        for (axis, value) in point.iter_mut().enumerate() {
            *value = f32::from_bits(word(&mut data)?);
            if !value.is_finite() || value.abs() > 32_768.0 {
                return Err(invalid());
            }
            min[axis] = min[axis].min(*value);
            max[axis] = max[axis].max(*value);
        }
        vertices.push(point);
    }
    let polygon_count = word(&mut data)? as usize;
    if polygon_count == 0 || polygon_count > 200_000 {
        return Err(invalid());
    }
    let polygons = parse_polygons(data, polygon_count, vertex_count, false)
        .or_else(|| parse_polygons(data, polygon_count, vertex_count, true))
        .ok_or_else(invalid)?;
    Ok(NavMesh { vertices, polygons, min, max })
}

fn edge_fn(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}

fn rasterize_nav(nav: &NavMesh) -> ([f32; 6], Vec<u8>) {
    let min_x = nav.min[0] - PAD_XY;
    let min_y = nav.min[1] - PAD_XY;
    let max_x = nav.max[0] + PAD_XY;
    let max_y = nav.max[1] + PAD_XY;
    let min_z = nav.min[2];
    let max_z = nav.max[2].max(min_z + 1.0);
    let span_x = (max_x - min_x).max(1.0);
    let span_y = (max_y - min_y).max(1.0);
    let span_z = max_z - min_z;

    let mut mask = vec![false; GRID * GRID];
    let mut z_min = vec![f32::INFINITY; GRID * GRID];
    let mut z_max = vec![f32::NEG_INFINITY; GRID * GRID];

    // Fan-triangulate each convex CS2 nav polygon and rasterize exact floor heights.
    for poly in &nav.polygons {
        if poly.len() < 3 {
            continue;
        }
        let a = nav.vertices[poly[0]];
        for i in 1..(poly.len() - 1) {
            let b = nav.vertices[poly[i]];
            let c = nav.vertices[poly[i + 1]];
            let area = edge_fn(a[0], a[1], b[0], b[1], c[0], c[1]);
            if area.abs() < 1e-3 {
                continue;
            }
            let tri_min_x = a[0].min(b[0]).min(c[0]);
            let tri_max_x = a[0].max(b[0]).max(c[0]);
            let tri_min_y = a[1].min(b[1]).min(c[1]);
            let tri_max_y = a[1].max(b[1]).max(c[1]);

            let gx0 = (((tri_min_x - min_x) / span_x) * GRID as f32).floor().clamp(0.0, (GRID - 1) as f32) as usize;
            let gx1 = (((tri_max_x - min_x) / span_x) * GRID as f32).ceil().clamp(0.0, (GRID - 1) as f32) as usize;
            let gy0 = (((tri_min_y - min_y) / span_y) * GRID as f32).floor().clamp(0.0, (GRID - 1) as f32) as usize;
            let gy1 = (((tri_max_y - min_y) / span_y) * GRID as f32).ceil().clamp(0.0, (GRID - 1) as f32) as usize;

            for gy in gy0..=gy1 {
                let py = min_y + ((gy as f32 + 0.5) / GRID as f32) * span_y;
                for gx in gx0..=gx1 {
                    let px = min_x + ((gx as f32 + 0.5) / GRID as f32) * span_x;
                    let w0 = edge_fn(b[0], b[1], c[0], c[1], px, py) / area;
                    let w1 = edge_fn(c[0], c[1], a[0], a[1], px, py) / area;
                    let w2 = edge_fn(a[0], a[1], b[0], b[1], px, py) / area;
                    if w0 >= -0.02 && w1 >= -0.02 && w2 >= -0.02 {
                        let z = (w0 * a[2] + w1 * b[2] + w2 * c[2]).clamp(min_z, max_z);
                        let idx = gy * GRID + gx;
                        mask[idx] = true;
                        z_min[idx] = z_min[idx].min(z);
                        z_max[idx] = z_max[idx].max(z);
                    }
                }
            }
        }
    }

    // Dilate playable mask slightly (player radius + interior ceiling overhang) while propagating floor Z.
    let cell_size = (span_x.max(span_y)) / GRID as f32;
    let dilate_r = (DILATE_WORLD_UNITS / cell_size).ceil().clamp(1.0, 4.0) as isize;
    let mut out_mask = mask.clone();
    let mut out_z_min = z_min.clone();
    let mut out_z_max = z_max.clone();

    for gy in 0..GRID as isize {
        for gx in 0..GRID as isize {
            let idx = (gy as usize) * GRID + (gx as usize);
            if mask[idx] {
                continue;
            }
            let mut best_d2 = isize::MAX;
            let mut found = false;
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for dy in -dilate_r..=dilate_r {
                let ny = gy + dy;
                if ny < 0 || ny >= GRID as isize {
                    continue;
                }
                for dx in -dilate_r..=dilate_r {
                    let nx = gx + dx;
                    if nx < 0 || nx >= GRID as isize {
                        continue;
                    }
                    let d2 = dx * dx + dy * dy;
                    if d2 > dilate_r * dilate_r {
                        continue;
                    }
                    let nidx = (ny as usize) * GRID + (nx as usize);
                    if mask[nidx] && d2 <= best_d2 {
                        if d2 < best_d2 {
                            best_d2 = d2;
                            lo = z_min[nidx];
                            hi = z_max[nidx];
                        } else {
                            lo = lo.min(z_min[nidx]);
                            hi = hi.max(z_max[nidx]);
                        }
                        found = true;
                    }
                }
            }
            if found {
                out_mask[idx] = true;
                out_z_min[idx] = lo;
                out_z_max[idx] = hi;
            }
        }
    }

    // Pack RGBA8: R = playable (0 or 255), G = minFloorZ, B = maxFloorZ, A = 255.
    let mut rgba = vec![0u8; GRID * GRID * 4];
    for i in 0..(GRID * GRID) {
        let p = i * 4;
        if out_mask[i] {
            rgba[p] = 255;
            rgba[p + 1] = (((out_z_min[i] - min_z) / span_z).clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[p + 2] = (((out_z_max[i] - min_z) / span_z).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        rgba[p + 3] = 255;
    }
    ([min_x, min_y, max_x, max_y, min_z, max_z], rgba)
}

fn write_png(path: &Path, rgba: &[u8]) -> Result<()> {
    let file = File::create(path)?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), GRID as u32, GRID as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let store = Cs2AssetStore::open(args.next().ok_or("expected CS2 game directory")?)?;
    let maps_dir = args.next().map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/watch3d/public/maps"),
        PathBuf::from,
    );
    let manifest_path = maps_dir.join("manifest.json");
    let mut manifest: Value = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    let maps = manifest["maps"].as_array_mut().ok_or("manifest.maps missing")?;

    for entry in maps.iter_mut() {
        let id = entry["id"].as_str().ok_or("map id missing")?.to_string();
        let package = VpkArchive::open(store.map_package_path(&id)?)?;
        let nav_bytes = package.read(&format!("maps/{id}.nav"))?;
        let nav = parse_nav_v36(&nav_bytes)?;
        let (bounds, rgba) = rasterize_nav(&nav);
        let out_path = maps_dir.join(&id).join("nav_mask.png");
        write_png(&out_path, &rgba)?;
        let covered = rgba.chunks_exact(4).filter(|px| px[0] > 0).count();
        println!(
            "{id}: {} verts, {} polys, {:.1}% playable mask -> {}",
            nav.vertices.len(),
            nav.polygons.len(),
            (covered as f32 / (GRID * GRID) as f32) * 100.0,
            out_path.display()
        );
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("navMaskUrl".into(), Value::String(format!("/maps/{id}/nav_mask.png")));
            obj.insert("navMaskBounds".into(), serde_json::json!(bounds));
        }
    }

    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest)? + "\n",
    )?;
    println!("Updated {}", manifest_path.display());
    Ok(())
}
