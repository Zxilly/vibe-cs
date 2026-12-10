//! First-person viewmodel renderer state, GPU resource initialization, and bind-group management.

use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::{ActorPbrFrameUniforms, ActorPbrPipelines, CharmImpulseSample},
    gpu::GpuContext,
    map_gpu::upload_fallback_textures,
    pipelines::DEPTH_FORMAT,
};

use super::{VIEWMODEL_SHADOW_EDGE, ViewmodelBobAndSway, ViewmodelProfile};
// ---------------------------------------------------------------------------
// First-Person Viewmodel Renderer + 2048x2048 Self-Shadow Map
// ---------------------------------------------------------------------------

/// Per-frame input for updating and rendering the CS2 first-person viewmodel.
#[derive(Debug, Clone)]
pub struct ViewmodelFrameInput<'a> {
    pub weapon_item: Option<u16>,
    /// Active viewmodel clip branch name (e.g. `"idle"`, `"shoot"`, `"reload"`, `"draw"`, `"ironsight_fidget"`).
    pub action_branch: &'a str,
    /// Seconds elapsed since the active action started.
    pub action_age_sec: f32,
    /// Idle clip age for looping breath/idle underneath or after actions.
    pub idle_age_sec: f32,
    /// Resolved in-eye camera world matrix (rotation + world eye position).
    pub camera_to_world: Mat4,
    /// Player foot position in Source Z-up (used for coarse probe fallback).
    pub player_source_pos: [f32; 3],
    /// Camera-services view punch `[pitch, yaw, roll]` in Source degrees.
    pub view_punch_deg: [f32; 3],
    pub bob_sway: ViewmodelBobAndSway,
    pub profile: ViewmodelProfile,
    /// Mirrors viewmodel horizontally (`cl_righthand 0`) with flipped triangle cull winding.
    pub left_handed: bool,
    /// `$ent_ironsight` blend `[0, 1]` for AUG / SG553.
    pub ironsight: f32,
    pub hide_viewmodel: bool,
    pub sun_dir_world: Vec3,
    pub sun_color: Vec3,
    pub sky_color: Vec3,
    pub ground_color: Vec3,
    /// Temporal-upscaler texture LOD bias (`0.0` when native), packed into `ground_color.w`.
    pub mip_bias: f32,
    pub has_sky_cube: bool,
    pub backdrop_intensity: [f32; 3],
    pub backdrop_yaw_rad: f32,
    /// Recent impulses for `vibe_charm_swing` spring physics.
    pub charm_impulses: &'a [CharmImpulseSample],
}

/// First-person viewmodel renderer owning the 2048脳2048 self-shadow depth map, skinning palette
/// buffer, and eye-space `vnmgraph` pose solver.
pub struct ViewmodelRenderer {
    pub visible: bool,
    pub left_handed: bool,
    pub arms_base_slot: u32,
    pub weapon_base_slot: u32,
    pub muzzle_attachment_eye: Option<Mat4>,
    pub shell_eject_attachment_eye: Option<Mat4>,
    pub molotov_wick_attachment_eye: Option<Mat4>,

    pub(super) shadow_tex: wgpu::Texture,
    pub(super) shadow_view: wgpu::TextureView,
    pub(super) _dummy_shadow_tex: wgpu::Texture,
    pub(super) dummy_shadow_view: wgpu::TextureView,
    pub(super) shadow_sampler: wgpu::Sampler,
    pub(super) samp_repeat: wgpu::Sampler,
    pub(super) samp_clamp: wgpu::Sampler,
    pub(super) fallback_cube: wgpu::TextureView,
    pub(super) active_sky_cube: wgpu::TextureView,

    pub(super) frame_buf: wgpu::Buffer,
    pub(super) shadow_frame_buf: wgpu::Buffer,
    pub(super) skin_buf: wgpu::Buffer,
    pub(super) prev_skin_buf: wgpu::Buffer,
    pub(super) skin_capacity: usize,
    pub(super) shadow_frame_bg: wgpu::BindGroup,
    pub(super) frame_bg: wgpu::BindGroup,
    pub(super) bone_scratch: Vec<[[f32; 4]; 4]>,
    pub(super) prev_bones: Vec<[[f32; 4]; 4]>,
    pub(super) cur_proj: Mat4,
    pub(super) prev_proj_frame: Mat4,
    pub(super) prev_proj_next: Mat4,
    pub(super) prev_weapon_item: Option<u16>,
    pub(super) prev_left_handed: bool,
    pub(super) motion_reset_pending: bool,
    pub(super) pose_blend: super::helpers::ViewmodelPoseBlend,
    pub(super) frame_uniforms: ActorPbrFrameUniforms,
    pub(super) shadow_uniforms: ActorPbrFrameUniforms,
}

impl std::fmt::Debug for ViewmodelRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewmodelRenderer")
            .field("visible", &self.visible)
            .field("left_handed", &self.left_handed)
            .field("skin_capacity", &self.skin_capacity)
            .finish_non_exhaustive()
    }
}

impl ViewmodelRenderer {
    /// Creates a new [`ViewmodelRenderer`] with a dedicated 2048脳2048 `Depth32Float` self-shadow map.
    pub fn new(gpu: &GpuContext, pipelines: &ActorPbrPipelines) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);

        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("viewmodel-self-shadow-2048"),
            size: wgpu::Extent3d {
                width: VIEWMODEL_SHADOW_EDGE,
                height: VIEWMODEL_SHADOW_EDGE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let shadow_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("viewmodel-shadow-cmp-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let samp_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("viewmodel-samp-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let samp_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("viewmodel-samp-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let frame_uniforms = ActorPbrFrameUniforms::default();
        let shadow_uniforms = ActorPbrFrameUniforms::default();
        let frame_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("viewmodel-frame-uniform"),
            contents: bytemuck::bytes_of(&frame_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let shadow_frame_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("viewmodel-shadow-frame-uniform"),
            contents: bytemuck::bytes_of(&shadow_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let skin_capacity = 256usize;
        let init_bones = vec![Mat4::IDENTITY.to_cols_array_2d(); skin_capacity];
        let skin_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("viewmodel-skin-bones"),
            contents: bytemuck::cast_slice(&init_bones),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let prev_skin_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("viewmodel-prev-skin-bones"),
            contents: bytemuck::cast_slice(&init_bones),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let dummy_shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("viewmodel-dummy-shadow-1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_shadow_view =
            dummy_shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let make_frame_bg =
            |label: &str, buf: &wgpu::Buffer, cube: &wgpu::TextureView, depth: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &pipelines.frame_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(cube),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(depth),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&samp_repeat),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&samp_clamp),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: skin_buf.as_entire_binding(),
                        },
                    ],
                })
            };

        let frame_bg = make_frame_bg(
            "viewmodel-frame-bg",
            &frame_buf,
            &fallbacks.cube_view,
            &shadow_view,
        );
        let shadow_frame_bg = make_frame_bg(
            "viewmodel-shadow-frame-bg",
            &shadow_frame_buf,
            &fallbacks.cube_view,
            &dummy_shadow_view,
        );
        let active_sky_cube = fallbacks.cube_view.clone();

        Self {
            visible: false,
            left_handed: false,
            arms_base_slot: 0,
            weapon_base_slot: 0,
            muzzle_attachment_eye: None,
            shell_eject_attachment_eye: None,
            molotov_wick_attachment_eye: None,
            shadow_tex,
            shadow_view,
            _dummy_shadow_tex: dummy_shadow_tex,
            dummy_shadow_view,
            shadow_sampler,
            samp_repeat,
            samp_clamp,
            fallback_cube: fallbacks.cube_view,
            active_sky_cube,
            frame_buf,
            shadow_frame_buf,
            skin_buf,
            prev_skin_buf,
            skin_capacity,
            shadow_frame_bg,
            frame_bg,
            bone_scratch: Vec::with_capacity(256),
            prev_bones: Vec::new(),
            cur_proj: Mat4::IDENTITY,
            prev_proj_frame: Mat4::IDENTITY,
            prev_proj_next: Mat4::IDENTITY,
            prev_weapon_item: None,
            prev_left_handed: false,
            motion_reset_pending: true,
            pose_blend: super::helpers::ViewmodelPoseBlend::default(),
            frame_uniforms,
            shadow_uniforms,
        }
    }

    /// Resets previous-frame viewmodel bones/projection on camera cut or temporal reset.
    pub fn reset_motion_history(&mut self) {
        self.motion_reset_pending = true;
        self.pose_blend.reset();
    }

    /// Returns `(cur_bones, prev_bones, cur_proj, prev_proj)` when the viewmodel rendered this frame.
    #[must_use]
    pub fn motion_state(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer, Mat4, Mat4)> {
        self.visible.then_some((
            &self.skin_buf,
            &self.prev_skin_buf,
            self.cur_proj,
            self.prev_proj_frame,
        ))
    }

    /// Returns the dimensions of the dedicated viewmodel self-shadow depth map.
    #[must_use]
    pub fn shadow_map_dimensions(&self) -> (u32, u32) {
        (self.shadow_tex.width(), self.shadow_tex.height())
    }

    /// Rebinds the sky cubemap for viewmodel specular IBL (call once per loaded map).
    pub fn set_sky_cube(
        &mut self,
        device: &wgpu::Device,
        pipelines: &ActorPbrPipelines,
        sky_cube: Option<&wgpu::TextureView>,
    ) {
        self.active_sky_cube = sky_cube.cloned().unwrap_or_else(|| self.fallback_cube.clone());
        self.rebuild_frame_bind_groups(device, pipelines);
    }

    pub(super) fn rebuild_frame_bind_groups(&mut self, device: &wgpu::Device, pipelines: &ActorPbrPipelines) {
        let make =
            |label: &str, buf: &wgpu::Buffer, cube: &wgpu::TextureView, depth: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &pipelines.frame_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(cube),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(depth),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&self.samp_repeat),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&self.samp_clamp),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::Sampler(&self.shadow_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: self.skin_buf.as_entire_binding(),
                        },
                    ],
                })
            };
        self.frame_bg = make(
            "viewmodel-frame-bg",
            &self.frame_buf,
            &self.active_sky_cube,
            &self.shadow_view,
        );
        self.shadow_frame_bg = make(
            "viewmodel-shadow-frame-bg",
            &self.shadow_frame_buf,
            &self.fallback_cube,
            &self.dummy_shadow_view,
        );
    }
}
