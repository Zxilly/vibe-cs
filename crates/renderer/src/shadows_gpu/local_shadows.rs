use glam::Vec3;
use vibe_cs_source_assets::{NativeLocalLight, NativeLocalLightKind};

use crate::{
    camera::{look_at_rh, perspective_rh, source_dir_to_world, source_to_world},
    map_gpu::{DrawBucket, GpuBatch, GpuDynamicProp},
    map_lighting_gpu::ExtendedDrawBucket,
};

use super::{
    CLIP_TO_TEX_WGPU, DynamicPointLight, LOCAL_SHADOW_TILE_SIZE, MAX_DYNAMIC_POINT_LIGHTS,
    MAX_LOCAL_SHADOW_SLOTS, MAX_OMNI_SHADOW_CASTERS, SUN_DIR_LEN_SQ_EPS, ShadowActorRenderList,
    ShadowCasterBounds, ShadowSystem,
    omni_shadows::{
        LocalShadowSelection, OMNI_FACE_COUNT, OMNI_FACE_FOV_DEG, OmniShadowSlotState,
        atlas_tile_viewport, omni_face_tile,
    },
    uniforms::LocalShadowSlotState,
};

const LOCAL_BARN_FALLBACK_FOV_DEG: f32 = 95.0;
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
    /// Renders up to 4 directional and 2×6 omni local shadow-casting lights into the 4×4 512px
    /// (`2048×2048`) depth atlas.
    pub fn render_local_atlas(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        static_batches: &[GpuBatch],
        dynamic_props: &[GpuDynamicProp],
        actors: Option<ShadowActorRenderList<'_>>,
    ) {
        if self.active_local_count == 0 && self.active_omni_count == 0 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow-local-tiled-atlas-pass"),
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

        // Directional slots use tiles 0..=3; omni caster `o` face `f` uses tile `4 + 6 * o + f`.
        let omni_tiles = (0..self.active_omni_count)
            .flat_map(|o| (0..OMNI_FACE_COUNT).map(move |f| omni_face_tile(o, f)));
        for slot in (0..self.active_local_count).chain(omni_tiles) {
            let (vx, vy) = atlas_tile_viewport(slot);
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
    let mut bound_vb: Option<&wgpu::Buffer> = None;
    let mut bound_ib: Option<&wgpu::Buffer> = None;
    for batch in batches {
        if batch.overlay || batch.material.no_shadow_cast || batch.index_count == 0 {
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
        pass.set_bind_group(1, &batch.material.depth_bind_group, &[]);
        if bound_vb != Some(&batch.vertex_buffer) {
            pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
            bound_vb = Some(&batch.vertex_buffer);
        }
        if bound_ib != Some(&batch.index_buffer) {
            pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            bound_ib = Some(&batch.index_buffer);
        }
        pass.draw_indexed(
            batch.first_index..batch.first_index + batch.index_count,
            batch.base_vertex,
            0..1,
        );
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
        NativeLocalLightKind::Omni => OMNI_FACE_FOV_DEG,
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
                LOCAL_BARN_FALLBACK_FOV_DEG
            } else {
                (2.0 * (half_span / light.range).atan())
                    .to_degrees()
                    .clamp(LOCAL_BARN_MIN_FOV_DEG, LOCAL_BARN_MAX_FOV_DEG)
            }
        }
    }
}

/// Selects up to 4 most influential shadow-casting local lights around active casters / camera.
pub(super) fn select_local_shadow_lights(
    lights: &[NativeLocalLight],
    camera_eye: Vec3,
    casters: &[ShadowCasterBounds],
) -> LocalShadowSelection {
    struct Candidate<'a> {
        light_index: usize,
        light: &'a NativeLocalLight,
        position: Vec3,
        has_baked_shadow: bool,
        is_directional: bool,
        min_distance_sq: f32,
        priority: i32,
        shadow_map_size: u32,
    }

    let mut candidates = Vec::new();
    for (idx, light) in lights.iter().enumerate() {
        if !light.range.is_finite() || light.range <= 1.0 {
            continue;
        }
        // Only authored `castshadows == 1` lights render runtime shadow maps; baked-only (`2`)
        // and unshadowed (`0`) lights never claim an atlas slot.
        if !light.dynamic_shadows {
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

        if casters.is_empty() {
            // Camera-proximity fallback when no explicit player casters are provided.
            let d2 = position.distance_squared(camera_eye);
            let max_reach = light.range + 512.0;
            if d2 <= max_reach * max_reach {
                min_distance_sq = d2;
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
                weight_sum += w;
            }
        }

        if weight_sum <= 0.0 {
            continue;
        }

        candidates.push(Candidate {
            light_index: idx,
            light,
            position,
            has_baked_shadow: light.baked_shadow_index.is_some(),
            is_directional,
            min_distance_sq,
            priority: light.priority.unwrap_or(0),
            shadow_map_size: light.shadow_map_size.unwrap_or(0),
        });
    }

    candidates.sort_by(|a, b| {
        a.min_distance_sq
            .total_cmp(&b.min_distance_sq)
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| b.shadow_map_size.cmp(&a.shadow_map_size))
            .then_with(|| b.has_baked_shadow.cmp(&a.has_baked_shadow))
            .then_with(|| b.is_directional.cmp(&a.is_directional))
            .then_with(|| a.light_index.cmp(&b.light_index))
    });

    // Spot / Barn / Rect fill up to 4 single-frustum tiles; Omni lights fill up to 2 full-sphere
    // casters rendered as six 92-degree planar cube faces.
    let mut selection = LocalShadowSelection::default();
    for cand in candidates {
        let near =
            (cand.light.range * LOCAL_NEAR_RANGE_SCALE).clamp(LOCAL_MIN_NEAR, LOCAL_MAX_NEAR);
        let far = cand.light.range.max(near + LOCAL_MIN_FAR_MARGIN);
        if !cand.is_directional {
            if selection.omni.len() < MAX_OMNI_SHADOW_CASTERS {
                let slot =
                    OmniShadowSlotState::new(cand.light_index as i32, cand.position, near, far);
                selection.omni.push(slot);
            }
            continue;
        }
        if selection.directional.len() >= MAX_LOCAL_SHADOW_SLOTS {
            continue;
        }
        let d = source_dir_to_world(cand.light.direction);
        let dir = if d.length_squared() < 1e-6 {
            Vec3::NEG_Y
        } else {
            d
        };
        let up = if dir.y.abs() > LOCAL_UP_POLE_THRESHOLD {
            Vec3::X
        } else {
            Vec3::Y
        };
        let fov_rad = local_light_fov_deg(cand.light).to_radians();
        let view = look_at_rh(cand.position, cand.position + dir, up);
        let proj = perspective_rh(fov_rad, 1.0, near, far);
        let light_view_proj = proj * view;
        selection.directional.push(LocalShadowSlotState {
            light_index: cand.light_index as i32,
            light_view_proj,
            shadow_matrix: CLIP_TO_TEX_WGPU * light_view_proj,
            light_dir: dir,
        });
    }
    selection
}

/// Preserves previous-frame atlas tile indices for already-selected lights so lights that remain
/// in the active set do not swap atlas slots when their relative distances cross.
///
/// The returned slices remain densely packed in `0..len` (required by `shadow_sample.wgsl`'s
/// `0..count` slot loop) with zero hysteresis thresholds.
pub(super) fn stabilize_local_selection(
    selection: &mut LocalShadowSelection,
    prev_directional: &[i32; MAX_LOCAL_SHADOW_SLOTS],
    prev_omni: [i32; MAX_OMNI_SHADOW_CASTERS],
) {
    stabilize_slots(&mut selection.directional, prev_directional, |s| {
        s.light_index
    });
    stabilize_slots(&mut selection.omni, &prev_omni, |s| s.light_index);
}

fn stabilize_slots<T: Copy>(items: &mut Vec<T>, prev_ids: &[i32], id_of: fn(&T) -> i32) {
    let count = items.len();
    if count <= 1 {
        return;
    }
    let mut placed: Vec<Option<T>> = vec![None; count];
    let mut unplaced: Vec<T> = Vec::with_capacity(count);
    for &item in items.iter() {
        let id = id_of(&item);
        if let Some(prev_slot) = prev_ids.iter().position(|&p| p == id)
            && prev_slot < count
            && placed[prev_slot].is_none()
        {
            placed[prev_slot] = Some(item);
        } else {
            unplaced.push(item);
        }
    }
    let mut next_unplaced = unplaced.into_iter();
    for slot in &mut placed {
        if slot.is_none() {
            *slot = next_unplaced.next();
        }
    }
    items.clear();
    items.extend(placed.into_iter().flatten());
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
            l.radius.is_finite() && l.radius > 0.1 && l.intensity.is_finite() && l.intensity > 0.001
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

#[cfg(test)]
mod slot_stability_tests {
    use super::*;

    #[test]
    fn stabilize_local_selection_preserves_atlas_slots_across_distance_swaps() {
        let dir_slot = |light_index| LocalShadowSlotState {
            light_index,
            ..LocalShadowSlotState::default()
        };
        let omni_slot = |light_index| OmniShadowSlotState {
            light_index,
            ..OmniShadowSlotState::default()
        };
        let mut sel = LocalShadowSelection {
            // Frame N+1 sorted order swapped (7 before 3, 22 before 11), plus new light 9.
            directional: vec![dir_slot(7), dir_slot(3), dir_slot(9)],
            omni: vec![omni_slot(22), omni_slot(11)],
        };
        stabilize_local_selection(&mut sel, &[3, 7, 5, -1], [11, 22]);
        assert_eq!(
            sel.directional
                .iter()
                .map(|s| s.light_index)
                .collect::<Vec<_>>(),
            vec![3, 7, 9],
            "retained directional lights keep previous tiles; new light fills vacated slot 2"
        );
        assert_eq!(
            sel.omni.iter().map(|s| s.light_index).collect::<Vec<_>>(),
            vec![11, 22],
            "retained omni lights keep previous tiles without swapping"
        );
    }
}
