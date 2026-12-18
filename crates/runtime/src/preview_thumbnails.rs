//! Cached tactical map-radar filmstrip thumbnails for unrecorded Demo clips.
//!
//! Opening a project with unrecorded Demo clips must stay fast and non-blocking:
//! - Never triggers a cold demo worker parse (`cached_replay_frames_from_run` only).
//! - Gracefully degrades to a tactical radar grid when CS2 VPK assets are absent.
//! - Persists generated PNGs to disk keyed by `(demo_id, content_sha256, map,
//!   player, camera_style, camera_fingerprint, bucket_tick, dimensions, source)`.

use std::{
    collections::VecDeque,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Semaphore};
use vibe_cs_application::{
    AnalysisPort, DemoPreviewThumbnail, DemoPreviewThumbnailRequest, RadarTransformData,
    SourceAssetPort,
};
use vibe_cs_domain::{DomainError, ReplayFrame, ReplayPlayer, ReplaySide};
use vibe_cs_storage::Storage;

const CACHE_VERSION: &str = "demo-filmstrip-v1";
const TICK_BUCKET_SIZE: u64 = 16;
const REPLAY_LOOKAROUND_TICKS: u64 = 64;
const MAX_CACHED_RADARS: usize = 8;
const MAX_CONCURRENT_RENDERS: usize = 4;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone)]
struct DecodedRadar {
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
    transform: Option<RadarTransformData>,
}

#[derive(Debug, Default)]
struct RadarLruCache {
    entries: VecDeque<(String, Option<Arc<DecodedRadar>>)>,
}

enum RadarCacheLookup {
    Hit(Option<Arc<DecodedRadar>>),
    Miss,
}

impl RadarLruCache {
    fn get(&mut self, map_name: &str) -> RadarCacheLookup {
        let Some(index) = self.entries.iter().position(|(name, _)| name == map_name) else {
            return RadarCacheLookup::Miss;
        };
        let Some((name, entry)) = self.entries.remove(index) else {
            return RadarCacheLookup::Miss;
        };
        let result = entry.clone();
        self.entries.push_front((name, entry));
        RadarCacheLookup::Hit(result)
    }

    fn insert(&mut self, map_name: String, value: Option<Arc<DecodedRadar>>) {
        if let Some(index) = self.entries.iter().position(|(name, _)| name == &map_name) {
            self.entries.remove(index);
        }
        self.entries.push_front((map_name, value));
        while self.entries.len() > MAX_CACHED_RADARS {
            self.entries.pop_back();
        }
    }
}

#[derive(Debug)]
pub(crate) struct DemoPreviewThumbnailService {
    storage: Storage,
    analysis: Arc<dyn AnalysisPort>,
    source_assets: Arc<dyn SourceAssetPort>,
    cache_dir: Option<PathBuf>,
    radar_cache: Arc<Mutex<RadarLruCache>>,
    render_permits: Arc<Semaphore>,
}

impl DemoPreviewThumbnailService {
    pub(crate) fn new(
        storage: Storage,
        analysis: Arc<dyn AnalysisPort>,
        source_assets: Arc<dyn SourceAssetPort>,
        cache_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            storage,
            analysis,
            source_assets,
            cache_dir,
            radar_cache: Arc::new(Mutex::new(RadarLruCache::default())),
            render_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_RENDERS)),
        }
    }

    pub(crate) async fn render_thumbnail(
        &self,
        request: DemoPreviewThumbnailRequest,
    ) -> Result<DemoPreviewThumbnail, DomainError> {
        let demo = self
            .storage
            .get_demo(request.demo_id)
            .await
            .map_err(|error| DomainError::Internal(error.to_string()))?
            .ok_or_else(|| DomainError::NotFound("demo".to_owned()))?;
        let map_name = demo
            .map_name
            .as_deref()
            .unwrap_or("unknown")
            .to_ascii_lowercase();
        let content_sha = demo.content_sha256.as_deref().unwrap_or("");
        let bucket_tick = quantize_tick_bucket(request.tick);

        // Fast path: check disk cache for the replay-backed frame first.
        let replay_key =
            thumbnail_fingerprint(&request, content_sha, &map_name, bucket_tick, "replay");
        if let Some(png) = self.read_disk_cache(&replay_key).await {
            return Ok(DemoPreviewThumbnail {
                png,
                etag: format!("\"{replay_key}\""),
                cached: true,
            });
        }

        // Non-blocking check for already-cached replay frames (never spawns a cold demo parse).
        let replay_frame = self.try_load_cached_frame(&demo, bucket_tick).await;

        let (cache_key, frame) = if let Some(frame) = replay_frame {
            (replay_key, Some(frame))
        } else {
            let overview_key =
                thumbnail_fingerprint(&request, content_sha, &map_name, bucket_tick, "overview");
            if let Some(png) = self.read_disk_cache(&overview_key).await {
                return Ok(DemoPreviewThumbnail {
                    png,
                    etag: format!("\"{overview_key}\""),
                    cached: true,
                });
            }
            (overview_key, None)
        };

        let radar = if map_name == "unknown" {
            None
        } else {
            self.load_radar(&map_name).await
        };

        let permit = self
            .render_permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| DomainError::Internal("thumbnail render semaphore closed".to_owned()))?;

        let width = request.width;
        let height = request.height;
        let player_id = request.player_id.clone();
        let camera_style = request.camera_style.clone();
        let png = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            render_tactical_thumbnail_png(
                width,
                height,
                radar.as_deref(),
                frame.as_ref(),
                player_id.as_deref(),
                &camera_style,
                bucket_tick,
            )
        })
        .await
        .map_err(|error| {
            DomainError::Internal(format!("thumbnail render task failed: {error}"))
        })??;

        self.write_disk_cache(&cache_key, &png).await;

        Ok(DemoPreviewThumbnail {
            png,
            etag: format!("\"{cache_key}\""),
            cached: false,
        })
    }

    async fn try_load_cached_frame(
        &self,
        demo: &vibe_cs_domain::DemoRecord,
        bucket_tick: u64,
    ) -> Option<ReplayFrame> {
        let run_id = crate::recording::camera_run_id(&self.storage, demo)
            .await
            .ok()?;
        let start = bucket_tick.saturating_sub(REPLAY_LOOKAROUND_TICKS);
        let end = bucket_tick.saturating_add(REPLAY_LOOKAROUND_TICKS);
        let frames = self
            .analysis
            .cached_replay_frames_from_run(run_id, start, end)
            .await
            .ok()??;
        nearest_frame(frames, bucket_tick)
    }

    async fn load_radar(&self, map_name: &str) -> Option<Arc<DecodedRadar>> {
        {
            let mut guard = self.radar_cache.lock().await;
            if let RadarCacheLookup::Hit(cached) = guard.get(map_name) {
                return cached;
            }
        }
        let overview = self
            .source_assets
            .radar_overview(map_name.to_owned())
            .await
            .ok()?;
        let decoded = match overview.image {
            Some(image) if image.browser_displayable => {
                let transform = overview.transform;
                let bytes = image.bytes;
                tokio::task::spawn_blocking(move || decode_png_rgba(&bytes, transform))
                    .await
                    .ok()
                    .flatten()
                    .map(Arc::new)
            }
            _ => None,
        };
        let mut guard = self.radar_cache.lock().await;
        guard.insert(map_name.to_owned(), decoded.clone());
        decoded
    }

    async fn read_disk_cache(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.cache_path(key)?;
        let bytes = tokio::fs::read(&path).await.ok()?;
        if bytes.starts_with(PNG_SIGNATURE) {
            Some(bytes)
        } else {
            let _ = tokio::fs::remove_file(&path).await;
            None
        }
    }

    async fn write_disk_cache(&self, key: &str, bytes: &[u8]) {
        let Some(path) = self.cache_path(key) else {
            return;
        };
        if let Some(parent) = path.parent()
            && let Err(error) = tokio::fs::create_dir_all(parent).await
        {
            tracing::debug!(%error, dir = %parent.display(), "failed to create demo thumbnail cache dir");
            return;
        }
        let temp_path = path.with_extension(format!("png.{}.tmp", uuid::Uuid::new_v4()));
        if tokio::fs::write(&temp_path, bytes).await.is_ok() {
            if tokio::fs::rename(&temp_path, &path).await.is_err() {
                let _ = tokio::fs::remove_file(&temp_path).await;
            }
        } else {
            let _ = tokio::fs::remove_file(&temp_path).await;
        }
    }

    fn cache_path(&self, key: &str) -> Option<PathBuf> {
        let root = self.cache_dir.as_deref()?;
        Some(cache_file_path(root, key))
    }
}

pub(crate) fn quantize_tick_bucket(tick: u64) -> u64 {
    (tick / TICK_BUCKET_SIZE) * TICK_BUCKET_SIZE
}

pub(crate) fn thumbnail_fingerprint(
    request: &DemoPreviewThumbnailRequest,
    content_sha256: &str,
    map_name: &str,
    bucket_tick: u64,
    source_kind: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CACHE_VERSION.as_bytes());
    hasher.update(b"\0");
    hasher.update(request.demo_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(content_sha256.as_bytes());
    hasher.update(b"\0");
    hasher.update(map_name.as_bytes());
    hasher.update(b"\0");
    hasher.update(request.player_id.as_deref().unwrap_or("").as_bytes());
    hasher.update(b"\0");
    hasher.update(request.camera_style.as_bytes());
    hasher.update(b"\0");
    hasher.update(
        request
            .camera_fingerprint
            .as_deref()
            .unwrap_or("")
            .as_bytes(),
    );
    hasher.update(b"\0");
    hasher.update(bucket_tick.to_le_bytes());
    hasher.update(request.width.to_le_bytes());
    hasher.update(request.height.to_le_bytes());
    hasher.update(source_kind.as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..16])
}

fn cache_file_path(root: &Path, key: &str) -> PathBuf {
    let prefix = key.get(..2).unwrap_or("00");
    root.join(prefix).join(format!("{key}.png"))
}

fn nearest_frame(frames: Vec<ReplayFrame>, target_tick: u64) -> Option<ReplayFrame> {
    frames
        .into_iter()
        .min_by_key(|frame| frame.tick.abs_diff(target_tick))
}

fn decode_png_rgba(bytes: &[u8], transform: Option<RadarTransformData>) -> Option<DecodedRadar> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let buffer_size = reader.output_buffer_size()?;
    let mut raw = vec![0_u8; buffer_size];
    let info = reader.next_frame(&mut raw).ok()?;
    let slice = &raw[..info.buffer_size()];
    let pixel_count = usize::try_from(info.width)
        .ok()?
        .checked_mul(usize::try_from(info.height).ok()?)?;
    let mut rgba = Vec::with_capacity(pixel_count.checked_mul(4)?);
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(slice),
        png::ColorType::Rgb => {
            for chunk in slice.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for chunk in slice.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
        }
        png::ColorType::Grayscale => {
            for &gray in slice {
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some(DecodedRadar {
        width: info.width,
        height: info.height,
        rgba: Arc::from(rgba),
        transform,
    })
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, DomainError> {
    let mut output = Vec::with_capacity(usize::try_from(width * height).unwrap_or(0) / 2 + 256);
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|error| DomainError::Internal(format!("png header write failed: {error}")))?;
        writer
            .write_image_data(rgba)
            .map_err(|error| DomainError::Internal(format!("png data write failed: {error}")))?;
    }
    Ok(output)
}

#[derive(Debug, Clone, Copy)]
struct ViewportProjection {
    /// Center in radar pixel space (or world space when radar is absent).
    center_x: f64,
    center_y: f64,
    /// Span of source units visible horizontally across the output width.
    span_x: f64,
    /// Span of source units visible vertically across the output height.
    span_y: f64,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn render_tactical_thumbnail_png(
    width: u32,
    height: u32,
    radar: Option<&DecodedRadar>,
    frame: Option<&ReplayFrame>,
    player_id: Option<&str>,
    camera_style: &str,
    bucket_tick: u64,
) -> Result<Vec<u8>, DomainError> {
    let w = usize::try_from(width).unwrap_or(192);
    let h = usize::try_from(height).unwrap_or(108);
    let mut buffer = vec![0_u8; w * h * 4];

    let focused_player = frame.and_then(|current| {
        player_id
            .and_then(|id| current.players.iter().find(|player| player.id == id))
            .or_else(|| current.players.iter().find(|player| player.alive))
            .or_else(|| current.players.first())
    });

    if let Some(radar) = radar {
        let viewport = radar_viewport(
            radar,
            focused_player,
            camera_style,
            bucket_tick,
            width,
            height,
        );
        blit_radar_crop(&mut buffer, w, h, radar, viewport);
        if let (Some(current), Some(transform)) = (frame, radar.transform.as_ref()) {
            draw_players_on_radar(
                &mut buffer,
                w,
                h,
                current,
                focused_player,
                transform,
                viewport,
            );
        }
    } else {
        draw_tactical_grid_background(&mut buffer, w, h, bucket_tick);
        if let Some(current) = frame {
            draw_players_on_world_grid(&mut buffer, w, h, current, focused_player);
        }
    }

    draw_camera_framing_overlay(&mut buffer, w, h, camera_style);
    encode_rgba_png(width, height, &buffer)
}

fn radar_viewport(
    radar: &DecodedRadar,
    focused_player: Option<&ReplayPlayer>,
    camera_style: &str,
    bucket_tick: u64,
    out_width: u32,
    out_height: u32,
) -> ViewportProjection {
    let aspect = f64::from(out_width) / f64::from(out_height.max(1));
    let radar_w = f64::from(radar.width.max(1));
    let radar_h = f64::from(radar.height.max(1));

    // Closer crop for player-tracked POV / follow; wider tactical context for free / overview.
    let zoom_fraction = match (focused_player.is_some(), camera_style) {
        (true, "pov" | "first_person") => 0.34,
        (true, "follow" | "orbit") => 0.44,
        (true, _) => 0.50,
        (false, _) => 0.68,
    };
    let span_x = (radar_w * zoom_fraction).clamp(64.0, radar_w);
    let span_y = (span_x / aspect).min(radar_h);
    let span_x = (span_y * aspect).min(radar_w);

    let (focus_x, focus_y) =
        if let (Some(player), Some(transform)) = (focused_player, radar.transform.as_ref()) {
            world_to_radar_px(player.position[0], player.position[1], transform)
        } else {
            // Gentle deterministic drift across the map overview so cold tiles stay grounded.
            let step = u32::try_from((bucket_tick / TICK_BUCKET_SIZE) % 12).unwrap_or(0);
            let phase = f64::from(step) / 12.0;
            let angle = phase * std::f64::consts::TAU;
            (
                radar_w * 0.5 + angle.cos() * radar_w * 0.08,
                radar_h * 0.5 + angle.sin() * radar_h * 0.06,
            )
        };

    let half_x = span_x * 0.5;
    let half_y = span_y * 0.5;
    let center_x = focus_x.clamp(half_x, (radar_w - half_x).max(half_x));
    let center_y = focus_y.clamp(half_y, (radar_h - half_y).max(half_y));

    ViewportProjection {
        center_x,
        center_y,
        span_x,
        span_y,
    }
}

fn world_to_radar_px(world_x: f64, world_y: f64, transform: &RadarTransformData) -> (f64, f64) {
    let scale = transform.scale.abs().max(0.01);
    let px = (world_x - transform.position_x) / scale;
    let py = (transform.position_y - world_y) / scale;
    (px, py)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn blit_radar_crop(
    dest: &mut [u8],
    dest_w: usize,
    dest_h: usize,
    radar: &DecodedRadar,
    viewport: ViewportProjection,
) {
    let src_w = radar.width as usize;
    let src_h = radar.height as usize;
    let start_x = viewport.center_x - viewport.span_x * 0.5;
    let start_y = viewport.center_y - viewport.span_y * 0.5;

    for y in 0..dest_h {
        let v = (y as f64 + 0.5) / (dest_h as f64);
        let sy = (start_y + v * viewport.span_y).clamp(0.0, (src_h.saturating_sub(1)) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h.saturating_sub(1));
        let fy = sy - y0 as f64;
        // Subtle vertical vignette so overlaid markers and timeline labels read clearly.
        let dy = (v - 0.5) * 2.0;

        for x in 0..dest_w {
            let u = (x as f64 + 0.5) / (dest_w as f64);
            let sx = (start_x + u * viewport.span_x).clamp(0.0, (src_w.saturating_sub(1)) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w.saturating_sub(1));
            let fx = sx - x0 as f64;

            let c00 = sample_rgba(&radar.rgba, src_w, x0, y0);
            let c10 = sample_rgba(&radar.rgba, src_w, x1, y0);
            let c01 = sample_rgba(&radar.rgba, src_w, x0, y1);
            let c11 = sample_rgba(&radar.rgba, src_w, x1, y1);

            let dx = (u - 0.5) * 2.0;
            let vignette = (1.0 - (dx * dx + dy * dy) * 0.14).clamp(0.76, 1.0);
            let offset = (y * dest_w + x) * 4;

            for channel in 0..3 {
                let top = f64::from(c00[channel]) * (1.0 - fx) + f64::from(c10[channel]) * fx;
                let bottom = f64::from(c01[channel]) * (1.0 - fx) + f64::from(c11[channel]) * fx;
                let value = (top * (1.0 - fy) + bottom * fy) * vignette;
                dest[offset + channel] = value.round().clamp(0.0, 255.0) as u8;
            }
            dest[offset + 3] = 255;
        }
    }
}

fn sample_rgba(rgba: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let offset = (y * width + x) * 4;
    if offset + 4 <= rgba.len() {
        [
            rgba[offset],
            rgba[offset + 1],
            rgba[offset + 2],
            rgba[offset + 3],
        ]
    } else {
        [18, 25, 38, 255]
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn draw_tactical_grid_background(dest: &mut [u8], width: usize, height: usize, bucket_tick: u64) {
    let shift = ((bucket_tick / TICK_BUCKET_SIZE) * 3) as usize % 24;
    for y in 0..height {
        let ny = y as f64 / height.max(1) as f64;
        for x in 0..width {
            let nx = x as f64 / width.max(1) as f64;
            let dx = nx - 0.5;
            let dy = ny - 0.5;
            let radial = (1.0 - (dx * dx + dy * dy) * 0.75).clamp(0.55, 1.0);
            let mut r = (18.0 + 10.0 * radial).round() as u8;
            let mut g = (25.0 + 16.0 * radial).round() as u8;
            let mut b = (38.0 + 26.0 * radial).round() as u8;

            let major_grid = (x + shift).is_multiple_of(24) || y.is_multiple_of(24);
            if major_grid {
                r = r.saturating_add(12);
                g = g.saturating_add(18);
                b = b.saturating_add(28);
            }
            let offset = (y * width + x) * 4;
            dest[offset] = r;
            dest[offset + 1] = g;
            dest[offset + 2] = b;
            dest[offset + 3] = 255;
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn draw_players_on_radar(
    dest: &mut [u8],
    width: usize,
    height: usize,
    frame: &ReplayFrame,
    focused_player: Option<&ReplayPlayer>,
    transform: &RadarTransformData,
    viewport: ViewportProjection,
) {
    let start_x = viewport.center_x - viewport.span_x * 0.5;
    let start_y = viewport.center_y - viewport.span_y * 0.5;
    let project = |player: &ReplayPlayer| -> (f64, f64) {
        let (rx, ry) = world_to_radar_px(player.position[0], player.position[1], transform);
        let sx = (rx - start_x) / viewport.span_x * width as f64;
        let sy = (ry - start_y) / viewport.span_y * height as f64;
        (sx, sy)
    };
    draw_player_markers(dest, width, height, frame, focused_player, project);
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn draw_players_on_world_grid(
    dest: &mut [u8],
    width: usize,
    height: usize,
    frame: &ReplayFrame,
    focused_player: Option<&ReplayPlayer>,
) {
    let center = focused_player.map_or((0.0, 0.0), |player| {
        (player.position[0], player.position[1])
    });
    let aspect = width as f64 / height.max(1) as f64;
    let span_y = 2_400.0;
    let span_x = span_y * aspect;
    let project = |player: &ReplayPlayer| -> (f64, f64) {
        let sx = ((player.position[0] - center.0) / span_x + 0.5) * width as f64;
        let sy = (0.5 - (player.position[1] - center.1) / span_y) * height as f64;
        (sx, sy)
    };
    draw_player_markers(dest, width, height, frame, focused_player, project);
}

fn draw_player_markers(
    dest: &mut [u8],
    width: usize,
    height: usize,
    frame: &ReplayFrame,
    focused_player: Option<&ReplayPlayer>,
    project: impl Fn(&ReplayPlayer) -> (f64, f64),
) {
    let focused_id = focused_player.map(|player| player.id.as_str());

    if let Some(focused) = focused_player {
        let origin = project(focused);
        draw_fov_cone(dest, width, height, origin, focused.yaw, 42.0, 36.0);
    }

    for player in &frame.players {
        if !player.alive {
            continue;
        }
        let is_focused = focused_id == Some(player.id.as_str());
        if is_focused {
            continue;
        }
        let (px, py) = project(player);
        let fill = match player.side {
            Some(ReplaySide::Ct) => [84, 165, 255, 235],
            Some(ReplaySide::T) => [245, 168, 66, 235],
            None => [164, 178, 198, 220],
        };
        draw_disc(dest, width, height, px, py, 3.6, [12, 18, 28, 220]);
        draw_disc(dest, width, height, px, py, 2.5, fill);
    }

    if let Some(focused) = focused_player {
        let (fx, fy) = project(focused);
        draw_disc(dest, width, height, fx, fy, 5.4, [245, 249, 255, 245]);
        draw_disc(dest, width, height, fx, fy, 3.8, [37, 99, 235, 255]);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn draw_fov_cone(
    dest: &mut [u8],
    width: usize,
    height: usize,
    origin: (f64, f64),
    yaw_deg: f64,
    radius: f64,
    half_angle_deg: f64,
) {
    let (cx, cy) = origin;
    // Source engine yaw is counter-clockwise from +X; screen Y grows downward.
    let yaw_rad = -yaw_deg.to_radians();
    let dir_x = yaw_rad.cos();
    let dir_y = yaw_rad.sin();
    let min_cos = half_angle_deg.to_radians().cos();

    let min_x = (cx - radius).floor().max(0.0) as usize;
    let max_x = ((cx + radius).ceil() as usize).min(width.saturating_sub(1));
    let min_y = (cy - radius).floor().max(0.0) as usize;
    let max_y = ((cy + radius).ceil() as usize).min(height.saturating_sub(1));

    for y in min_y..=max_y {
        let dy = y as f64 - cy;
        for x in min_x..=max_x {
            let dx = x as f64 - cx;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance < 2.0 || distance > radius {
                continue;
            }
            let dot = (dx * dir_x + dy * dir_y) / distance;
            if dot < min_cos {
                continue;
            }
            let falloff = (1.0 - distance / radius) * ((dot - min_cos) / (1.0 - min_cos).max(0.01));
            let alpha = (falloff * 0.42).clamp(0.0, 0.42);
            blend_pixel(dest, width, x, y, [59, 130, 246, (alpha * 255.0) as u8]);
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn draw_disc(
    dest: &mut [u8],
    width: usize,
    height: usize,
    cx: f64,
    cy: f64,
    radius: f64,
    color: [u8; 4],
) {
    let min_x = (cx - radius - 1.0).floor().max(0.0) as usize;
    let max_x = ((cx + radius + 1.0).ceil() as usize).min(width.saturating_sub(1));
    let min_y = (cy - radius - 1.0).floor().max(0.0) as usize;
    let max_y = ((cy + radius + 1.0).ceil() as usize).min(height.saturating_sub(1));

    for y in min_y..=max_y {
        let dy = y as f64 - cy;
        for x in min_x..=max_x {
            let dx = x as f64 - cx;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance <= radius + 0.7 {
                let coverage = (radius + 0.7 - distance).clamp(0.0, 1.0);
                let alpha = (f64::from(color[3]) * coverage).round() as u8;
                blend_pixel(dest, width, x, y, [color[0], color[1], color[2], alpha]);
            }
        }
    }
}

fn draw_camera_framing_overlay(dest: &mut [u8], width: usize, height: usize, camera_style: &str) {
    if width < 24 || height < 18 {
        return;
    }
    let bracket_color = match camera_style {
        "free" => [96, 165, 250, 175],
        "orbit" | "follow" => [147, 197, 253, 155],
        _ => [226, 232, 240, 110],
    };
    let pad = 6_usize.min(width / 6).min(height / 4);
    let len = 8_usize.min(width / 8).min(height / 5);

    // Subtle corner brackets to distinguish live Demo camera preview tiles cleanly.
    for delta in 0..len {
        blend_pixel(dest, width, pad + delta, pad, bracket_color);
        blend_pixel(dest, width, pad, pad + delta, bracket_color);

        blend_pixel(dest, width, width - 1 - pad - delta, pad, bracket_color);
        blend_pixel(dest, width, width - 1 - pad, pad + delta, bracket_color);

        blend_pixel(dest, width, pad + delta, height - 1 - pad, bracket_color);
        blend_pixel(dest, width, pad, height - 1 - pad - delta, bracket_color);

        blend_pixel(
            dest,
            width,
            width - 1 - pad - delta,
            height - 1 - pad,
            bracket_color,
        );
        blend_pixel(
            dest,
            width,
            width - 1 - pad,
            height - 1 - pad - delta,
            bracket_color,
        );
    }
}

#[allow(clippy::cast_possible_truncation)]
fn blend_pixel(dest: &mut [u8], width: usize, x: usize, y: usize, color: [u8; 4]) {
    let offset = (y * width + x) * 4;
    if offset + 4 > dest.len() {
        return;
    }
    let alpha = u16::from(color[3]);
    let inv = 255_u16 - alpha;
    for channel in 0..3 {
        let blended =
            (u16::from(dest[offset + channel]) * inv + u16::from(color[channel]) * alpha + 127)
                / 255;
        dest[offset + channel] = blended as u8;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use async_trait::async_trait;
    use chrono::Utc;
    use uuid::Uuid;
    use vibe_cs_application::{
        AnalysisCancellation, AnalysisPort, AnalysisProgressReporter, MapGeometryCacheSummary,
        RadarImageData, RadarOverviewData, ReplayCacheCleanup, ReplayCacheStatus, ReplayPayload,
    };
    use vibe_cs_domain::{
        AnalysisInputFingerprint, DemoRecord, DemoStatus, HeatPoint, MatchAnalysis,
    };

    use super::*;

    #[derive(Debug)]
    struct StubAnalysis {
        frames: Option<Vec<ReplayFrame>>,
    }

    #[async_trait]
    impl AnalysisPort for StubAnalysis {
        async fn validate_input(
            &self,
            _demo: DemoRecord,
            _cancellation: AnalysisCancellation,
        ) -> Result<AnalysisInputFingerprint, DomainError> {
            Err(DomainError::DependencyUnavailable("stub".to_owned()))
        }

        async fn analyze(
            &self,
            _demo: DemoRecord,
            _progress: Arc<dyn AnalysisProgressReporter>,
            _cancellation: AnalysisCancellation,
        ) -> Result<MatchAnalysis, DomainError> {
            Err(DomainError::DependencyUnavailable("stub".to_owned()))
        }

        async fn replay(&self, _demo: DemoRecord) -> Result<ReplayPayload, DomainError> {
            Err(DomainError::DependencyUnavailable("stub".to_owned()))
        }

        async fn cached_replay_frames_from_run(
            &self,
            _run_id: Uuid,
            _start_tick: u64,
            _end_tick: u64,
        ) -> Result<Option<Vec<ReplayFrame>>, DomainError> {
            Ok(self.frames.clone())
        }

        async fn heatmap(&self, _demo: DemoRecord) -> Result<Vec<HeatPoint>, DomainError> {
            Ok(Vec::new())
        }

        async fn replay_cache_status(&self) -> Result<ReplayCacheStatus, DomainError> {
            Err(DomainError::DependencyUnavailable("stub".to_owned()))
        }

        async fn clear_replay_cache(&self) -> Result<ReplayCacheCleanup, DomainError> {
            Err(DomainError::DependencyUnavailable("stub".to_owned()))
        }
    }

    #[derive(Debug)]
    struct StubSourceAssets {
        radar: Option<RadarOverviewData>,
    }

    #[async_trait]
    impl SourceAssetPort for StubSourceAssets {
        async fn radar_overview(&self, map_name: String) -> Result<RadarOverviewData, DomainError> {
            self.radar.clone().ok_or_else(|| {
                DomainError::DependencyUnavailable(format!("no radar for {map_name}"))
            })
        }

        async fn hud_icons(&self) -> Result<BTreeMap<String, String>, DomainError> {
            Ok(BTreeMap::new())
        }

        async fn map_geometry_cache(&self) -> Result<MapGeometryCacheSummary, DomainError> {
            Ok(MapGeometryCacheSummary { files: 0, bytes: 0 })
        }

        async fn clear_map_geometry_cache(&self) -> Result<(), DomainError> {
            Ok(())
        }
    }

    fn fixture_radar_png() -> Vec<u8> {
        let mut rgba = vec![0_u8; 64 * 64 * 4];
        for y in 0..64_usize {
            for x in 0..64_usize {
                let offset = (y * 64 + x) * 4;
                rgba[offset] = 40 + u8::try_from(x * 2).unwrap_or(0);
                rgba[offset + 1] = 56 + u8::try_from(y * 2).unwrap_or(0);
                rgba[offset + 2] = 74;
                rgba[offset + 3] = 255;
            }
        }
        encode_rgba_png(64, 64, &rgba).expect("fixture radar png")
    }

    async fn seed_demo(storage: &Storage, map_name: &str) -> Uuid {
        let demo_id = Uuid::new_v4();
        let now = Utc::now();
        let sha256 = "a".repeat(64);
        let demo = DemoRecord {
            id: demo_id,
            file_name: "match.dem".to_owned(),
            display_name: "Match".to_owned(),
            path: "C:/demos/match.dem".to_owned(),
            source: "local".to_owned(),
            status: DemoStatus::Ready,
            map_name: Some(map_name.to_owned()),
            match_date: None,
            duration_seconds: Some(1800.0),
            total_rounds: Some(24),
            team_a_name: Some("CT".to_owned()),
            team_b_name: Some("T".to_owned()),
            team_a_score: Some(13),
            team_b_score: Some(11),
            player_names: vec!["NiKo".to_owned()],
            file_size: 1024,
            content_sha256: Some(sha256.clone()),
            remark: String::new(),
            created_at: now,
            updated_at: now,
        };
        storage.put_demo(demo).await.expect("put demo");
        let fingerprint = AnalysisInputFingerprint { sha256, size: 1024 };
        storage
            .set_demo_status(demo_id, DemoStatus::Discovered)
            .await
            .expect("discovered");
        let run_id = storage
            .start_analysis_run(demo_id)
            .await
            .expect("run")
            .run
            .id;
        storage
            .bind_analysis_run_input(run_id, fingerprint.clone())
            .await
            .expect("bind");
        storage
            .mark_analysis_parser_started(run_id)
            .await
            .expect("parser");
        storage
            .mark_analysis_input_revalidation_started(run_id)
            .await
            .expect("revalidate");
        storage
            .mark_analysis_projection_started(run_id)
            .await
            .expect("project");
        let analysis = MatchAnalysis {
            demo_id,
            map_name: map_name.to_owned(),
            tick_rate: 64.0,
            duration_seconds: 1800.0,
            verified_total_ticks: Some(115_200),
            teams: Vec::new(),
            players: Vec::new(),
            rounds: Vec::new(),
            highlights: Vec::new(),
            timeline_events: BTreeMap::new(),
        };
        storage
            .complete_analysis_run(run_id, analysis, fingerprint)
            .await
            .expect("complete");
        demo_id
    }

    #[tokio::test]
    async fn gracefully_degrades_without_vpk_and_caches_on_disk_by_fingerprint() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let demo_id = seed_demo(&storage, "de_mirage").await;
        let cache_dir = tempfile::tempdir().expect("cache dir");
        let service = DemoPreviewThumbnailService::new(
            storage,
            Arc::new(StubAnalysis { frames: None }),
            Arc::new(StubSourceAssets { radar: None }),
            Some(cache_dir.path().to_path_buf()),
        );

        let request = DemoPreviewThumbnailRequest {
            demo_id,
            tick: 1005,
            player_id: Some("76561198000000001".to_owned()),
            camera_style: "pov".to_owned(),
            camera_fingerprint: None,
            width: 192,
            height: 108,
        };

        let first = service
            .render_thumbnail(request.clone())
            .await
            .expect("first thumbnail");
        assert!(!first.cached);
        assert!(first.png.starts_with(PNG_SIGNATURE));

        // Same bucket (1005 and 1007 both quantize to 992) hits the disk cache.
        let second = service
            .render_thumbnail(DemoPreviewThumbnailRequest {
                tick: 1007,
                ..request.clone()
            })
            .await
            .expect("second thumbnail");
        assert!(second.cached);
        assert_eq!(first.etag, second.etag);
        assert_eq!(first.png, second.png);

        // Changing camera fingerprint produces a distinct cache key and fresh render.
        let third = service
            .render_thumbnail(DemoPreviewThumbnailRequest {
                camera_style: "free".to_owned(),
                camera_fingerprint: Some("cam_v2".to_owned()),
                ..request
            })
            .await
            .expect("third thumbnail");
        assert!(!third.cached);
        assert_ne!(first.etag, third.etag);
    }

    #[tokio::test]
    async fn composites_radar_and_replay_players_when_available() {
        let storage = Storage::open_in_memory().await.expect("storage");
        let demo_id = seed_demo(&storage, "de_inferno").await;
        let cache_dir = tempfile::tempdir().expect("cache dir");
        let frame = ReplayFrame {
            tick: 1008,
            players: vec![
                ReplayPlayer {
                    id: "p1".to_owned(),
                    name: "NiKo".to_owned(),
                    team: "A".to_owned(),
                    position: [-1000.0, 2000.0, 128.0],
                    yaw: 45.0,
                    pitch: 0.0,
                    health: 100,
                    armor: 100,
                    alive: true,
                    weapon: "ak47".to_owned(),
                    input: None,
                    side: Some(ReplaySide::Ct),
                    character: None,
                    duck: 0.0,
                    weapon_item: None,
                    weapon_paint: None,
                    motion: None,
                    pose: None,
                    view: None,
                    inventory: None,
                },
                ReplayPlayer {
                    id: "p2".to_owned(),
                    name: "Enemy".to_owned(),
                    team: "B".to_owned(),
                    position: [-940.0, 2050.0, 128.0],
                    yaw: -135.0,
                    pitch: 0.0,
                    health: 100,
                    armor: 100,
                    alive: true,
                    weapon: "m4a1".to_owned(),
                    input: None,
                    side: Some(ReplaySide::T),
                    character: None,
                    duck: 0.0,
                    weapon_item: None,
                    weapon_paint: None,
                    motion: None,
                    pose: None,
                    view: None,
                    inventory: None,
                },
            ],
            projectiles: Vec::new(),
            weapon_fires: Vec::new(),
            bomb: None,
        };
        let radar = RadarOverviewData {
            map_name: "de_inferno".to_owned(),
            transform: Some(RadarTransformData {
                position_x: -2000.0,
                position_y: 3000.0,
                scale: 32.0,
                rotate: false,
                zoom: None,
            }),
            image: Some(RadarImageData {
                bytes: fixture_radar_png(),
                content_type: "image/png".to_owned(),
                browser_displayable: true,
            }),
        };
        let service = DemoPreviewThumbnailService::new(
            storage,
            Arc::new(StubAnalysis {
                frames: Some(vec![frame]),
            }),
            Arc::new(StubSourceAssets { radar: Some(radar) }),
            Some(cache_dir.path().to_path_buf()),
        );

        let result = service
            .render_thumbnail(DemoPreviewThumbnailRequest {
                demo_id,
                tick: 1008,
                player_id: Some("p1".to_owned()),
                camera_style: "pov".to_owned(),
                camera_fingerprint: None,
                width: 192,
                height: 108,
            })
            .await
            .expect("radar thumbnail");
        assert!(!result.cached);
        assert!(result.png.starts_with(PNG_SIGNATURE));
        let decoded = decode_png_rgba(&result.png, None).expect("decode output png");
        assert_eq!(decoded.width, 192);
        assert_eq!(decoded.height, 108);
    }
}
