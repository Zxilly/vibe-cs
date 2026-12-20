//! Stage 7: uploading frame uniforms, overlay primitive buffers, VFX GPU prep, and water bind group.

use glam::Mat4;

use crate::map_gpu::sky_camera::sky_camera_view;

use crate::{
    actor_cosmetics_gpu::ActorPbrFrameUniforms,
    camera::{CameraMatrices, CameraMode, look_at_rh},
    decals_gpu::DecalRenderParams,
    fx_gpu::FxRenderParams,
    map_lighting_gpu::{FullFrameUniforms, sample_map_wind},
    pipelines::{PrimitiveFrameUniforms, SkyUniforms},
    scene::{SceneFrameSnapshot, build_dynamic_primitives},
    viewmodel_gpu::FirstPersonLegsParams,
};

use super::{
    NativeSceneEngine,
    shadows_viewmodel_stage::MapLightingSummary,
    types::{
        ApertureRect, DEFAULT_FOLIAGE_WIND_DIRECTION, DEFAULT_FOLIAGE_WIND_STRENGTH,
        FOLIAGE_WIND_SPEED_DIVISOR, RenderQuality, ShadowMode,
    },
};

pub(super) struct FrameDrawPrep {
    pub(super) opaque_vert_count: u32,
    pub(super) alpha_vert_count: u32,
    pub(super) has_water_bg: bool,
}

impl NativeSceneEngine {
    /// Runs Stage 7: uploads map, sky, actor, and primitive uniforms, builds overlay VBs,
    /// prepares decal/fire/FX GPU buffers, and constructs the water frame bind group.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_frame_uniforms_and_vfx(
        &mut self,
        viewport_id: &str,
        snapshot: &SceneFrameSnapshot,
        camera_mode: CameraMode,
        cam: &CameraMatrices,
        aperture: ApertureRect,
        lighting: &MapLightingSummary,
        quality: RenderQuality,
        clip_plane: [f32; 4],
        render_w: u32,
        render_h: u32,
        samples: u32,
        world_time_sec: f32,
        legs: FirstPersonLegsParams,
    ) -> FrameDrawPrep {
        // Effects retain the viewport's render clock. World animation uses the deterministic
        // Demo clock supplied by the caller below.
        let elapsed_sec = self
            .sessions
            .get(viewport_id)
            .map_or(world_time_sec, |session| session.elapsed_sec);
        let shadow_mode_all = if quality.shadow_mode == ShadowMode::All {
            1.0
        } else {
            0.0
        };
        let a2c_flag = if samples > 1 { 1.0 } else { 0.0 };
        let output_w = self
            .sessions
            .get(viewport_id)
            .and_then(|s| s.targets.as_ref())
            .map_or(render_w, |t| t.output_width);
        let mip_bias = quality.temporal_mip_bias(output_w, render_w);

        if let Some(map) = &mut self.map {
            // Foliage wind parity with the pre-rewrite web renderer (`mapSceneObjects.ts`):
            // authored env_wind speed is divided by `foliageWindSpeedDivisor = 100`
            // (default strength 0.5 when no env_wind), and the direction is fed in
            // Source Z-up space because `eval_foliage_wind_offset` works on Source positions.
            let wind_speed = map
                .wind
                .as_ref()
                .map_or(DEFAULT_FOLIAGE_WIND_STRENGTH, |w| {
                    sample_map_wind(Some(w), world_time_sec) / FOLIAGE_WIND_SPEED_DIVISOR
                });
            let wind_dir_src: [f32; 3] = map
                .wind
                .as_ref()
                .map_or(DEFAULT_FOLIAGE_WIND_DIRECTION, |w| w.direction);
            let make_full_frame = |has_opaque: f32| FullFrameUniforms {
                view_proj: cam.view_proj.to_cols_array_2d(),
                view: cam.view.to_cols_array_2d(),
                proj: cam.proj.to_cols_array_2d(),
                eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, world_time_sec],
                sun_dir: [
                    map.sun_dir.x,
                    map.sun_dir.y,
                    map.sun_dir.z,
                    if map.has_lightmap { 1.0 } else { 0.0 },
                ],
                sun_color: [
                    map.sun_color.x,
                    map.sun_color.y,
                    map.sun_color.z,
                    if map.has_dir_lightmap { 1.0 } else { 0.0 },
                ],
                sky_color: [
                    map.sky_color.x,
                    map.sky_color.y,
                    map.sky_color.z,
                    if map.has_lm_shadows { 1.0 } else { 0.0 },
                ],
                ground_color: [
                    map.ground_color.x,
                    map.ground_color.y,
                    map.ground_color.z,
                    if map.has_sky_cube { 1.0 } else { 0.0 },
                ],
                clip_plane,
                render_params: [0.0, shadow_mode_all, 0.0, map.sky_max_lod],
                shadow_mask: map.shadow_mask,
                backdrop_intensity: [
                    map.backdrop_intensity[0],
                    map.backdrop_intensity[1],
                    map.backdrop_intensity[2],
                    map.backdrop_yaw_rad,
                ],
                opaque_info: [render_w as f32, render_h as f32, 4.0, 24_000.0],
                opaque_flags: [has_opaque, wind_speed, wind_dir_src[0], wind_dir_src[1]],
                wind_dir_extra: [
                    wind_dir_src[2],
                    a2c_flag,
                    mip_bias,
                    lighting.sun_min_roughness,
                ],
            };
            let main_u = make_full_frame(0.0);
            self.gpu
                .queue
                .write_buffer(&map.frame_uniform_buf, 0, bytemuck::bytes_of(&main_u));
            if map.has_water {
                let water_u = make_full_frame(1.0);
                self.gpu.queue.write_buffer(
                    &map.water_frame_uniform_buf,
                    0,
                    bytemuck::bytes_of(&water_u),
                );
            }

            let lu = &map.lighting.uniforms;
            let sky_u = SkyUniforms {
                inv_view_proj: cam.view_proj.inverse().to_cols_array_2d(),
                eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 1.0],
                intensity: [
                    map.backdrop_intensity[0],
                    map.backdrop_intensity[1],
                    map.backdrop_intensity[2],
                    map.backdrop_yaw_rad,
                ],
                sky_fallback: [map.sky_color.x, map.sky_color.y, map.sky_color.z, 1.0],
                ground_fallback: [
                    map.ground_color.x,
                    map.ground_color.y,
                    map.ground_color.z,
                    1.0,
                ],
                params: [
                    if map.has_sky_cube { 1.0 } else { 0.0 },
                    map.backdrop_horizon,
                    map.backdrop_gain,
                    map.backdrop_shader_rot_rad,
                ],
                grad_fog: lu.grad_fog,
                grad_fog_height: [
                    lu.grad_fog_height[0],
                    lu.grad_fog_height[1],
                    lu.grad_fog_height[2],
                    map.sky_horizon_fog_dist,
                ],
                grad_fog_color: lu.grad_fog_color,
            };
            self.gpu
                .queue
                .write_buffer(&map.sky_uniform_buf, 0, bytemuck::bytes_of(&sky_u));

            if let Some((sky_ref, sky_cam)) = map.sky_ref_world {
                let (sky_eye, sky_forward, sky_up) =
                    sky_camera_view(cam.eye, cam.forward, cam.up, sky_ref, &sky_cam);
                let sky_view = look_at_rh(sky_eye, sky_eye + sky_forward * 100.0, sky_up);
                let sky_vp = cam.proj * sky_view;
                let sky_frame_u = FullFrameUniforms {
                    view_proj: sky_vp.to_cols_array_2d(),
                    view: sky_view.to_cols_array_2d(),
                    proj: cam.proj.to_cols_array_2d(),
                    eye_pos: [sky_eye.x, sky_eye.y, sky_eye.z, world_time_sec],
                    sun_dir: [map.sky_sun_dir.x, map.sky_sun_dir.y, map.sky_sun_dir.z, 0.0],
                    sun_color: [
                        map.sky_sun_color.x,
                        map.sky_sun_color.y,
                        map.sky_sun_color.z,
                        0.0,
                    ],
                    sky_color: [map.sky_color.x, map.sky_color.y, map.sky_color.z, 0.0],
                    ground_color: [
                        map.ground_color.x,
                        map.ground_color.y,
                        map.ground_color.z,
                        if map.has_sky_cube { 1.0 } else { 0.0 },
                    ],
                    clip_plane: [0.0, -1.0, 0.0, 1e9],
                    render_params: [0.0, shadow_mode_all, 1.0, map.sky_max_lod],
                    shadow_mask: [1.0, 0.0, 0.0, 0.0],
                    backdrop_intensity: [
                        map.backdrop_intensity[0],
                        map.backdrop_intensity[1],
                        map.backdrop_intensity[2],
                        map.backdrop_yaw_rad,
                    ],
                    opaque_info: [render_w as f32, render_h as f32, 4.0, 24_000.0],
                    opaque_flags: [0.0, wind_speed, wind_dir_src[0], wind_dir_src[1]],
                    wind_dir_extra: [
                        wind_dir_src[2],
                        a2c_flag,
                        mip_bias,
                        lighting.sun_min_roughness,
                    ],
                };
                self.gpu.queue.write_buffer(
                    &map.sky_frame_uniform_buf,
                    0,
                    bytemuck::bytes_of(&sky_frame_u),
                );
                if !map.sky_effects.layers.is_empty() {
                    // Scrolling sky materials use the server's map uptime. A
                    // mid-map recording starts at an unrelated Demo tick.
                    map.sky_effects.update_camera(
                        &self.gpu.queue,
                        sky_vp,
                        cam.proj.inverse(),
                        sky_eye,
                        snapshot.server_time_sec.unwrap_or(world_time_sec),
                        aperture.vp_w as f32,
                        aperture.vp_h as f32,
                    );
                }
                if let Some(ropes) = &map.sky_ambient_ropes {
                    ropes.update(
                        &self.gpu.queue,
                        sky_view,
                        cam.proj,
                        sky_eye,
                        aperture.vp_w as f32,
                        aperture.vp_h as f32,
                        // 3D-skybox cables are lit by the skybox's own sun.
                        map.sky_sun_dir,
                        map.sky_sun_color,
                        (map.sky_color + map.ground_color) * 0.5,
                        false,
                    );
                }
            }

            if let Some(ropes) = &map.ambient_ropes {
                ropes.update(
                    &self.gpu.queue,
                    cam.view,
                    cam.proj,
                    cam.eye,
                    aperture.vp_w as f32,
                    aperture.vp_h as f32,
                    map.sun_dir,
                    map.sun_color,
                    (map.sky_color + map.ground_color) * 0.5,
                    true,
                );
            }
            if let Some(particles) = &map.ambient_particles {
                particles.update_camera_and_time(
                    &self.gpu.queue,
                    cam.view,
                    cam.proj,
                    world_time_sec,
                );
            }
        }

        let actor_frame_u = ActorPbrFrameUniforms {
            view_proj: cam.view_proj.to_cols_array_2d(),
            viewmodel_to_world: Mat4::IDENTITY.to_cols_array_2d(),
            eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 0.0],
            sun_dir: [
                lighting.sun_dir.x,
                lighting.sun_dir.y,
                lighting.sun_dir.z,
                lighting.sun_min_roughness,
            ],
            sun_color: [
                lighting.sun_color.x,
                lighting.sun_color.y,
                lighting.sun_color.z,
                legs.distortion,
            ],
            sky_color: [
                lighting.sky_color.x,
                lighting.sky_color.y,
                lighting.sky_color.z,
                if lighting.has_sky_cube { 1.0 } else { 0.0 },
            ],
            ground_color: [
                lighting.ground_color.x,
                lighting.ground_color.y,
                lighting.ground_color.z,
            ],
            mip_bias,
            backdrop_intensity: [
                lighting.backdrop_intensity[0],
                lighting.backdrop_intensity[1],
                lighting.backdrop_intensity[2],
                lighting.backdrop_yaw_rad,
            ],
            viewmodel_anchor: [cam.eye.x, cam.eye.y, cam.eye.z, legs.fade],
            clip_plane,
        };
        self.gpu.queue.write_buffer(
            &self.actor_frame_uniform_buf,
            0,
            bytemuck::bytes_of(&actor_frame_u),
        );

        // Build overlay primitives (selection rings, camera diagnostic path/frustum, tracers)
        // into persistent growing vertex buffers (zero per-frame VkBuffer allocations).
        let has_actor_models = self.has_actor_models() && self.map.is_some();
        let (opaque_prims, alpha_prims) =
            build_dynamic_primitives(snapshot, camera_mode, has_actor_models);
        let opaque_vert_count = opaque_prims.len() as u32;
        let alpha_vert_count = alpha_prims.len() as u32;
        if opaque_vert_count > 0 || alpha_vert_count > 0 {
            let prim_u = PrimitiveFrameUniforms {
                view_proj: cam.view_proj.to_cols_array_2d(),
                eye_pos: [cam.eye.x, cam.eye.y, cam.eye.z, 1.0],
                sun_dir: [
                    lighting.sun_dir.x,
                    lighting.sun_dir.y,
                    lighting.sun_dir.z,
                    0.0,
                ],
                sun_color: [
                    lighting.sun_color.x,
                    lighting.sun_color.y,
                    lighting.sun_color.z,
                    0.0,
                ],
                sky_color: [
                    lighting.sky_color.x,
                    lighting.sky_color.y,
                    lighting.sky_color.z,
                    0.0,
                ],
                ground_color: [
                    lighting.ground_color.x,
                    lighting.ground_color.y,
                    lighting.ground_color.z,
                    0.0,
                ],
                clip_plane,
            };
            self.prim_uniforms.upload(&self.gpu.queue, prim_u);
        }
        if !opaque_prims.is_empty() {
            let bytes = bytemuck::cast_slice(&opaque_prims);
            if bytes.len() > self.prim_opaque_cap {
                let new_cap = bytes.len().next_power_of_two().max(4096);
                self.prim_opaque_vb =
                    Some(self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("prim-opaque-vb"),
                        size: new_cap as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }));
                self.prim_opaque_cap = new_cap;
            }
            if let Some(vb) = &self.prim_opaque_vb {
                self.gpu.queue.write_buffer(vb, 0, bytes);
            }
        }
        if !alpha_prims.is_empty() {
            let bytes = bytemuck::cast_slice(&alpha_prims);
            if bytes.len() > self.prim_alpha_cap {
                let new_cap = bytes.len().next_power_of_two().max(4096);
                self.prim_alpha_vb = Some(self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("prim-alpha-vb"),
                    size: new_cap as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.prim_alpha_cap = new_cap;
            }
            if let Some(vb) = &self.prim_alpha_vb {
                self.gpu.queue.write_buffer(vb, 0, bytes);
            }
        }

        // Prepare decals, ground fire, and combat FX GPU buffers.
        let cam_right = cam.forward.cross(cam.up).normalize_or_zero();
        let cam_up = cam_right.cross(cam.forward).normalize_or_zero();
        let fx_params = FxRenderParams {
            view_proj: cam.view_proj,
            eye_pos: cam.eye,
            camera_right: cam_right,
            camera_up: cam_up,
            sun_dir: lighting.sun_dir,
            sun_color: lighting.sun_color,
            sky_color: lighting.sky_color,
            ground_color: lighting.ground_color,
            clip_plane,
            z_near: 4.0,
            z_far: 24_000.0,
            viewport_width: render_w,
            viewport_height: render_h,
            time_sec: elapsed_sec,
            soft_depth_enabled: true,
        };
        let decal_params = DecalRenderParams {
            view_proj: cam.view_proj,
            eye_pos: cam.eye,
            sun_dir: lighting.sun_dir,
            sun_color: lighting.sun_color,
            sky_color: lighting.sky_color,
            ground_color: lighting.ground_color,
            clip_plane,
            pom_strength: quality.pom_level.pom_strength(),
            time_sec: elapsed_sec,
        };
        {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let resolved_depth_view = session
                .targets
                .as_ref()
                .expect("targets initialized")
                .sampled_depth_view();
            let smoke_moments =
                session
                    .smoke_system
                    .prepare_moments(&self.gpu.device, render_w, render_h);
            let inv_view_proj = cam.view_proj.inverse();
            let viewport_rect = [
                aperture.vp_x as f32,
                aperture.vp_y as f32,
                aperture.vp_w as f32,
                aperture.vp_h as f32,
            ];
            session.decals.prepare(&self.gpu.queue, &decal_params);
            session.fire_system.prepare(
                &self.gpu.device,
                &self.gpu.queue,
                &fx_params,
                inv_view_proj,
                viewport_rect,
                Some(resolved_depth_view),
                smoke_moments,
            );
            session.combat_fx.prepare(
                &self.gpu.device,
                &self.gpu.queue,
                &fx_params,
                Some(resolved_depth_view),
            );
        }

        // Cache water frame bind group on the viewport session (rebuilt only on resize or map load).
        let mut has_water_bg = false;
        if let Some(map) = &self.map
            && map.has_water
        {
            let map_gen = self.map_generation;
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            if let Some(targets) = session.targets.as_ref() {
                let need_water_bg = !matches!(
                    &session.water_frame_bg_cache,
                    Some((g, cv, dv, _))
                        if *g == map_gen
                            && cv == &targets.opaque_color_view
                            && dv == &targets.opaque_depth_view
                );
                if need_water_bg {
                    let bg = map.create_surface_frame_bg(
                        &self.gpu.device,
                        &self.pipelines.map_full.frame_bgl,
                        &targets.opaque_color_view,
                        &targets.opaque_depth_view,
                        None,
                    );
                    session.water_frame_bg_cache = Some((
                        map_gen,
                        targets.opaque_color_view.clone(),
                        targets.opaque_depth_view.clone(),
                        bg,
                    ));
                }
                has_water_bg = session.water_frame_bg_cache.is_some();
            }
        }

        FrameDrawPrep {
            opaque_vert_count,
            alpha_vert_count,
            has_water_bg,
        }
    }
}
