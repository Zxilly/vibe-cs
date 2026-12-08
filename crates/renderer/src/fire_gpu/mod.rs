//! Authentic CS2 Molotov & Incendiary Ground Fire System (`GroundFireSystem`).
//!
//! Faithful native Vulkan `wgpu` port of CS2's inferno pipeline (`968dc392`):
//! - Preserves per-sequence `SHEET` metadata (`id`, `total_time`, weighted frame `duration`,
//!   `cropped`/`uncropped` UV framing) and filters sequences by `seq.id` matching CS2's authored
//!   `.vpcf_c` graphs.
//! - Renders in 3 authentic passes via `shaders/fire.wgsl`:
//!   1. **Projected Ground Inferno Field** (`inferno_pc_50_ps`): reconstructs opaque floor/stair/crate
//!      world positions from `scene_depth` + `inv_view_proj`, evaluates up to 64 active flame sites,
//!      modulates with CS2's 128³ Worley-Perlin `smoke_noise_3d`, and scorches/glows the ground.
//!   2. **Additive Fire Core**: `fire_gradient` blackbody & `incendiary_center_gradient` teal-cyan
//!      flames (`MolotovMain`, `MolotovCenter`, `MolotovWarm`, `MolotovGas`, `IncendiaryFlame`,
//!      `IncendiaryCenter`, `IncendiaryGas`, `CtIgnitionBurst`, `CtIgnitionSpray`).
//!   3. **Alpha-Blended Perimeter Outline Trails**: outward-tilted rising flame ribbons rendered
//!      with premultiplied alpha (`One`, `OneMinusSrcAlpha`, `cover = 0.45`) AFTER the additive core,
//!      running CS2's exact `outline_gradient` (Molotov deep blue -> purple/violet -> crimson ->
//!      orange -> gold -> cream; Incendiary cyan -> sulfur gold -> pale gold).
//! - Smoke proximity attenuation & dynamic flickering point lights for `shadows_gpu`.

mod coverage;
mod emit_incendiary;
mod emit_molotov;
mod emit_perimeter;
mod gpu_types;
mod haze;
mod math;
mod pipeline;
mod render;
mod simulation;
mod soot;
mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_coverage;

use vibe_cs_source_assets::{NativeFireTemplate, NativeUtilitySprites};

use crate::{
    fx_gpu::{DynamicPointLight, GpuSpriteSheet},
    gpu::GpuContext,
    smoke_gpu::SmokeBloomSlot,
};

use gpu_types::{
    FireBatch, FireBloomSmokeUniforms, FireFrameUniforms, FireSpriteVertex, InfernoFieldUniforms,
};
use pipeline::FirePipelines;
use types::{
    ActiveFireField, FIRE_SHEET_COUNT, FireSequencePool, MAX_ACTIVE_FIRE_FIELDS,
    MAX_BLOOM_SMOKE_SLOTS, MAX_FIRE_QUADS,
};

pub use soot::HeatHazeColumn;
pub use types::{
    FireKind, FireOrientation, FireParticle, FireShaderKind, FireSheetId, GroundFireInput,
};

/// Complete CS2 Molotov & Incendiary Ground Fire GPU System (`shaders/fire.wgsl`).
pub struct GroundFireSystem {
    pipelines: FirePipelines,
    sheet_bgs: Vec<wgpu::BindGroup>,
    seq_pool: FireSequencePool,
    edge_template: Option<NativeFireTemplate>,
    filler_template: Option<NativeFireTemplate>,
    molotov_radiance: [f32; 4],
    has_native_sheets: bool,

    frame_buf: wgpu::Buffer,
    bloom_smoke_buf: wgpu::Buffer,
    field_bufs: Vec<wgpu::Buffer>,
    field_bgs: Vec<wgpu::BindGroup>,
    active_field_count: usize,
    sprite_vb: wgpu::Buffer,
    sprite_ib: wgpu::Buffer,

    active_fields: Vec<ActiveFireField>,
    bloom_smoke_slots: Vec<SmokeBloomSlot>,
    particles: Vec<FireParticle>,
    point_lights: Vec<DynamicPointLight>,
    heat_haze_columns: Vec<soot::HeatHazeColumn>,
    extinguish_latch: coverage::ExtinguishLatch,
    cpu_verts: Vec<FireSpriteVertex>,
    cpu_indices: Vec<u32>,
    batches: Vec<FireBatch>,
    prepared_frame_bg: Option<wgpu::BindGroup>,
}

impl std::fmt::Debug for GroundFireSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroundFireSystem")
            .field("particles", &self.particles.len())
            .field("active_fields", &self.active_fields.len())
            .field("point_lights", &self.point_lights.len())
            .field("has_native_sheets", &self.has_native_sheets)
            .field("has_snap_templates", &self.edge_template.is_some())
            .finish_non_exhaustive()
    }
}

impl GroundFireSystem {
    /// Creates a `GroundFireSystem` using real CS2 fire sprite sheets and SNAP fire templates.
    pub fn new(gpu: &GpuContext, sprites: &NativeUtilitySprites, sample_count: u32) -> Self {
        let pipelines = FirePipelines::new(gpu, sample_count);
        // Temporary dummy layout for `GpuSpriteSheet::from_native_with_srgb` compatibility;
        // `GroundFireSystem` binds via `pipelines.sheet_bgl` (`@binding(1)`).
        let dummy_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("fire-sheet-compat-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });
        let sheets = vec![
            GpuSpriteSheet::from_native_with_srgb(gpu, &dummy_bgl, &sprites.fire, true, "fire-main"),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.molotov_outline,
                true,
                "fire-molo-outline",
            ),
            // `incendiary_outline` (`fire_small_sim_a_v02.vtex_c`) is HDR BC6H linear (`srgb = false`).
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.incendiary_outline,
                false,
                "fire-inc-outline",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.molotov_center,
                true,
                "fire-molo-center",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.incendiary_gas,
                true,
                "fire-inc-gas",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &dummy_bgl,
                &sprites.ct_ignition_burst,
                true,
                "fire-ct-burst",
            ),
        ];

        let warm = sprites.particles.get("molotovWarm");
        let gas = sprites.particles.get("molotovGas");
        let molotov_radiance = [
            warm.and_then(|p| p.overbright).unwrap_or(6.0),
            warm.and_then(|p| p.bloom_overbright).unwrap_or(4.0),
            gas.and_then(|p| p.overbright).unwrap_or(3.0),
            gas.and_then(|p| p.bloom_overbright).unwrap_or(4.0),
        ];
        let has_native_sheets = sheets.iter().all(|s| s.has_native_texture);

        Self::from_parts(
            gpu,
            pipelines,
            &sheets,
            Some(sprites.fire_edge.clone()),
            Some(sprites.fire_filler.clone()),
            molotov_radiance,
            has_native_sheets,
        )
    }

    /// Creates a procedural fallback `GroundFireSystem` (for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let pipelines = FirePipelines::new(gpu, sample_count);
        let dummy_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("fire-proc-compat-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });
        let sheets: Vec<GpuSpriteSheet> = (0..FIRE_SHEET_COUNT)
            .map(|i| {
                let mut s = GpuSpriteSheet::procedural(gpu, &dummy_bgl, &format!("fire-proc-{i}"));
                s.has_native_texture = false;
                s
            })
            .collect();
        Self::from_parts(
            gpu,
            pipelines,
            &sheets,
            None,
            None,
            [6.0, 4.0, 3.0, 4.0],
            false,
        )
    }

    fn from_parts(
        gpu: &GpuContext,
        pipelines: FirePipelines,
        sheets: &[GpuSpriteSheet],
        edge_template: Option<NativeFireTemplate>,
        filler_template: Option<NativeFireTemplate>,
        molotov_radiance: [f32; 4],
        has_native_sheets: bool,
    ) -> Self {
        let device = &gpu.device;

        // Filter sequences by CS2 `seq.id` matching `968dc392:groundFireSprites.ts` `FIRE_SHEET_MAX_ID`.
        let seq_pool = FireSequencePool {
            main: sheets[FireSheetId::MainFire as usize].filtered_sequences(Some(2)),
            molotov_warm: sheets[FireSheetId::MainFire as usize].filtered_sequences(Some(7)),
            molotov_center: sheets[FireSheetId::MolotovCenter as usize].filtered_sequences(Some(3)),
            molotov_outline: sheets[FireSheetId::MolotovOutline as usize]
                .filtered_sequences(Some(3)),
            incendiary_outline: sheets[FireSheetId::IncendiaryOutline as usize]
                .filtered_sequences(Some(3)),
            incendiary_center: sheets[FireSheetId::IncendiaryOutline as usize]
                .filtered_sequences(Some(5)),
            incendiary_fire: sheets[FireSheetId::IncendiaryOutline as usize]
                .filtered_sequences(None),
            incendiary_gas: sheets[FireSheetId::IncendiaryGas as usize].filtered_sequences(None),
            ct_ignition_burst: sheets[FireSheetId::CtIgnitionBurst as usize]
                .filtered_sequences(Some(7)),
        };

        let sheet_bgs: Vec<wgpu::BindGroup> = sheets
            .iter()
            .enumerate()
            .map(|(i, s)| pipelines.create_sheet_bg(device, &s.view, &format!("fire-sheet-bg-{i}")))
            .collect();

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-frame-uniforms"),
            size: std::mem::size_of::<FireFrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bloom_smoke_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-bloom-smoke-uniforms"),
            size: std::mem::size_of::<FireBloomSmokeUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut field_bufs = Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS);
        let mut field_bgs = Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS);
        for i in 0..MAX_ACTIVE_FIRE_FIELDS {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("fire-field-u-{i}")),
                size: std::mem::size_of::<InfernoFieldUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("fire-field-bg-{i}")),
                layout: &pipelines.field_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                }],
            });
            field_bufs.push(buf);
            field_bgs.push(bg);
        }

        let sprite_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-sprite-vb"),
            size: (MAX_FIRE_QUADS * 4 * std::mem::size_of::<FireSpriteVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-sprite-ib"),
            size: (MAX_FIRE_QUADS * 6 * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipelines,
            sheet_bgs,
            seq_pool,
            edge_template,
            filler_template,
            molotov_radiance,
            has_native_sheets,
            frame_buf,
            bloom_smoke_buf,
            field_bufs,
            field_bgs,
            active_field_count: 0,
            sprite_vb,
            sprite_ib,
            active_fields: Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS),
            bloom_smoke_slots: Vec::with_capacity(MAX_BLOOM_SMOKE_SLOTS),
            particles: Vec::with_capacity(768),
            point_lights: Vec::with_capacity(16),
            heat_haze_columns: Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS),
            extinguish_latch: coverage::ExtinguishLatch::default(),
            cpu_verts: Vec::with_capacity(3072),
            cpu_indices: Vec::with_capacity(4608),
            batches: Vec::with_capacity(FIRE_SHEET_COUNT * 2),
            prepared_frame_bg: None,
        }
    }

    /// `true` while any inferno drives the heat-haze pass (gates the opaque scene-color copy).
    #[must_use]
    pub fn has_heat_haze(&self) -> bool {
        !self.heat_haze_columns.is_empty()
    }

    /// Hot-air columns above active infernos (empty when no fire burns, so haze is free).
    pub fn heat_haze_columns(&self) -> &[HeatHazeColumn] {
        &self.heat_haze_columns
    }

    /// Dynamic fire glow point lights emitted this frame for `shadows_gpu`.
    #[must_use]
    pub fn dynamic_point_lights(&self) -> &[DynamicPointLight] {
        &self.point_lights
    }

    /// Generated fire particles for the current frame.
    #[must_use]
    pub fn particles(&self) -> &[FireParticle] {
        &self.particles
    }

    /// Whether all 6 native CS2 `.vtex_c` fire sprite sheets uploaded cleanly to the GPU.
    #[must_use]
    pub fn has_native_sheets(&self) -> bool {
        self.has_native_sheets
    }

    /// Sets active volumetric smoke slots used to attenuate fire bloom transmission
    /// (`968dc392:fireBloomSmoke.ts`). Automatically populated by [`Self::update`] when a
    /// [`VolumetricSmokeSystem`] is provided.
    pub fn set_bloom_smoke_slots(&mut self, slots: &[SmokeBloomSlot]) {
        self.bloom_smoke_slots.clear();
        self.bloom_smoke_slots
            .extend(slots.iter().take(MAX_BLOOM_SMOKE_SLOTS).copied());
    }
}
