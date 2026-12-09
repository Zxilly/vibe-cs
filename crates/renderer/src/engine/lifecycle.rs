//! `NativeSceneEngine` construction, asset/map loading, viewport management, and input queries.

use std::{collections::HashMap, path::Path, sync::Arc, time::Instant};

use glam::Mat4;
use vibe_cs_source_assets::{
    Cs2AssetStore, NativeActorPack, NativeMapScene, NativeUtilitySprites,
};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::{
        ActorCosmeticsCache, ActorPbrFrameUniforms, AsyncCosmeticsLoader, GpuCosmeticModel,
    },
    animation_rig::AnimRig,
    gpu::{GpuContext, GpuError},
    map_gpu::{GpuMapScene, upload_fallback_textures},
    map_lighting_gpu::upload_fallback_actor_lighting,
    pipelines::{DEPTH_FORMAT, PipelineSet, PrimitiveFrameUniforms},
    scene::{
        SceneFrameSnapshot, apply_camera_for_snapshot, pick_player, reset_camera_for_snapshot,
    },
    shadows_gpu::ShadowSystem,
};

use super::{
    NativeSceneEngine,
    session::ViewportSession,
    targets::build_actor_frame_bg,
    types::{
        COSMETICS_CACHE_CAPACITY, DEFAULT_VIEWPORT_ID, FrameTiming, RenderQuality,
        ingest_round_decal_events,
    },
};

impl NativeSceneEngine {
    /// Creates an offscreen native Vulkan/DX12/Metal engine backed by the disk pipeline cache.
    /// Uses `Rgba8Unorm` because `PostProcessStack` (`fs_composite`) encodes display sRGB directly.
    pub fn new_headless(cache_dir: Option<&Path>) -> Result<Self, GpuError> {
        let gpu = GpuContext::new(cache_dir)?;
        Ok(Self::from_gpu(gpu, wgpu::TextureFormat::Rgba8Unorm))
    }

    /// Creates an engine using an initialized [`GpuContext`] and target RGBA8 format.
    pub fn from_gpu(gpu: GpuContext, output_format: wgpu::TextureFormat) -> Self {
        let pipelines = PipelineSet::new(&gpu);
        let shadows = ShadowSystem::new(
            &gpu,
            &pipelines.map_full.material_bgl,
            &pipelines.actor_pbr.material_bgl,
        );
        let fallback_actor_lighting = upload_fallback_actor_lighting(&gpu, &pipelines.map_full);

        let fallbacks = upload_fallback_textures(&gpu.device, &gpu.queue);
        let dummy_depth_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("actor-dummy-depth"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_depth_view = dummy_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let actor_samp_repeat = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-samp-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let actor_samp_clamp = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-samp-clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let actor_samp_shadow = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("actor-samp-shadow"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        let actor_frame_uniform_buf =
            gpu.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("actor-pbr-frame-uniforms"),
                    contents: bytemuck::bytes_of(&ActorPbrFrameUniforms::default()),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });

        let initial_bone_cap = 2048usize;
        let bone_bytes = (initial_bone_cap * std::mem::size_of::<[[f32; 4]; 4]>()) as u64;
        let bone_desc = |label| wgpu::BufferDescriptor {
            label: Some(label),
            size: bone_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        };
        let actor_bones_buf = gpu.device.create_buffer(&bone_desc("actor-skin-bones"));
        let prev_actor_bones_buf = gpu.device.create_buffer(&bone_desc("actor-prev-skin-bones"));
        let actor_motion = crate::post_gpu::ActorMotionPass::new(&gpu.device);

        let actor_frame_bg = build_actor_frame_bg(
            &gpu.device,
            &pipelines.actor_pbr.frame_bgl,
            &actor_frame_uniform_buf,
            &fallbacks.cube_view,
            &dummy_depth_view,
            &actor_samp_repeat,
            &actor_samp_clamp,
            &actor_samp_shadow,
            &actor_bones_buf,
        );
        let actor_shadow_skin_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("actor-shadow-skin-bg"),
            layout: shadows.actor_skin_bgl(),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: actor_bones_buf.as_entire_binding() }],
        });

        let prim_uniform_buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("prim-uniforms"),
            contents: bytemuck::bytes_of(&PrimitiveFrameUniforms {
                view_proj: Mat4::IDENTITY.to_cols_array_2d(),
                eye_pos: [0.0; 4],
                sun_dir: [0.0, 1.0, 0.0, 0.0],
                sun_color: [1.0; 4],
                sky_color: [0.5, 0.65, 0.9, 1.0],
                ground_color: [0.22, 0.2, 0.18, 1.0],
                clip_plane: [0.0, -1.0, 0.0, 1e9],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let prim_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("prim-bg"),
            layout: &pipelines.prim_bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: prim_uniform_buf.as_entire_binding() }],
        });

        Self {
            gpu,
            pipelines,
            last_frame_timing: FrameTiming::default(),
            map: None,
            map_name: None,
            map_generation: 0,
            asset_store: None,
            utility_sprites: None,
            utility_sprites_gen: 0,
            anim_rig: None,
            default_ct_agent: None,
            default_t_agent: None,
            default_weapons: HashMap::new(),
            cosmetics_cache: ActorCosmeticsCache::new(COSMETICS_CACHE_CAPACITY),
            async_cosmetics: AsyncCosmeticsLoader::new(),
            sync_cosmetic_loads: false,
            fallback_actor_lighting,
            actor_frame_uniform_buf,
            actor_bones_buf,
            prev_actor_bones_buf,
            actor_bones_cap: initial_bone_cap,
            actor_bones_scratch: Vec::with_capacity(initial_bone_cap),
            prev_actor_bones_scratch: Vec::with_capacity(initial_bone_cap),
            actor_prep: super::actor_prep_scratch::ActorPrepScratch::default(),
            actor_motion,
            actor_frame_bg,
            actor_shadow_skin_bg,
            dummy_depth_view,
            fallback_cube_view: fallbacks.cube_view,
            actor_samp_repeat,
            actor_samp_clamp,
            actor_samp_shadow,
            shadows,
            prim_uniform_buf,
            prim_bg,
            prim_opaque_vb: None,
            prim_opaque_cap: 0,
            prim_alpha_vb: None,
            prim_alpha_cap: 0,
            sessions: HashMap::new(),
            output_format,
        }
    }

    #[must_use]
    pub fn has_actor_models(&self) -> bool {
        self.anim_rig.is_some()
            && self.default_ct_agent.is_some()
            && self.default_t_agent.is_some()
    }

    /// Projects a Source Z-up position onto the loaded map's BVH floor surface below it.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn ground_below_source(&self, pos: [f32; 3]) -> [f32; 3] {
        let Some(map) = &self.map else {
            return pos;
        };
        let world = crate::camera::source_to_world(pos);
        if let Some(hit) = map.collision_bvh.ground_below(world, 32.0, 128.0) {
            [pos[0], pos[1], hit.point.y]
        } else {
            pos
        }
    }

    /// Attaches a shared read-only [`Cs2AssetStore`] so the engine can lazily load custom agents,
    /// gloves, skinned weapons, 5-slot stickers, StatTrak/NameTag/Charm sub-meshes, and 1024px/2048px
    /// first-person viewmodels directly from local VPK archives on cache miss.
    pub fn set_asset_store(&mut self, store: Arc<Cs2AssetStore>) {
        self.asset_store = Some(store);
        self.async_cosmetics.clear_failed();
    }

    /// Controls whether custom cosmetic VPK misses load synchronously on the render thread
    /// (`true`, used by deterministic offline PNG captures) or asynchronously on the background
    /// worker thread (`false`, default for hitch-free interactive playback).
    pub fn set_sync_cosmetic_loads(&mut self, sync: bool) {
        self.sync_cosmetic_loads = sync;
    }

    /// Loads CS2 compiled utility sprite sheets, noise volumes, particle profiles, and HUD scope
    /// textures into the engine, upgrading all active and future viewport sessions.
    pub fn load_utility_sprites(&mut self, sprites: Arc<NativeUtilitySprites>) {
        self.utility_sprites = Some(sprites);
        self.utility_sprites_gen = self.utility_sprites_gen.wrapping_add(1).max(1);
    }

    /// Uploads an in-memory CS2 [`NativeActorPack`] (CT/T default agents + 3D weapons + Animgraph2 kit).
    pub fn load_actor_pack(&mut self, pack: &NativeActorPack) -> f64 {
        let start = Instant::now();
        self.anim_rig = AnimRig::from_kit(pack.kit.clone()).map(Arc::new);
        self.default_ct_agent = Some(GpuCosmeticModel::upload(
            &self.gpu,
            &self.pipelines.actor_pbr,
            &pack.ct_agent,
            false,
        ));
        self.default_t_agent = Some(GpuCosmeticModel::upload(
            &self.gpu,
            &self.pipelines.actor_pbr,
            &pack.t_agent,
            false,
        ));
        self.default_weapons.clear();
        for (name, wpn) in &pack.weapons {
            let uploaded =
                GpuCosmeticModel::upload(&self.gpu, &self.pipelines.actor_pbr, wpn, true);
            self.default_weapons
                .insert(name.to_ascii_lowercase(), uploaded);
        }
        let upload_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            weapons = self.default_weapons.len(),
            has_anim_rig = self.anim_rig.is_some(),
            upload_ms = format!("{upload_ms:.1}"),
            "uploaded CS2 PBR actor pack & Animgraph2 rig"
        );
        upload_ms
    }

    /// Uploads an in-memory [`NativeMapScene`] directly onto the GPU and frames active viewports.
    pub fn load_map_scene(&mut self, map_name: String, scene: &NativeMapScene) -> f64 {
        self.map_generation = self.map_generation.wrapping_add(1).max(1);
        let gpu_map = GpuMapScene::upload(&self.gpu, &self.pipelines, scene, self.map_generation);
        let upload_ms = gpu_map.upload_ms;
        let bounds = (gpu_map.world_min, gpu_map.world_max);

        // Activate map split-sum BRDF LUT + local parallax IBL probes on all actor PBR materials (P1-7).
        self.pipelines.actor_pbr.set_map_ibl(
            &self.gpu,
            scene.lighting.local_ibl.as_ref(),
            scene.lighting.environment_brdf.as_ref(),
            gpu_map.sky_max_lod,
        );
        self.rebind_all_actor_ibl();

        // Rebind actor frame bind group with the new map's sky cubemap.
        self.actor_frame_bg = build_actor_frame_bg(
            &self.gpu.device,
            &self.pipelines.actor_pbr.frame_bgl,
            &self.actor_frame_uniform_buf,
            &gpu_map.sky_cube_view,
            &self.dummy_depth_view,
            &self.actor_samp_repeat,
            &self.actor_samp_clamp,
            &self.actor_samp_shadow,
            &self.actor_bones_buf,
        );
        self.shadows.invalidate_static_cache();

        for session in self.sessions.values_mut() {
            session.post.invalidate_exposure_history();
            session.reset_transient_combat_state();
            session
                .decals
                .set_actor_probes(gpu_map.raw_actor_probes.as_ref());
            session
                .smoke_system
                .set_actor_probes(gpu_map.raw_actor_probes.as_ref());
            session.probes_map_gen = self.map_generation;
            if session.framed_map.as_deref() != Some(map_name.as_str()) {
                session.camera.frame_bounds(bounds.0, bounds.1);
                session.framed_map = Some(map_name.clone());
            }
        }
        self.map = Some(gpu_map);
        self.map_name = Some(map_name);
        upload_ms
    }

    pub fn unload_map(&mut self) {
        self.map = None;
        self.map_name = None;
        self.shadows.invalidate_static_cache();
        self.pipelines.actor_pbr.clear_map_ibl(&self.gpu);
        self.rebind_all_actor_ibl();
        self.actor_frame_bg = build_actor_frame_bg(
            &self.gpu.device,
            &self.pipelines.actor_pbr.frame_bgl,
            &self.actor_frame_uniform_buf,
            &self.fallback_cube_view,
            &self.dummy_depth_view,
            &self.actor_samp_repeat,
            &self.actor_samp_clamp,
            &self.actor_samp_shadow,
            &self.actor_bones_buf,
        );
        for session in self.sessions.values_mut() {
            session.framed_map = None;
            session.post.invalidate_exposure_history();
            session.reset_transient_combat_state();
            session.decals.set_actor_probes(None);
            session.smoke_system.set_actor_probes(None);
            session.probes_map_gen = 0;
        }
    }

    /// Ensures a viewport session exists for `viewport_id`, framing the currently loaded map if any.
    pub fn ensure_viewport(&mut self, viewport_id: &str) -> &mut ViewportSession {
        if !self.sessions.contains_key(viewport_id) {
            let raw_probes = self.map.as_ref().and_then(|m| m.raw_actor_probes.as_ref());
            let probes_gen = if self.map.is_some() {
                self.map_generation
            } else {
                0
            };
            let mut session = ViewportSession::new(
                &self.gpu,
                &self.pipelines,
                self.output_format,
                self.utility_sprites.as_deref(),
                self.utility_sprites_gen,
                raw_probes,
                probes_gen,
            );
            if let Some(map) = &self.map {
                session.camera.frame_bounds(map.world_min, map.world_max);
                session.framed_map.clone_from(&self.map_name);
            }
            self.sessions.insert(viewport_id.to_owned(), session);
        }
        self.sessions.get_mut(viewport_id).expect("session inserted")
    }

    pub fn create_viewport(&mut self, viewport_id: &str) {
        let _ = self.ensure_viewport(viewport_id);
    }

    pub fn destroy_viewport(&mut self, viewport_id: &str) {
        self.sessions.remove(viewport_id);
    }

    #[must_use]
    pub fn session(&self, viewport_id: &str) -> Option<&ViewportSession> {
        self.sessions.get(viewport_id)
    }

    /// Diagnostics: GPU-adapted auto-exposure of an existing viewport (`None` if absent).
    #[must_use]
    pub fn read_adapted_exposure(&self, viewport_id: &str) -> Option<f32> {
        self.sessions
            .get(viewport_id)
            .map(|s| s.post.read_adapted_exposure(&self.gpu))
    }

    pub fn session_mut(&mut self, viewport_id: &str) -> &mut ViewportSession {
        self.ensure_viewport(viewport_id)
    }

    #[must_use]
    pub fn viewport_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn set_snapshot_for(&mut self, viewport_id: &str, mut snap: SceneFrameSnapshot) {
        let session = self.ensure_viewport(viewport_id);
        apply_camera_for_snapshot(&mut session.camera, &snap);
        ingest_round_decal_events(
            &mut session.cached_round_decal_events,
            &mut session.cached_round_decal_revision,
            &snap,
        );
        // Hydrate elided smoke voxel fields from per-utility cache when frontend omits unchanged keyframes.
        let mut active_ids = std::collections::HashSet::with_capacity(snap.utilities.len());
        for util in &mut snap.utilities {
            if !util.kind.to_ascii_lowercase().contains("smoke") {
                continue;
            }
            let Some(id) = util.id.as_ref() else {
                continue;
            };
            active_ids.insert(id.clone());
            let has_curr = util.smoke_field.as_ref().is_some_and(|v| !v.is_empty());
            let has_prev = util.prev_smoke_field.as_ref().is_some_and(|v| !v.is_empty());
            if has_curr || has_prev {
                session.cached_smoke_fields.insert(
                    id.clone(),
                    (util.smoke_field.clone(), util.prev_smoke_field.clone()),
                );
            } else if let Some((cached_curr, cached_prev)) = session.cached_smoke_fields.get(id) {
                util.smoke_field.clone_from(cached_curr);
                util.prev_smoke_field.clone_from(cached_prev);
            }
        }
        session.cached_smoke_fields.retain(|id, _| active_ids.contains(id));
        session.cached_smoke_runs.retain(|id, _| active_ids.contains(id));
        session.snapshot = Arc::new(snap);
    }

    pub fn set_snapshot(&mut self, snap: SceneFrameSnapshot) {
        self.set_snapshot_for(DEFAULT_VIEWPORT_ID, snap);
    }

    /// Renders a headless frame for the default viewport and writes it to a PNG file on disk.
    pub fn render_headless_png(
        &mut self,
        width: u32,
        height: u32,
        path: &Path,
    ) -> std::io::Result<()> {
        let prev_sync = self.sync_cosmetic_loads;
        self.sync_cosmetic_loads = true;
        let packet = self.render_frame_packet(width, height, 0.016);
        self.sync_cosmetic_loads = prev_sync;
        let actual_w = u32::from_le_bytes([packet[0], packet[1], packet[2], packet[3]]);
        let actual_h = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::File::create(path)?;
        let mut encoder = png::Encoder::new(file, actual_w, actual_h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer
            .write_image_data(&packet[8..])
            .map_err(std::io::Error::other)
    }

    pub fn set_quality_for(&mut self, viewport_id: &str, quality: RenderQuality) {
        let session = self.ensure_viewport(viewport_id);
        session.quality = quality;
    }

    pub fn reset_camera_for(&mut self, viewport_id: &str) {
        let bounds = self.map.as_ref().map(|m| (m.world_min, m.world_max));
        let session = self.ensure_viewport(viewport_id);
        reset_camera_for_snapshot(&mut session.camera, &session.snapshot, bounds);
    }

    pub fn pick_player_for(&self, viewport_id: &str, u: f32, v: f32) -> Option<String> {
        let session = self.sessions.get(viewport_id)?;
        let [ax0, ay0, ax1, ay1] = session.last_aperture;
        if u < ax0 || u > ax1 || v < ay0 || v > ay1 {
            return None;
        }
        let local_u = (u - ax0) / (ax1 - ax0).max(1e-4);
        let local_v = (v - ay0) / (ay1 - ay0).max(1e-4);
        let (origin, dir) = session
            .camera
            .ray_from_uv(local_u, local_v, session.last_aspect);
        pick_player(&session.snapshot, origin, dir)
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.output_format
    }
}
