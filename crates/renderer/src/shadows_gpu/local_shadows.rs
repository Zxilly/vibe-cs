use glam::Vec3;
use vibe_cs_source_assets::{NativeLocalLight, NativeLocalLightKind};

use crate::{
    camera::{look_at_rh, perspective_rh, source_dir_to_world, source_to_world},
    map_gpu::{DrawBucket, GpuBatch, GpuDynamicProp},
    map_lighting_gpu::ExtendedDrawBucket,
};

use super::{
    CLIP_TO_TEX_WGPU, DynamicPointLight, LOCAL_ATLAS_VIEWPORTS, LOCAL_SHADOW_TILE_SIZE,
    MAX_DYNAMIC_POINT_LIGHTS, MAX_LOCAL_SHADOW_SLOTS, SUN_DIR_LEN_SQ_EPS, ShadowActorRenderList,
    ShadowCasterBounds, ShadowSystem,
    uniforms::LocalShadowSlotState,
};

const LOCAL_OMNI_FOV_DEG: f32 = 95.0;
const LOCAL_RECT_FOV_DEG: f32 = 110.0;
const LOCAL_SPOT_DEFAULT_FOV_DEG: f32 = 90.0;
const LOCAL_SPOT_MIN_FOV_DEG: f32 = 20.0;
const LOCAL_SPOT_MAX_FOV_DEG: f32 = 150.0;
const LOCAL_BARN_MIN_FOV_DEG: f32 = 30.0;
const LOCAL_BARN_MAX_FOV_DEG: f32 = 140.0;
const LOCAL_SPOT_CULL_MAX_DEG: f32 = 179.0;
const LOCAL_FULL_CONE_DEG: f32 = 180.0;
const LOCAL_MIN_NEAR: f32 = 4.0;
const LOCAL_MAX_NEAR: f32 = 16.0;
const LOCAL_NEAR_RANGE_SCALE: f32 = 0.02;
const LOCAL_MIN_FAR_MARGIN: f32 = 16.0;
const LOCAL_UP_POLE_THRESHOLD: f32 = 0.98;

impl ShadowSystem {
    /// Renders up to 4 selected local shadow-casting lights into the 2脳2 512px depth atlas.
    pub fn render_local_atlas(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        static_batches: &[GpuBatch],
        dynamic_props: &[GpuDynamicProp],
        actors: Option<ShadowActorRenderList<'_>>,
    ) {
        if self.active_local_count == 0 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow-local-2x2-atlas-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.local_depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });

        for (slot, &(vx, vy)) in LOCAL_ATLAS_VIEWPORTS
            .iter()
            .enumerate()
            .take(self.active_local_count)
        {
            let tile = LOCAL_SHADOW_TILE_SIZE;
            pass.set_viewport(vx as f32, vy as f32, tile as f32, tile as f32, 0.0, 1.0);
            pass.set_scissor_rect(vx, vy, tile, tile);

            if !static_batches.is_empty() {
                draw_map_shadow_batches(
                    &mut pass,
                    &self.map_opaque_pipeline,
                    &self.map_cutout_pipeline,
                    &self.local_pass_bgs[slot],
                    static_batches,
                );
            }
            for prop in dynamic_props {
                if prop.visible && !prop.batches.is_empty() {
                    draw_map_shadow_batches(
                        &mut pass,
                        &self.map_opaque_pipeline,
                        &self.map_cutout_pipeline,
                        &self.local_pass_bgs[slot],
                        &prop.batches,
                    );
                }
            }
            if let Some(actor_list) = actors {
                draw_actor_shadow_list(
                    &mut pass,
                    &self.actor_cutout_pipeline,
                    &self.local_pass_bgs[slot],
                    actor_list,
                );
            }
        }
    }
}

pub(super) fn draw_map_shadow_batches<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    opaque_pipeline: &'a wgpu::RenderPipeline,
    cutout_pipeline: &'a wgpu::RenderPipeline,
    pass_bg: &'a wgpu::BindGroup,
    batches: &'a [GpuBatch],
) {
    let mut current_cutout: Option<bool> = None;
    for batch in batches {
        if batch.overlay || batch.index_count == 0 {
            continue;
        }
        let is_cutout = match batch.material.bucket {
            ExtendedDrawBucket::Standard(DrawBucket::OpaqueFront | DrawBucket::OpaqueDouble) => {
                false
            }
            ExtendedDrawBucket::Standard(DrawBucket::CutoutFront | DrawBucket::CutoutDouble)
            | ExtendedDrawBucket::CutoutA2CFront
            | ExtendedDrawBucket::CutoutA2CDouble => true,
            ExtendedDrawBucket::Standard(
                DrawBucket::Blend | DrawBucket::Additive | DrawBucket::Multiply | DrawBucket::Mod2x,
            )
            | ExtendedDrawBucket::Water
            | ExtendedDrawBucket::Glass => continue,
        };
        if current_cutout != Some(is_cutout) {
            pass.set_pipeline(if is_cutout {
                cutout_pipeline
            } else {
                opaque_pipeline
            });
            pass.set_bind_group(0, pass_bg, &[]);
            current_cutout = Some(is_cutout);
        }
        pass.set_bind_group(1, &batch.material.bind_group, &[]);
        pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
        pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..batch.index_count, 0, 0..1);
    }
}

pub(super) fn draw_actor_shadow_list<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipeline: &'a wgpu::RenderPipeline,
    pass_bg: &'a wgpu::BindGroup,
    actor_list: ShadowActorRenderList<'a>,
) {
    if actor_list.draws.is_empty() {
        return;
    }
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, pass_bg, &[]);
    pass.set_bind_group(1, actor_list.skin_bg, &[]);
    for queued in actor_list.draws {
        let model = queued.model;
        pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
        pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for draw in &model.draws {
            if draw.additive || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend {
                continue;
            }
            pass.set_bind_group(2, &draw.material_bg, &[]);
            pass.draw_indexed(
                draw.first_index..draw.first_index + draw.index_count,
                0,
                queued.base_slot..queued.base_slot + 1,
            );
        }
    }
}

/// Computes perspective FOV in degrees for a Source 2 local light (matching `playerLocalShadows.ts`).
fn local_light_fov_deg(light: &NativeLocalLight) -> f32 {
    match light.kind {
        NativeLocalLightKind::Omni => LOCAL_OMNI_FOV_DEG,
        NativeLocalLightKind::Rect => LOCAL_RECT_FOV_DEG,
        NativeLocalLightKind::Spot => {
            let outer = light.shape_size.outer_angle;
            let raw = if outer > 0.0 {
                outer * 2.0
            } else {
                LOCAL_SPOT_DEFAULT_FOV_DEG
            };
            raw.clamp(LOCAL_SPOT_MIN_FOV_DEG, LOCAL_SPOT_MAX_FOV_DEG)
        }
        NativeLocalLightKind::Barn => {
            let s = &light.shape_size;
            let scale = 1.0 + light.range * s.inverse_near.max(0.0);
            let half_w = s.width * 0.5 * scale + s.shear[0].abs();
            let half_h = s.height * 0.5 * scale + s.shear[1].abs();
            let half_span = half_w.max(half_h);
            if half_span <= 0.0 || light.range <= 0.0 {
                LOCAL_OMNI_FOV_DEG
            } else {
                (2.0 * (half_span / light.range).atan())
                    .to_degrees()
                    .clamp(LOCAL_BARN_MIN_FOV_DEG, LOCAL_BARN_MAX_FOV_DEG)
            }
        }
    }
}

/// Checks whether a world-space caster sphere overlaps a local light's Source-space illumination box.
fn point_in_illumination_box(
    world_pos: Vec3,
    radius: f32,
    illum: Option<[[f32; 4]; 3]>,
) -> bool {
    let Some(rows) = illum else {
        return true;
    };
    // Invert `source_to_world(x, y, z) = (x, z, -y)` back to Source `(x, -z, y)`.
    let sx = world_pos.x;
    let sy = -world_pos.z;
    let sz = world_pos.y;
    for row in rows {
        let v = row[0] * sx + row[1] * sy + row[2] * sz + row[3];
        let row_scale = (row[0] * row[0] + row[1] * row[1] + row[2] * row[2]).sqrt();
        let pad = radius * row_scale;
        if v.abs() > 1.0 + pad {
            return false;
        }
    }
    true
}

/// Selects up to 4 most influential shadow-casting local lights around active casters / camera.
pub(super) fn select_local_shadow_lights(
    lights: &[NativeLocalLight],
    camera_eye: Vec3,
    casters: &[ShadowCasterBounds],
) -> Vec<LocalShadowSlotState> {
    struct Candidate<'a> {
        light_index: usize,
        light: &'a NativeLocalLight,
        position: Vec3,
        has_baked_shadow: bool,
        is_directional: bool,
        min_distance_sq: f32,
        priority: i32,
        centroid: Vec3,
    }

    let mut candidates = Vec::new();
    for (idx, light) in lights.iter().enumerate() {
        if !light.range.is_finite() || light.range <= 1.0 {
            continue;
        }
        let position = source_to_world(light.position);
        let is_directional = light.kind != NativeLocalLightKind::Omni;
        let light_dir = if is_directional {
            let d = source_dir_to_world(light.direction);
            if d.length_squared() < SUN_DIR_LEN_SQ_EPS {
                continue;
            }
            d
        } else {
            Vec3::NEG_Y
        };

        let spot_cos = if light.kind == NativeLocalLightKind::Spot
            && light.shape_size.outer_angle < LOCAL_FULL_CONE_DEG
        {
            light
                .shape_size
                .outer_angle
                .min(LOCAL_SPOT_CULL_MAX_DEG)
                .to_radians()
                .cos()
        } else {
            -1.0
        };

        let mut min_distance_sq = f32::INFINITY;
        let mut weight_sum = 0.0_f32;
        let mut centroid = Vec3::ZERO;

        if casters.is_empty() {
            // Camera-proximity fallback when no explicit player casters are provided.
            let d2 = position.distance_squared(camera_eye);
            let max_reach = light.range + 512.0;
            if d2 <= max_reach * max_reach {
                min_distance_sq = d2;
                centroid = camera_eye;
                weight_sum = 1.0;
            }
        } else {
            for caster in casters {
                let to_caster = caster.center - position;
                let dist_sq = to_caster.length_squared();
                let max_reach = light.range + caster.radius;
                if dist_sq > max_reach * max_reach {
                    continue;
                }
                if !point_in_illumination_box(caster.center, caster.radius, light.illumination) {
                    continue;
                }
                let dist = dist_sq.sqrt();
                if is_directional && dist > caster.radius {
                    let forward = to_caster.dot(light_dir);
                    if forward + caster.radius <= 0.0 {
                        continue;
                    }
                    if spot_cos > -1.0 && forward < dist * spot_cos - caster.radius {
                        continue;
                    }
                }
                if dist_sq < min_distance_sq {
                    min_distance_sq = dist_sq;
                }
                let w = 1.0 / (1.0 + dist / light.range);
                centroid += caster.center * w;
                weight_sum += w;
            }
        }

        if weight_sum <= 0.0 {
            continue;
        }
        centroid /= weight_sum;

        candidates.push(Candidate {
            light_index: idx,
            light,
            position,
            has_baked_shadow: light.baked_shadow_index.is_some(),
            is_directional,
            min_distance_sq,
            priority: light.priority.unwrap_or(0),
            centroid,
        });
    }

    candidates.sort_by(|a, b| {
        b.has_baked_shadow
            .cmp(&a.has_baked_shadow)
            .then_with(|| b.is_directional.cmp(&a.is_directional))
            .then_with(|| a.min_distance_sq.total_cmp(&b.min_distance_sq))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.light_index.cmp(&b.light_index))
    });

    candidates
        .into_iter()
        .take(MAX_LOCAL_SHADOW_SLOTS)
        .map(|cand| {
            let dir = if cand.light.kind == NativeLocalLightKind::Omni {
                let d = cand.centroid - cand.position;
                if d.length_squared() < 1e-6 {
                    Vec3::NEG_Y
                } else {
                    d.normalize()
                }
            } else {
                let d = source_dir_to_world(cand.light.direction);
                if d.length_squared() < 1e-6 {
                    Vec3::NEG_Y
                } else {
                    d
                }
            };
            let up = if dir.y.abs() > LOCAL_UP_POLE_THRESHOLD {
                Vec3::X
            } else {
                Vec3::Y
            };
            let fov_rad = local_light_fov_deg(cand.light).to_radians();
            let near = (cand.light.range * LOCAL_NEAR_RANGE_SCALE).clamp(LOCAL_MIN_NEAR, LOCAL_MAX_NEAR);
            let far = cand.light.range.max(near + LOCAL_MIN_FAR_MARGIN);
            let view = look_at_rh(cand.position, cand.position + dir, up);
            let proj = perspective_rh(fov_rad, 1.0, near, far);
            let light_view_proj = proj * view;
            let shadow_matrix = CLIP_TO_TEX_WGPU * light_view_proj;

            LocalShadowSlotState {
                light_index: cand.light_index as i32,
                light_view_proj,
                shadow_matrix,
                light_dir: dir,
            }
        })
        .collect()
}

/// Selects up to 4 nearest active combat point lights around `camera_eye`.
pub(super) fn select_dynamic_point_lights(
    lights: &[DynamicPointLight],
    camera_eye: Vec3,
) -> Vec<DynamicPointLight> {
    let mut active: Vec<(f32, DynamicPointLight)> = lights
        .iter()
        .copied()
        .filter(|l| {
            l.radius.is_finite()
                && l.radius > 0.1
                && l.intensity.is_finite()
                && l.intensity > 0.001
        })
        .map(|l| (l.position.distance_squared(camera_eye), l))
        .collect();
    active.sort_by(|a, b| a.0.total_cmp(&b.0));
    active
        .into_iter()
        .take(MAX_DYNAMIC_POINT_LIGHTS)
        .map(|(_, l)| l)
        .collect()
}
