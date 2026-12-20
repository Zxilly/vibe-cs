//! Projected inferno fields, ignition bursts, ground fire sprites and smoke.
//!
//! The field and particle emitters share recorded site positions and birth
//! times. The floor pass reconstructs the receiving surface from scene depth.
//! The sprite passes add flame light, then blend the perimeter and soot.

mod animation;
mod emit_incendiary;
mod emit_molotov;
mod emit_perimeter;
mod emit_soot;
mod gpu_types;
mod heat_haze;
mod incendiary_fill;
mod inferno_influence;
mod math;
mod pipeline;
mod render;
mod simulation;
mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_soot;

use vibe_cs_source_assets::{NativeFireTemplate, NativeSpriteMotion, NativeUtilitySprites};

use crate::{
    decals_gpu::upload_native_texture_2d,
    fx_gpu::{DynamicPointLight, GpuSpriteSheet, create_sheet_bind_group},
    gpu::GpuContext,
};

use gpu_types::{FireBatch, FireFrameUniforms, FireSpriteVertex, InfernoFieldUniforms};
use heat_haze::FireHeatHaze;
use inferno_influence::InfernoInfluencePipelines;
use pipeline::FirePipelines;
use types::{
    ActiveFireField, FIRE_SHEET_COUNT, FireSequencePool, MAX_ACTIVE_FIRE_FIELDS, MAX_FIRE_QUADS,
};

pub use animation::FireFrame;
pub use types::{
    FireKind, FireOrientation, FireParticle, FireShaderKind, FireSheetId, GroundFireInput,
};

/// Complete CS2 Molotov & Incendiary Ground Fire GPU System (`shaders/fire.wgsl`).
pub struct GroundFireSystem {
    pipelines: FirePipelines,
    heat_haze: FireHeatHaze,
    inferno_influence: InfernoInfluencePipelines,
    sheet_bgs: Vec<wgpu::BindGroup>,
    seq_pool: FireSequencePool,
    edge_template: Option<NativeFireTemplate>,
    filler_template: Option<NativeFireTemplate>,
    molotov_radiance: [f32; 4],
    has_native_sheets: bool,

    frame_buf: wgpu::Buffer,
    field_bufs: Vec<wgpu::Buffer>,
    field_bgs: Vec<wgpu::BindGroup>,
    active_field_count: usize,
    sprite_vb: wgpu::Buffer,
    sprite_ib: wgpu::Buffer,

    active_fields: Vec<ActiveFireField>,
    particles: Vec<FireParticle>,
    point_lights: Vec<DynamicPointLight>,
    cpu_verts: Vec<FireSpriteVertex>,
    cpu_indices: Vec<u32>,
    batches: Vec<FireBatch>,
    prepared_frame_bg: Option<wgpu::BindGroup>,
    prepared_inferno_upscale_bg: Option<wgpu::BindGroup>,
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
        let pipelines = FirePipelines::new(gpu, sample_count, Some(&sprites.fire_noise));
        let sheets = vec![
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.fire,
                true,
                "fire-main",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.molotov_outline,
                true,
                "fire-molo-outline",
            ),
            // `incendiary_outline` (`fire_small_sim_a_v02.vtex_c`) is HDR BC6H linear (`srgb = false`).
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.incendiary_outline,
                false,
                "fire-inc-outline",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.molotov_center,
                true,
                "fire-molo-center",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.incendiary_gas,
                true,
                "fire-inc-gas",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.ct_ignition_burst,
                true,
                "fire-ct-burst",
            ),
            GpuSpriteSheet::from_native_with_srgb(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.incendiary_sparks,
                false,
                "fire-inc-sparks",
            ),
            GpuSpriteSheet::from_native(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.incendiary_surface,
                "fire-inc-surface",
            ),
            GpuSpriteSheet::from_native(
                gpu,
                &pipelines.sheet_bgl,
                &sprites.impact_flecks,
                "fire-impact-flecks",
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
            Some(sprites),
            molotov_radiance,
            has_native_sheets,
        )
    }

    /// Creates a procedural fallback `GroundFireSystem` (for headless tests or no-VPK fallback).
    pub fn new_procedural(gpu: &GpuContext, sample_count: u32) -> Self {
        let pipelines = FirePipelines::new(gpu, sample_count, None);
        let sheets: Vec<GpuSpriteSheet> = (0..FIRE_SHEET_COUNT)
            .map(|i| {
                let mut s = GpuSpriteSheet::procedural(
                    gpu,
                    &pipelines.sheet_bgl,
                    &format!("fire-proc-{i}"),
                );
                s.has_native_texture = false;
                s
            })
            .collect();
        Self::from_parts(gpu, pipelines, &sheets, None, [6.0, 4.0, 3.0, 4.0], false)
    }

    fn from_parts(
        gpu: &GpuContext,
        pipelines: FirePipelines,
        sheets: &[GpuSpriteSheet],
        sprites: Option<&NativeUtilitySprites>,
        molotov_radiance: [f32; 4],
        has_native_sheets: bool,
    ) -> Self {
        let device = &gpu.device;

        let edge_template = sprites.map(|s| s.fire_edge.clone());
        let filler_template = sprites.map(|s| s.fire_filler.clone());
        let motion: [Option<&NativeSpriteMotion>; FIRE_SHEET_COUNT] = match sprites {
            Some(s) => [
                Some(&s.fire_motion),
                Some(&s.fire_motion),
                Some(&s.incendiary_outline_motion),
                Some(&s.molotov_center_motion),
                Some(&s.incendiary_gas_motion),
                Some(&s.ct_ignition_burst_motion),
                Some(&s.incendiary_sparks_motion),
                None,
                None,
            ],
            None => [None; FIRE_SHEET_COUNT],
        };
        let flow_views: [Option<wgpu::TextureView>; FIRE_SHEET_COUNT] = std::array::from_fn(|i| {
            // The desaturated perimeter and main fire share fire_small_sim_b_mv.
            if i == FireSheetId::MolotovOutline as usize || !sheets[i].has_native_texture {
                return None;
            }
            upload_native_texture_2d(
                device,
                &gpu.queue,
                &motion[i]?.sheet.texture,
                false,
                gpu.has_bc_compression,
            )
        });
        let flow_view = |i| {
            let index = if i == FireSheetId::MolotovOutline as usize {
                FireSheetId::MainFire as usize
            } else {
                i
            };
            flow_views[index].as_ref()
        };
        let sequences = |id: FireSheetId, max_id| {
            let i = id as usize;
            let flow = motion[i].filter(|_| flow_view(i).is_some() && sheets[i].has_native_texture);
            sheets[i]
                .filtered_sequences(max_id)
                .into_iter()
                .map(|seq| animation::FireSequence::new(seq, flow))
                .collect::<Vec<_>>()
        };
        let flecks = &sheets[FireSheetId::ImpactFlecks as usize];
        let seq_pool = FireSequencePool {
            main: sequences(FireSheetId::MainFire, Some(2)),
            molotov_warm: sequences(FireSheetId::MainFire, Some(7)),
            molotov_center: sequences(FireSheetId::MolotovCenter, Some(3)),
            molotov_outline: sequences(FireSheetId::MolotovOutline, Some(3)),
            incendiary_outline: sequences(FireSheetId::IncendiaryOutline, Some(3)),
            incendiary_center: sequences(FireSheetId::IncendiaryOutline, Some(5)),
            incendiary_fire: sequences(FireSheetId::IncendiaryOutline, None),
            incendiary_gas: sequences(FireSheetId::IncendiaryGas, None),
            ct_ignition_burst: sequences(FireSheetId::CtIgnitionBurst, Some(7)),
            incendiary_sparks: sequences(FireSheetId::IncendiarySparks, Some(3)),
            incendiary_surface: sequences(FireSheetId::IncendiarySurface, Some(3)),
            impact_flecks: flecks
                .filtered_sequences(Some(39))
                .into_iter()
                .filter(|s| s.id >= 15 || !flecks.has_native_texture)
                .map(|s| animation::FireSequence::new(s, None))
                .collect(),
        };

        let sheet_bgs: Vec<wgpu::BindGroup> = sheets
            .iter()
            .enumerate()
            .map(|(i, sheet)| {
                if let Some(flow) = flow_view(i) {
                    create_sheet_bind_group(
                        device,
                        &pipelines.sheet_bgl,
                        [&sheet.view, flow, &sheet.view],
                        &format!("fire-sheet-bg-{i}"),
                    )
                } else {
                    sheet.bind_group.clone()
                }
            })
            .collect();

        let frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fire-frame-uniforms"),
            size: std::mem::size_of::<FireFrameUniforms>() as u64,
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
                    binding: 2,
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
            heat_haze: FireHeatHaze::new(gpu, pipelines.samples),
            inferno_influence: InfernoInfluencePipelines::new(
                gpu,
                &pipelines.field_bgl,
                pipelines.samples,
            ),
            pipelines,
            sheet_bgs,
            seq_pool,
            edge_template,
            filler_template,
            molotov_radiance,
            has_native_sheets,
            frame_buf,
            field_bufs,
            field_bgs,
            active_field_count: 0,
            sprite_vb,
            sprite_ib,
            active_fields: Vec::with_capacity(MAX_ACTIVE_FIRE_FIELDS),
            particles: Vec::with_capacity(768),
            point_lights: Vec::with_capacity(16),
            cpu_verts: Vec::with_capacity(3072),
            cpu_indices: Vec::with_capacity(4608),
            batches: Vec::with_capacity(FIRE_SHEET_COUNT * 2),
            prepared_frame_bg: None,
            prepared_inferno_upscale_bg: None,
        }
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
}
