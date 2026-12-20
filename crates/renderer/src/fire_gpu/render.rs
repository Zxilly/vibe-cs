use glam::{Mat4, Vec3};

use super::{
    GroundFireSystem,
    gpu_types::{FireBatch, FireFrameUniforms, FireSpriteVertex, InfernoFieldUniforms},
    math::lerp,
    types::{
        FIRE_SHEET_COUNT, FireOrientation, FireParticle, FireShaderKind, INFERNO_MAX_SITES,
        MAX_ACTIVE_FIRE_FIELDS, MAX_FIRE_QUADS,
    },
};
use crate::fx_gpu::FxRenderParams;

impl GroundFireSystem {
    /// The smoke texture is the current frame's raymarch output. Its contents
    /// are consumed only by the sprite passes, scheduled after the raymarch.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &FxRenderParams,
        inv_view_proj: Mat4,
        viewport_rect: [f32; 4],
        scene_depth_view: Option<&wgpu::TextureView>,
        smoke_moments: Option<&wgpu::TextureView>,
    ) {
        let frame_u = FireFrameUniforms {
            view_proj: params.view_proj.to_cols_array_2d(),
            inv_view_proj: inv_view_proj.to_cols_array_2d(),
            eye_pos: [
                params.eye_pos.x,
                params.eye_pos.y,
                params.eye_pos.z,
                params.time_sec,
            ],
            depth_params: [
                params.z_near,
                params.z_far,
                if params.soft_depth_enabled && scene_depth_view.is_some() {
                    1.0
                } else {
                    0.0
                },
                if smoke_moments.is_some() { 1.0 } else { 0.0 },
            ],
            viewport_rect,
            clip_plane: params.clip_plane,
            molotov_radiance: self.molotov_radiance,
            sprite_sun: params.sun_color.extend(0.0).to_array(),
            sprite_ambient: spritecard_ambient(params.sky_color, params.ground_color)
                .extend(SOOT_DIFFUSE_AMOUNT)
                .to_array(),
        };
        queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&frame_u));

        self.prepared_frame_bg = Some(self.pipelines.create_frame_bg(
            device,
            &self.frame_buf,
            scene_depth_view,
            smoke_moments,
        ));

        // 1) Upload active projected ground inferno fields (`inferno_pc_50_ps`).
        self.active_field_count = self.active_fields.len().min(MAX_ACTIVE_FIRE_FIELDS);
        for (i, field) in self
            .active_fields
            .iter()
            .take(self.active_field_count)
            .enumerate()
        {
            let mut sites = [[0.0_f32; 4]; INFERNO_MAX_SITES];
            for (s_idx, &site) in field.sites.iter().take(INFERNO_MAX_SITES).enumerate() {
                sites[s_idx] = site;
            }
            let u = InfernoFieldUniforms {
                sites,
                params: [
                    field.sites.len() as f32,
                    field.fire_age,
                    field.strength,
                    0.0,
                ],
                box_min: [field.box_min.x, field.box_min.y, field.box_min.z, 0.0],
                box_max: [field.box_max.x, field.box_max.y, field.box_max.z, 0.0],
            };
            queue.write_buffer(&self.field_bufs[i], 0, bytemuck::bytes_of(&u));
        }

        // 2) Pack sprite quads in two phases:
        //    Phase A (`outline_pass == false`): Additive core flames (`MainFire`, `MolotovCenter`, etc.)
        //    Phase B (`outline_pass == true`): Alpha-blended blackbody-red / cyan perimeter outline trails!
        self.cpu_verts.clear();
        self.cpu_indices.clear();
        self.batches.clear();

        for outline_pass in [false, true] {
            for sheet_idx in 0..FIRE_SHEET_COUNT {
                let idx_start = self.cpu_indices.len() as u32;
                for p in &self.particles {
                    if (p.sheet as usize) != sheet_idx
                        || p.shader_kind.is_outline_alpha_pass() != outline_pass
                    {
                        continue;
                    }
                    if self.cpu_indices.len() / 6 >= MAX_FIRE_QUADS {
                        break;
                    }
                    if p.shader_kind == FireShaderKind::ImpactDebris
                        && p.pos_world.distance_squared(params.eye_pos) > 1700.0 * 1700.0
                    {
                        continue;
                    }
                    let mut color = p.color;
                    // Angular near-camera fade matching `968dc392:utilityEffectShaders.ts` lines 688-717.
                    if p.angular_radius > 0.0 {
                        let dist = (params.eye_pos - p.pos_world).length().max(1e-4);
                        let ratio = p.angular_radius / dist;
                        let (lo, hi) = if p.shader_kind == FireShaderKind::CtIgnitionBurst {
                            (0.8_f32, 0.925_f32)
                        } else {
                            (0.45_f32, 0.575_f32)
                        };
                        let ang_fade = if ratio <= lo {
                            1.0
                        } else if ratio >= hi {
                            0.0
                        } else {
                            (hi - ratio) / (hi - lo)
                        };
                        color[0] *= ang_fade;
                        color[1] *= ang_fade;
                        color[2] *= ang_fade;
                        color[3] *= ang_fade;
                        if color[3] < (1.0 / 255.0) {
                            continue;
                        }
                    }

                    let v_params = [
                        p.shader_kind as u32 as f32,
                        p.extra,
                        p.shader_kind.cover(),
                        p.shader_kind.depth_fade_width(),
                    ];

                    append_fire_quad(
                        &mut self.cpu_verts,
                        &mut self.cpu_indices,
                        p,
                        color,
                        v_params,
                        params,
                    );
                }
                let idx_count = self.cpu_indices.len() as u32 - idx_start;
                if idx_count > 0 {
                    self.batches.push(FireBatch {
                        sheet_idx,
                        index_start: idx_start,
                        index_count: idx_count,
                        outline_pass,
                    });
                }
            }
        }

        if !self.cpu_verts.is_empty() {
            queue.write_buffer(&self.sprite_vb, 0, bytemuck::cast_slice(&self.cpu_verts));
            queue.write_buffer(&self.sprite_ib, 0, bytemuck::cast_slice(&self.cpu_indices));
        }
    }

    /// Project the ground field directly on frames without the depth prepass.
    pub fn render_field<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        if self.active_field_count > 0 {
            pass.set_pipeline(&self.pipelines.field_pipeline);
            pass.set_bind_group(0, frame_bg, &[]);
            for bg in self.field_bgs.iter().take(self.active_field_count) {
                pass.set_bind_group(1, bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
    }

    /// Accumulate the mixed-resolution cards once and composite after the
    /// smoke resolve. Transparent particles never write scene depth.
    pub fn encode_sprites(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        half: &wgpu::TextureView,
        hdr: &wgpu::TextureView,
        [x, y, w, h]: [u32; 4],
    ) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        if self.batches.is_empty() {
            return;
        }
        let pass_desc = |view, load| wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fire-sprites-half-res"),
                color_attachments: &[Some(pass_desc(
                    half,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                ))],
                ..Default::default()
            });
            pass.set_viewport(0., 0., w.div_ceil(2) as f32, h.div_ceil(2) as f32, 0., 1.);
            self.draw_batches(
                &mut pass,
                &self.pipelines.sprite_core_additive,
                &self.pipelines.sprite_outline_alpha,
            );
        }
        let sprites = crate::fx_gpu::create_sheet_bind_group(
            device,
            &self.pipelines.sheet_bgl,
            [half; 3],
            "fire-sprites-upscale-bg",
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fire-sprites-upscale"),
            color_attachments: &[Some(pass_desc(hdr, wgpu::LoadOp::Load))],
            ..Default::default()
        });
        pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0., 1.);
        pass.set_scissor_rect(x, y, w, h);
        pass.set_pipeline(&self.pipelines.sprite_upscale);
        pass.set_bind_group(0, frame_bg, &[]);
        pass.set_bind_group(1, &sprites, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Renders the dedicated CS2 smoke-occluded fire bloom pass (`fs_fire_bloom`) into a
    /// depth-tested HDR render pass (`DEPTH_FORMAT`, `sample_count`). Uses `molotov_radiance.y`
    /// (warm bloom), `.w` (gas bloom), and the visible smoke interval so
    /// fire blooms vibrantly in open air without leaking through smoke clouds.
    pub fn render_bloom<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.draw_batches(
            pass,
            &self.pipelines.sprite_bloom_additive,
            &self.pipelines.sprite_bloom_outline_alpha,
        );
    }

    /// Renders the dedicated CS2 smoke-occluded fire bloom pass (`fs_fire_bloom`) into an
    /// isolated single-sample HDR bloom buffer without a depth attachment (soft depth occlusion
    /// is evaluated from `scene_depth`).
    pub fn render_bloom_isolated<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.draw_batches(
            pass,
            &self.pipelines.sprite_bloom_isolated_additive,
            &self.pipelines.sprite_bloom_isolated_outline_alpha,
        );
    }

    fn draw_batches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        additive_pipe: &'a wgpu::RenderPipeline,
        outline_pipe: &'a wgpu::RenderPipeline,
    ) {
        let Some(frame_bg) = &self.prepared_frame_bg else {
            return;
        };
        if self.batches.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, self.sprite_vb.slice(..));
        pass.set_index_buffer(self.sprite_ib.slice(..), wgpu::IndexFormat::Uint32);

        let mut bound_outline_pass: Option<bool> = None;
        for batch in &self.batches {
            if bound_outline_pass != Some(batch.outline_pass) {
                if batch.outline_pass {
                    pass.set_pipeline(outline_pipe);
                } else {
                    pass.set_pipeline(additive_pipe);
                }
                pass.set_bind_group(0, frame_bg, &[]);
                bound_outline_pass = Some(batch.outline_pass);
            }
            pass.set_bind_group(1, &self.sheet_bgs[batch.sheet_idx], &[]);
            pass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }
}

/// Appends one fire quad with exact `cropped`/`uncropped` sub-rect framing matching
/// `968dc392:utilityEffectShaders.ts` lines 551-626.
fn append_fire_quad(
    verts: &mut Vec<FireSpriteVertex>,
    indices: &mut Vec<u32>,
    p: &FireParticle,
    color: [f32; 4],
    v_params: [f32; 4],
    params: &FxRenderParams,
) {
    let c = p.frame.color.frame.cropped;
    let u = p.frame.color.frame.uncropped;
    let span_u = (u[2] - u[0]).max(1e-6);
    let span_v = (u[3] - u[1]).max(1e-6);
    // Exact local corner coordinates in [-1, 1] placing the cropped pixel region inside the uncropped frame.
    let lx0 = ((c[0] - u[0]) / span_u) * 2.0 - 1.0;
    let lx1 = ((c[2] - u[0]) / span_u) * 2.0 - 1.0;
    let ly_top = (1.0 - (c[1] - u[1]) / span_v) * 2.0 - 1.0;
    let ly_bot = (1.0 - (c[3] - u[1]) / span_v) * 2.0 - 1.0;

    // 4 corners: BL, BR, TR, TL with exact cropped UVs (V grows down: top = c[1], bot = c[3]).
    let local_corners: [(f32, f32, [f32; 2]); 4] = [
        (lx0, ly_bot, [c[0], c[3]]),
        (lx1, ly_bot, [c[2], c[3]]),
        (lx1, ly_top, [c[2], c[1]]),
        (lx0, ly_top, [c[0], c[1]]),
    ];

    let base = verts.len() as u32;
    let to_cam = (params.eye_pos - p.pos_world).normalize_or_zero();
    let mut vertex = |offset: Vec3, uv: [f32; 2], color: [f32; 4]| {
        let (next, flow_uv) = p.frame.coordinates(uv);
        let [su, sv] = p.frame.scale;
        verts.push(FireSpriteVertex {
            pos: (p.pos_world + offset).to_array(),
            uv: [uv[0], uv[1], next[0], next[1]],
            color,
            params: v_params,
            flow_uv,
            animation: [su, sv, p.frame.color.weight],
        });
    };

    match p.orientation {
        FireOrientation::Billboard => {
            let (sr, cr) = p.roll_rad.sin_cos();
            let radius = p.width;
            for (lx, ly, uv) in local_corners {
                // CS2 billboard card rotation in camera plane (matching `utilityEffectShaders.ts:606`).
                let cx = cr * lx - sr * ly;
                // The spark renderer places the card center half a diameter
                // above its parent point (m_flCenterYOffset = 0.5).
                let cy = sr * lx
                    + cr * ly
                    + if matches!(
                        p.shader_kind,
                        FireShaderKind::IncendiarySparks
                            | FireShaderKind::IncendiaryFlameSparks
                            | FireShaderKind::CtIgnitionSparks
                    ) {
                        1.0
                    } else {
                        0.0
                    };
                let offset = (params.camera_right * cx + params.camera_up * cy) * radius;
                vertex(offset, uv, color);
            }
        }
        FireOrientation::Surface { normal } => {
            let tangent = normal.any_orthonormal_vector();
            let bitangent = normal.cross(tangent);
            let (sr, cr) = p.roll_rad.sin_cos();
            for (lx, ly, uv) in local_corners {
                let offset = tangent * (cr * lx - sr * ly) * p.width
                    + bitangent * (sr * lx + cr * ly) * p.height;
                vertex(offset, uv, color);
            }
        }
        FireOrientation::Trail {
            heading_rad,
            lift,
            incendiary,
        } => {
            let horiz = (1.0 - lift * lift).max(0.0).sqrt();
            // Outward-tilted / inward-curling rising flame ribbon axis matching `utilityEffectShaders.ts:569,584`.
            let axis = if incendiary {
                Vec3::new(heading_rad.cos() * horiz, -lift, -heading_rad.sin() * horiz)
            } else {
                Vec3::new(-heading_rad.cos() * horiz, lift, heading_rad.sin() * horiz)
            };
            let raw_across = axis.cross(to_cam);
            let across = if raw_across.length() > 0.001 {
                raw_across.normalize()
            } else {
                params.camera_right
            };
            for (lx, ly, uv) in local_corners {
                let along = ly * 0.5 + 0.5;
                let mut color = color;
                let offset = if incendiary {
                    // Scale V in the uncropped card, keeping the head fixed.
                    // RenderTrails saturates each endpoint's alpha before
                    // interpolation (alpha scale 2, tail scale 0.5).
                    let along = 1.0 - (1.0 - along) / 1.2;
                    color[3] = lerp(color[3], (color[3] * 2.0).min(1.0), along);
                    let taper = lerp(0.25, 1.0, along);
                    across * (lx * p.width * taper) + axis * ((0.8 - along) * p.height)
                } else {
                    let taper = lerp(1.0, 0.25, along);
                    across * (lx * p.width * taper) + axis * (along * p.height)
                };
                vertex(offset, uv, color);
            }
        }
        FireOrientation::WallClimb { normal } => {
            let mut color = color;
            if p.shader_kind == FireShaderKind::IncendiaryOutline {
                color[3] = (color[3] * 2.0).min(1.0);
            }
            let right = Vec3::Y.cross(normal).normalize_or_zero();
            let right = if right.length_squared() > 0.25 {
                right
            } else {
                params.camera_right
            };
            let half_w = p.width * 0.5;
            let half_h = p.height * 0.5;
            for (lx, ly, uv) in local_corners {
                let offset = right * (lx * half_w) + Vec3::Y * (ly * half_h);
                vertex(offset, uv, color);
            }
        }
    }

    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// `m_flDiffuseAmount` of `particles/inferno_fx/molotov_groundfire_endcap_groundsmoke.vpcf_c`
/// (C_OP_RenderSprites), consumed by `spritecard_vulkan_50_ps.vcs` vfx:1218.
pub(super) const SOOT_DIFFUSE_AMOUNT: f32 = 0.15;

/// Spritecard isotropic ambient: probe VS vfx:6143 averages the ambient cube over the 6 axis
/// directions with weight 1/6 (no normal). Applied to the repo hemisphere ambient
/// `mix(ground, sky, n.y * 0.5 + 0.5)` the +-Y pair gives `sky + ground` and the 4 horizontal axes
/// give `0.5 * (sky + ground)` each, so the exact 6-axis average is `0.5 * (sky + ground)` (derived).
pub(super) fn spritecard_ambient(sky: glam::Vec3, ground: glam::Vec3) -> glam::Vec3 {
    (sky + ground) * 0.5
}
