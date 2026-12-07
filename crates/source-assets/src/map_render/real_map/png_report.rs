//! Top-down orthographic rasterizer and backface breakdown for real-map audits.
use std::collections::BTreeMap;

use super::geometry::{Point, Triangle, bounds, normal};
use super::super::MapRender;

/// Which materials make up the red of the picture.
pub(super) fn report_backfaces(render: &MapRender, red: &[usize]) {
    let mut pixels = BTreeMap::<&str, usize>::new();
    let mut owners = red.iter();
    for batch in &render.batches {
        for (_, &count) in batch.triangles.iter().zip(&mut owners) {
            *pixels.entry(&batch.material).or_default() += count;
        }
    }
    let total = pixels.values().sum::<usize>();
    let mut rows = pixels
        .into_iter()
        .filter(|row| row.1 > 0)
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| std::cmp::Reverse(row.1));
    let described = rows
        .iter()
        .map(|&(material, count)| {
            let batch = render.batches.iter().find(|b| b.material == material);
            (material, count, &batch.expect("batch of a row").surface)
        })
        .collect::<Vec<_>>();
    let two_sided = described
        .iter()
        .filter(|row| row.2.two_sided)
        .map(|row| row.1)
        .sum::<usize>();
    println!(
        "red pixels: {total} from {} materials, {:.1}% of them two-sided materials",
        described.len(),
        100.0 * two_sided as f32 / total.max(1) as f32
    );
    for (material, count, surface) in described.iter().take(8) {
        println!(
            "  {:5.1}% {} two_sided={} {material}",
            100.0 * *count as f32 / total.max(1) as f32,
            surface.shader,
            surface.two_sided,
        );
    }
}

/// Frames the playable area; distant scenery would shrink it to a dot.
/// Returns, per triangle, how many red pixels of the picture it owns.
pub(super) fn write_map_png(
    path: &std::path::Path,
    triangles: &[Triangle],
    physics: &[Triangle],
) -> Vec<usize> {
    let [low, high] = bounds(physics.iter().flatten().copied());
    let margin = 256.0;
    write_png(
        path,
        triangles,
        [
            low.map(|value| value - margin),
            high.map(|value| value + margin),
        ],
    )
}

/// Orthographic view from above, shaded by face normal. Surfaces whose front
/// faces down are red, so inverted winding cannot hide.
fn write_png(path: &std::path::Path, triangles: &[Triangle], frame: [Point; 2]) -> Vec<usize> {
    const SIZE: usize = 1600;
    let [low, high] = frame;
    let scale = (SIZE - 1) as f32 / (high[0] - low[0]).max(high[1] - low[1]);
    let width = (((high[0] - low[0]) * scale) as usize + 1).min(SIZE);
    let height = (((high[1] - low[1]) * scale) as usize + 1).min(SIZE);
    let mut depth = vec![f32::NEG_INFINITY; width * height];
    let mut pixels = vec![[0_u8; 3]; width * height];
    let mut owner = vec![None; width * height];
    for (index, &triangle) in triangles.iter().enumerate() {
        let (normal, area) = normal(triangle);
        if area == 0.0 {
            continue;
        }
        // North up: image rows run towards -Y.
        let screen = triangle.map(|p| [(p[0] - low[0]) * scale, (high[1] - p[1]) * scale, p[2]]);
        let [a, b, c] = screen;
        let denominator = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
        if denominator.abs() < 1e-9 {
            continue;
        }
        let [lo, hi] = bounds(screen.into_iter());
        if hi[0] < 0.0 || hi[1] < 0.0 || lo[0] > width as f32 || lo[1] > height as f32 {
            continue;
        }
        let light = (normal[0] * -0.4 + normal[1] * 0.5 + normal[2].abs() * 0.77).abs();
        for y in lo[1].max(0.0) as usize..=(hi[1].max(0.0) as usize).min(height - 1) {
            for x in lo[0].max(0.0) as usize..=(hi[0].max(0.0) as usize).min(width - 1) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let u = ((b[1] - c[1]) * (px - c[0]) + (c[0] - b[0]) * (py - c[1])) / denominator;
                let v = ((c[1] - a[1]) * (px - c[0]) + (a[0] - c[0]) * (py - c[1])) / denominator;
                let w = 1.0 - u - v;
                if u < 0.0 || v < 0.0 || w < 0.0 {
                    continue;
                }
                let z = u * a[2] + v * b[2] + w * c[2];
                let at = y * width + x;
                if z <= depth[at] {
                    continue;
                }
                depth[at] = z;
                owner[at] = (normal[2] < -0.05).then_some(index);
                let height_tone = ((z - low[2]) / (high[2] - low[2])).clamp(0.0, 1.0);
                let shade = (40.0 + 120.0 * light + 95.0 * height_tone).clamp(0.0, 255.0) as u8;
                pixels[at] = if normal[2] < -0.05 {
                    [shade, shade / 5, shade / 5]
                } else {
                    [shade; 3]
                };
            }
        }
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("PNG file"));
    let mut encoder = png::Encoder::new(file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels.as_flattened()))
        .expect("PNG data");
    println!("wrote {} ({width}x{height})", path.display());
    let mut red = vec![0; triangles.len()];
    for index in owner.into_iter().flatten() {
        red[index] += 1;
    }
    red
}
