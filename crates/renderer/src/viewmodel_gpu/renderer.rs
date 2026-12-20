//! First-person viewmodel renderer state, GPU resource initialization, and bind-group management.

use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::{ActorPbrFrameUniforms, ActorPbrPipelines, CharmImpulseSample},
    gpu::GpuContext,
    map_gpu::upload_fallback_textures,
};

use super::{ViewmodelBobAndSway, ViewmodelProfile};
/// Per-frame input for updating and rendering the CS2 first-person viewmodel.
#[derive(Debug, Clone)]
pub struct ViewmodelFrameInput<'a> {
    pub weapon_item: Option<u16>,
    /// Active viewmodel clip branch name (e.g. `"idle"`, `"shoot"`, `"reload"`, `"draw"`, `"ironsight_fidget"`).
    pub action_branch: &'a str,
    /// Seconds elapsed since the active action started.
    pub action_age_sec: f32,
    /// Outgoing draw branch and its age when inspection began.
    pub inspection_draw: Option<(&'a str, f32)>,
    /// Shot animation age used to sample the flash's attachment.
    pub muzzle_pose_age: Option<f32>,
    /// Particle and shell socket selected by the active viewmodel clip.
    pub casing: Option<vibe_cs_source_assets::NativeCasingEvent>,
    /// Time in the shot animation when the casing leaves the moving slide.
    pub eject_pose_age: Option<f32>,
    /// Idle clip age for looping breath/idle underneath or after actions.
    pub idle_age_sec: f32,
    /// Resolved in-eye camera world matrix (rotation + world eye position).
    pub camera_to_world: Mat4,
    /// Player foot position in Source Z-up (used for coarse probe fallback).
    pub player_source_pos: [f32; 3],
    /// Weapon recoil relative to the camera.
    pub weapon_kick: glam::Quat,
    pub bob_sway: ViewmodelBobAndSway,
    pub profile: ViewmodelProfile,
    /// Mirrors viewmodel horizontally (`cl_righthand 0`) with flipped triangle cull winding.
    pub left_handed: bool,
    /// `$ent_ironsight` blend `[0, 1]` for AUG / SG553.
    pub ironsight: f32,
    pub hide_viewmodel: bool,
    pub sun_dir_world: Vec3,
    pub sun_color: Vec3,
    pub sun_min_roughness: f32,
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

/// First-person viewmodel pose, skinning palettes, and color pass resources.
pub struct ViewmodelRenderer {
    pub visible: bool,
    pub left_handed: bool,
    pub arms_base_slot: u32,
    pub weapon_base_slot: u32,
    pub muzzle_attachment_eye: Option<Mat4>,
    pub shell_eject_attachment_eye: Option<Mat4>,
    pub molotov_wick_attachment_eye: Option<Mat4>,

    pub(super) samp_repeat: wgpu::Sampler,
    pub(super) samp_clamp: wgpu::Sampler,
    pub(super) fallback_cube: wgpu::TextureView,
    pub(super) active_sky_cube: wgpu::TextureView,

    pub(super) frame_buf: wgpu::Buffer,
    pub(super) skin_buf: wgpu::Buffer,
    pub(super) shadow_skin_bg: Option<wgpu::BindGroup>,
    pub(super) prev_skin_buf: wgpu::Buffer,
    pub(super) skin_capacity: usize,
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
    /// Creates the viewmodel GPU resources.
    pub fn new(gpu: &GpuContext, pipelines: &ActorPbrPipelines) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let fallbacks = upload_fallback_textures(device, queue);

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
        let frame_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("viewmodel-frame-uniform"),
            contents: bytemuck::bytes_of(&frame_uniforms),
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

        let frame_bg = pipelines.create_frame_bg(
            device,
            &frame_buf,
            &fallbacks.cube_view,
            &samp_repeat,
            &samp_clamp,
            &skin_buf,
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
            samp_repeat,
            samp_clamp,
            fallback_cube: fallbacks.cube_view,
            active_sky_cube,
            frame_buf,
            skin_buf,
            shadow_skin_bg: None,
            prev_skin_buf,
            skin_capacity,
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
        }
    }

    /// Resets previous-frame viewmodel bones/projection on camera cut or temporal reset.
    pub fn reset_motion_history(&mut self) {
        self.motion_reset_pending = true;
        self.pose_blend.reset();
    }

    /// The shadow caster must use this viewport's current eye-space palette,
    /// including the left-hand reflection, rather than the player world rig.
    pub(crate) fn shadow_skin_bind_group(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
    ) -> &wgpu::BindGroup {
        self.shadow_skin_bg.get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("viewmodel-shadow-skin"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.skin_buf.as_entire_binding(),
                }],
            })
        })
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

    /// Rebinds the sky cubemap for viewmodel specular IBL (call once per loaded map).
    pub fn set_sky_cube(
        &mut self,
        device: &wgpu::Device,
        pipelines: &ActorPbrPipelines,
        sky_cube: Option<&wgpu::TextureView>,
    ) {
        self.active_sky_cube = sky_cube
            .cloned()
            .unwrap_or_else(|| self.fallback_cube.clone());
        self.rebuild_frame_bind_groups(device, pipelines);
    }

    pub(super) fn rebuild_frame_bind_groups(
        &mut self,
        device: &wgpu::Device,
        pipelines: &ActorPbrPipelines,
    ) {
        self.frame_bg = pipelines.create_frame_bg(
            device,
            &self.frame_buf,
            &self.active_sky_cube,
            &self.samp_repeat,
            &self.samp_clamp,
            &self.skin_buf,
        );
    }
}
