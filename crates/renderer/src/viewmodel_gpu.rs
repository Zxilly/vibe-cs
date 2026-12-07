//! First-person CS2 Viewmodel renderer (`ViewmodelRenderer`: 1024px FP arms/gloves + 2048px FP
//! weapon, `vnmgraph` clips, independent depth clear, left-hand mirror with flipped cull winding,
//! aim-punch kick, velocity bob & look sway, and 2048×2048 viewmodel self-shadow map) and
//! POV Optics & Flashbang Overlay pass (`PovOverlayRenderer`: sniper scope, AUG/SG553 red-dot
//! `$ent_ironsight`, and CS2 white flashbang blind + captured afterimage blend).

use bytemuck::{Pod, Zeroable};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3, Vec4};
use vibe_cs_source_assets::{
    NativeAnimationKit, NativeBoneTransform, NativeIronsightOpacity, NativePoseTrack,
    NativeUtilitySprites,
};
use wgpu::util::DeviceExt;

use crate::{
    actor_cosmetics_gpu::{
        ActorPbrFrameUniforms, ActorPbrPipelines, CharmImpulseSample, CharmSwingSolver,
        GpuCosmeticModel,
    },
    actor_probes_gpu::ActorProbesGpu,
    camera::{perspective_rh, source_horizontal_to_vertical_fov_deg},
    gpu::GpuContext,
    map_gpu::{upload_fallback_textures, upload_native_texture_2d},
    pipelines::DEPTH_FORMAT,
};

/// Unzoomed CS2 horizontal 4:3 FOV in degrees.
pub const POV_UNZOOMED_FOV: f32 = 90.0;
/// Resolution of the dedicated viewmodel self-shadow depth map.
pub const VIEWMODEL_SHADOW_EDGE: u32 = 2048;

const VIEWMODEL_NEAR: f32 = 0.5;
const VIEWMODEL_FAR: f32 = 128.0;

// CS2 weapon item definition IDs with POV optics.
pub const ITEM_AUG: u16 = 8;
pub const ITEM_AWP: u16 = 9;
pub const ITEM_G3SG1: u16 = 11;
pub const ITEM_SCAR20: u16 = 38;
pub const ITEM_SG553: u16 = 39;
pub const ITEM_SSG08: u16 = 40;

/// Maps Source 2 viewmodel space (+X forward, +Y left, +Z up) into camera eye space (-Z, -X, +Y).
pub const SOURCE_TO_EYE_MAT: Mat4 = Mat4::from_cols(
    Vec4::new(0.0, 0.0, -1.0, 0.0),
    Vec4::new(-1.0, 0.0, 0.0, 0.0),
    Vec4::new(0.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, 0.0, 0.0, 1.0),
);

/// CS2 Classic viewmodel profile (`viewmodel_fov 68`, `offset 2.5, 0, -1.5`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewmodelProfile {
    pub fov: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub offset_z: f32,
}

pub const CLASSIC_VIEWMODEL_PROFILE: ViewmodelProfile = ViewmodelProfile {
    fov: 68.0,
    offset_x: 2.5,
    offset_y: 0.0,
    offset_z: -1.5,
};

// ---------------------------------------------------------------------------
// POV Optics, Bob/Sway, Eye Height, Aim Punch, and Flash Math
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PovWeaponOptics {
    pub zoom1_fov: f32,
    pub zoom2_fov: Option<f32>,
    /// Source VData zoom transition durations indexed by destination zoom level `(0, 1, 2)`.
    pub zoom_time: [f32; 3],
    pub hide_viewmodel_when_zoomed: bool,
}

#[must_use]
pub const fn pov_weapon_optics(item_def: u16) -> Option<PovWeaponOptics> {
    match item_def {
        ITEM_AWP => Some(PovWeaponOptics {
            zoom1_fov: 40.0,
            zoom2_fov: Some(10.0),
            zoom_time: [0.05, 0.05, 0.05],
            hide_viewmodel_when_zoomed: true,
        }),
        ITEM_SSG08 | ITEM_SCAR20 | ITEM_G3SG1 => Some(PovWeaponOptics {
            zoom1_fov: 40.0,
            zoom2_fov: Some(15.0),
            zoom_time: [0.05, 0.05, 0.05],
            hide_viewmodel_when_zoomed: true,
        }),
        ITEM_AUG | ITEM_SG553 => Some(PovWeaponOptics {
            zoom1_fov: 45.0,
            zoom2_fov: None,
            zoom_time: [0.06, 0.10, 0.0],
            hide_viewmodel_when_zoomed: false,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PovZoomTransition {
    pub item_def: u16,
    pub from_level: u8,
    pub to_level: u8,
    pub elapsed_sec: f32,
}

fn zoom_progress(item_def: u16, to_level: u8, elapsed_sec: f32) -> f32 {
    let duration = pov_weapon_optics(item_def)
        .and_then(|o| o.zoom_time.get(usize::from(to_level)).copied())
        .unwrap_or(0.0);
    if duration > 0.0 {
        smoothstep01((elapsed_sec / duration).clamp(0.0, 1.0))
    } else {
        1.0
    }
}

/// Resolves CS2 horizontal 4:3 FOV for a zoomed weapon (with optional smooth zoom transition).
#[must_use]
pub fn pov_zoom_fov(
    item_def: u16,
    zoom_level: u8,
    transition: Option<PovZoomTransition>,
) -> f32 {
    let target_for = |lvl: u8| -> f32 {
        let Some(opt) = pov_weapon_optics(item_def) else {
            return POV_UNZOOMED_FOV;
        };
        match lvl {
            1 => opt.zoom1_fov,
            2 => opt.zoom2_fov.unwrap_or(POV_UNZOOMED_FOV),
            _ => POV_UNZOOMED_FOV,
        }
    };
    let target = target_for(zoom_level);
    if let Some(tr) = transition {
        let start = target_for(tr.from_level);
        start + (target - start) * zoom_progress(item_def, tr.to_level, tr.elapsed_sec)
    } else {
        target
    }
}

/// Evaluates Source 2 `$ent_ironsight` material opacity modulation for AUG/SG553 lenses.
#[must_use]
pub fn pov_ironsight_opacity(opacity: NativeIronsightOpacity, ironsight: f32) -> f32 {
    let cover = (1.0 - ironsight).clamp(0.0, 1.0);
    match opacity {
        NativeIronsightOpacity::Constant { value } => value,
        NativeIronsightOpacity::IronsightPower { exponent } => cover.powf(exponent),
        NativeIronsightOpacity::IronsightScale { scale } => cover * scale,
    }
}

/// Resolves CS2 POV eye height in Source units (64 standing, 46 crouched).
#[must_use]
pub fn solve_pov_eye_height(duck: f32, duck_view_offset: Option<f32>) -> f32 {
    if let Some(off) = duck_view_offset
        && (46.0..=64.0).contains(&off)
    {
        return off;
    }
    let d = if duck.is_finite() {
        duck.clamp(0.0, 1.0)
    } else {
        0.0
    };
    64.0 - 18.0 * d
}

/// Resolves POV camera angles with CS2 aim-punch applied (Source degrees, +pitch down).
#[must_use]
pub fn solve_pov_camera_angles(
    yaw_deg: f32,
    pitch_deg: f32,
    aim_punch_pitch: f32,
    aim_punch_yaw: f32,
) -> (f32, f32) {
    let yaw = (yaw_deg + aim_punch_yaw + 180.0).rem_euclid(360.0) - 180.0;
    let pitch = (pitch_deg + aim_punch_pitch).clamp(-89.9, 89.9);
    (yaw, pitch)
}

/// Camera-local viewmodel bob & sway displacement (Source units & degrees).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ViewmodelBobAndSway {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    pub roll_deg: f32,
}

impl ViewmodelBobAndSway {
    /// Converts bob & sway into a camera-local `Mat4` composed after view-punch & profile offset.
    #[must_use]
    pub fn to_matrix(&self) -> Mat4 {
        let rot = Quat::from_euler(
            EulerRot::XYZ,
            self.pitch_deg.to_radians(),
            self.yaw_deg.to_radians(),
            self.roll_deg.to_radians(),
        );
        Mat4::from_rotation_translation(rot, Vec3::new(self.x, self.y, self.z))
    }
}

/// Evaluates CS2 velocity bob, crouch dampening, air dip, and angular look sway.
#[must_use]
pub fn solve_viewmodel_bob_and_sway(
    horizontal_speed: f32,
    vertical_speed: f32,
    airborne: bool,
    duck: f32,
    yaw_velocity_deg_per_sec: f32,
    pitch_velocity_deg_per_sec: f32,
    source_time_sec: f32,
) -> ViewmodelBobAndSway {
    let movement = (horizontal_speed / 250.0).clamp(0.0, 1.0);
    let crouch = duck.clamp(0.0, 1.0);
    let phase = std::f32::consts::TAU * 1.7 * source_time_sec;
    let stride = if airborne {
        0.0
    } else {
        movement * (1.0 - 0.55 * crouch)
    };
    let turn = (yaw_velocity_deg_per_sec / 360.0).clamp(-1.0, 1.0);
    let look = (pitch_velocity_deg_per_sec / 360.0).clamp(-1.0, 1.0);
    let air = if airborne {
        (vertical_speed / 260.0).clamp(-1.0, 1.0)
    } else {
        0.0
    };

    ViewmodelBobAndSway {
        x: 0.44 * stride * phase.sin() - 0.62 * turn,
        y: 0.32 * stride * (2.0 * phase).cos() - 0.33 * look - 0.55 * air - 0.14 * crouch,
        z: 0.28 * stride * (2.0 * phase).sin(),
        yaw_deg: -1.8 * turn,
        pitch_deg: 0.65 * stride * (2.0 * phase).sin() - 1.6 * look + 1.1 * air,
        roll_deg: 0.85 * stride * phase.sin() - 1.2 * turn,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PovFlashMode {
    #[default]
    Observer,
    InEye,
}

/// State driving the CS2 POV scope, rifle red-dot sight, and flashbang overlay pass.
#[derive(Debug, Clone, Default)]
pub struct PovOverlayState {
    pub weapon_item: Option<u16>,
    pub zoom_level: u8,
    pub scope_alpha: f32,
    pub scope_transition: Option<PovZoomTransition>,
    /// Optional custom RGB dot color in display sRGB `[0, 1]` (defaults to CS2 green `[0.32, 1.0, 0.09]`).
    pub rifle_dot_color: Option<[f32; 3]>,
    /// Normalized weapon inaccuracy `[0, 1]` driving scope reticle & red-dot blur.
    pub scope_inaccuracy: f32,
    /// Normalized movement speed `[0, 1]` driving peripheral/reticle blur.
    pub movement: f32,
    /// Seconds of flash blind remaining.
    pub flash_remaining: f32,
    /// Peak CS2 flash alpha byte `[0, 255]`.
    pub flash_max_alpha: f32,
    /// Total flash duration in seconds when known from demo onset.
    pub flash_duration: Option<f32>,
    /// Tick when the active flashbang detonated (identifies matching afterimage capture).
    pub flash_onset_tick: Option<f64>,
    /// When set, captures the live scene into the flash afterimage texture at the end of this frame.
    pub flash_capture_onset_tick: Option<f64>,
    pub flash_view_id: Option<String>,
    pub flash_mode: PovFlashMode,
    /// Observer flash scale `[0, 1]` (defaults to `0.6`).
    pub observer_flash_opacity: Option<f32>,
}

/// Computes `(flash_alpha, screenshot_afterimage_alpha)` for either Observer or In-Eye flash mode.
#[must_use]
pub fn pov_flash_alphas(state: &PovOverlayState) -> (f32, f32) {
    if !(state.flash_remaining > 0.0 && state.flash_max_alpha > 0.0) {
        return (0.0, 0.0);
    }
    let peak = (state.flash_max_alpha / 255.0).clamp(0.0, 1.0);
    let duration = state
        .flash_duration
        .filter(|d| *d > 0.0)
        .unwrap_or_else(|| state.flash_remaining.max(2.0));
    match state.flash_mode {
        PovFlashMode::InEye => {
            let fade_sec = if let Some(dur) = state.flash_duration.filter(|d| *d > 0.0) {
                (dur - (dur / 4.0).min(0.5)).max(1e-4)
            } else {
                0.75
            };
            let flash_a = peak * smoothstep01((state.flash_remaining / fade_sec).clamp(0.0, 1.0));
            let shot_a = peak * smoothstep01((state.flash_remaining / duration).clamp(0.0, 1.0));
            (flash_a, shot_a)
        }
        PovFlashMode::Observer => {
            let obs_opacity = state.observer_flash_opacity.unwrap_or(0.6).clamp(0.0, 1.0);
            let obs = 0.12 * obs_opacity * peak;
            let rem = (state.flash_remaining / duration.clamp(1e-4, 2.0)).clamp(0.0, 1.0);
            let flash_a = obs * rem.powi(3);
            let shot_a = obs * smoothstep01((state.flash_remaining / duration).clamp(0.0, 1.0));
            (flash_a, shot_a)
        }
    }
}

/// Returns `true` when the active zoom hides the first-person viewmodel (AWP/SSG08/SCAR20/G3SG1).
#[must_use]
pub fn should_hide_viewmodel_for_zoom(item_def: Option<u16>, zoom_level: u8) -> bool {
    if zoom_level == 0 {
        return false;
    }
    item_def
        .and_then(pov_weapon_optics)
        .is_some_and(|o| o.hide_viewmodel_when_zoomed)
}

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
    pub has_sky_cube: bool,
    pub backdrop_intensity: [f32; 3],
    pub backdrop_yaw_rad: f32,
    /// Recent impulses for `vibe_charm_swing` spring physics.
    pub charm_impulses: &'a [CharmImpulseSample],
}

/// First-person viewmodel renderer owning the 2048×2048 self-shadow depth map, skinning palette
/// buffer, and eye-space `vnmgraph` pose solver.
pub struct ViewmodelRenderer {
    pub visible: bool,
    pub left_handed: bool,
    pub arms_base_slot: u32,
    pub weapon_base_slot: u32,
    pub muzzle_attachment_eye: Option<Mat4>,
    pub shell_eject_attachment_eye: Option<Mat4>,

    shadow_tex: wgpu::Texture,
    shadow_view: wgpu::TextureView,
    _dummy_shadow_tex: wgpu::Texture,
    dummy_shadow_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    samp_repeat: wgpu::Sampler,
    samp_clamp: wgpu::Sampler,
    fallback_cube: wgpu::TextureView,
    active_sky_cube: wgpu::TextureView,

    frame_buf: wgpu::Buffer,
    shadow_frame_buf: wgpu::Buffer,
    skin_buf: wgpu::Buffer,
    skin_capacity: usize,
    shadow_frame_bg: wgpu::BindGroup,
    frame_bg: wgpu::BindGroup,
    bone_scratch: Vec<[[f32; 4]; 4]>,
    frame_uniforms: ActorPbrFrameUniforms,
    shadow_uniforms: ActorPbrFrameUniforms,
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
    /// Creates a new [`ViewmodelRenderer`] with a dedicated 2048×2048 `Depth32Float` self-shadow map.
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
            anisotropy_clamp: 8,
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
            skin_capacity,
            shadow_frame_bg,
            frame_bg,
            bone_scratch: Vec::with_capacity(256),
            frame_uniforms,
            shadow_uniforms,
        }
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

    fn rebuild_frame_bind_groups(&mut self, device: &wgpu::Device, pipelines: &ActorPbrPipelines) {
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

    /// Evaluates viewmodel `vnmgraph` animation, left-hand mirror, view-punch, bob/sway,
    /// charm spring physics, and texel-snapped 2048×2048 sun self-shadow matrix.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        gpu: &GpuContext,
        pipelines: &ActorPbrPipelines,
        kit: &NativeAnimationKit,
        arms: &GpuCosmeticModel,
        weapon: Option<&GpuCosmeticModel>,
        aspect: f32,
        input: &ViewmodelFrameInput<'_>,
    ) -> bool {
        self.visible = false;
        self.muzzle_attachment_eye = None;
        self.shell_eject_attachment_eye = None;
        if input.hide_viewmodel {
            return false;
        }
        let Some(vm_skel) = kit.viewmodel_skeleton() else {
            return false;
        };

        self.left_handed = input.left_handed;
        let root_eye = build_viewmodel_root_matrix(
            input.left_handed,
            input.view_punch_deg,
            input.profile,
            input.bob_sway,
        );

        // Resolve active viewmodel clip from `weapon.viewmodel_actions` (falling back to idle).
        let weapon_entry = input.weapon_item.and_then(|id| kit.weapon_by_item(id));
        let active_track = weapon_entry.and_then(|w| {
            w.viewmodel_actions
                .get(input.action_branch)
                .or_else(|| w.viewmodel_actions.get("idle"))
                .and_then(|name| kit.action_clip(name))
        });
        let idle_track = weapon_entry.and_then(|w| {
            w.viewmodel_actions
                .get("idle")
                .and_then(|name| kit.action_clip(name))
        });

        let mut vm_local = sample_viewmodel_skeleton(
            vm_skel.bind.as_slice(),
            active_track,
            input.action_age_sec,
            idle_track,
            input.idle_age_sec,
        );

        // Apply AUG/SG553 ironsight shift when aiming down sight.
        if input.ironsight > 0.01
            && let Some(item) = input.weapon_item
            && let Some(shift) = rifle_sight_shift(item)
        {
            for (i, parent) in vm_skel.parents.iter().enumerate() {
                if parent.is_none() {
                    vm_local[i].translation[0] += shift[0] * input.ironsight;
                    vm_local[i].translation[1] += (shift[1] + 2.5) * input.ironsight;
                    vm_local[i].translation[2] += (shift[2] + 1.5) * input.ironsight;
                }
            }
        }

        let vm_world = compose_skeleton(&vm_skel.parents, &vm_local);

        // Build arms skinning matrices in eye space.
        self.bone_scratch.clear();
        self.arms_base_slot = 0;
        let arms_world = map_model_bones(
            &arms.bone_names,
            &arms.bone_parents,
            &arms.bone_bind,
            &vm_skel.names,
            &vm_world,
        );
        for (mw, inv) in arms_world.iter().zip(&arms.inverse_binds) {
            self.bone_scratch
                .push((root_eye * *mw * *inv).to_cols_array_2d());
        }

        // Build weapon skinning matrices in eye space (attached to `wpn` bone + secondary weapon rig + charm).
        let mut combined_min = transform_aabb_min_max(root_eye, arms.local_bounds_min, arms.local_bounds_max);
        self.weapon_base_slot = self.bone_scratch.len() as u32;
        if let Some(wpn) = weapon {
            let wpn_rig_pair = wpn
                .rig
                .as_deref()
                .and_then(|path| kit.skeleton_by_path(path));
            let mount_idx = wpn_rig_pair
                .and_then(|(rig_id, _)| vm_skel.secondary_mounts.get(&rig_id).copied())
                .or_else(|| vm_skel.bone("wpn"))
                .unwrap_or(0);
            let mount_m = vm_world.get(mount_idx).copied().unwrap_or(Mat4::IDENTITY);
            let wpn_root_eye = root_eye * mount_m * wpn.attach_inv_bind;

            let mut wpn_local = wpn.bone_bind.clone();
            if let Some((rig_id, rig_skel)) = wpn_rig_pair {
                let sec = active_track
                    .and_then(|t| find_secondary(t, rig_id))
                    .or_else(|| idle_track.and_then(|t| find_secondary(t, rig_id)));
                if let Some(sec_track) = sec {
                    let phase = if sec_track.duration > 1e-4 {
                        (input.action_age_sec / sec_track.duration).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let sampled = sample_track_frame(&sec_track.frames, phase);
                    for (i, b_name) in wpn.bone_names.iter().enumerate() {
                        if let Some(r_idx) = rig_skel.bone(b_name)
                            && let (Some(&sb), Some(&sp)) =
                                (rig_skel.bind.get(r_idx), sampled.get(r_idx))
                        {
                            for axis in 0..3 {
                                wpn_local[i].translation[axis] +=
                                    sp.translation[axis] - sb.translation[axis];
                            }
                            let q_dst = Quat::from_array(wpn.bone_bind[i].rotation).normalize();
                            let q_src_b = Quat::from_array(sb.rotation).normalize();
                            let q_src_p = Quat::from_array(sp.rotation).normalize();
                            wpn_local[i].rotation =
                                ((q_dst * q_src_b.conjugate()) * q_src_p).normalize().to_array();
                        }
                    }
                }
            }

            let mut wpn_world = compose_skeleton(&wpn.bone_parents, &wpn_local);

            // Apply `vibe_charm_swing` spring physics if present on this weapon.
            if let Some(charm) = &wpn.charm_swing {
                let inertia = CharmSwingSolver::accumulate_inertia(input.charm_impulses);
                let parent_m = charm
                    .parent_bone
                    .and_then(|p| wpn_world.get(p).copied())
                    .unwrap_or(Mat4::IDENTITY);
                let delta = charm.evaluate_delta(input.camera_to_world * wpn_root_eye * parent_m, inertia);
                if let Some(slot) = wpn_world.get_mut(charm.bone_index) {
                    *slot = parent_m * delta * (parent_m.inverse() * *slot);
                }
            }

            self.muzzle_attachment_eye =
                wpn.world_attachment_matrix("muzzle_flash", &wpn_world, wpn_root_eye);
            self.shell_eject_attachment_eye = wpn
                .world_attachment_matrix("weapon_eject", &wpn_world, wpn_root_eye)
                .or_else(|| wpn.world_attachment_matrix("shell_eject", &wpn_world, wpn_root_eye));

            for (mw, inv) in wpn_world.iter().zip(&wpn.inverse_binds) {
                self.bone_scratch
                    .push((wpn_root_eye * *mw * *inv).to_cols_array_2d());
            }

            let w_bounds =
                transform_aabb_min_max(wpn_root_eye, wpn.local_bounds_min, wpn.local_bounds_max);
            combined_min.0 = combined_min.0.min(w_bounds.0);
            combined_min.1 = combined_min.1.max(w_bounds.1);
        }

        // Grow GPU bone storage buffer if needed and upload.
        if self.bone_scratch.len() > self.skin_capacity {
            self.skin_capacity = self.bone_scratch.len().next_power_of_two();
            self.skin_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("viewmodel-skin-bones"),
                size: (self.skin_capacity * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebuild_frame_bind_groups(&gpu.device, pipelines);
        }
        gpu.queue
            .write_buffer(&self.skin_buf, 0, bytemuck::cast_slice(&self.bone_scratch));

        // Compute viewmodel perspective projection and texel-snapped 2048x2048 sun shadow projection.
        let h_fov = if input.profile.fov > 1.0 && input.profile.fov < 179.0 {
            input.profile.fov
        } else {
            CLASSIC_VIEWMODEL_PROFILE.fov
        };
        let v_fov_rad = source_horizontal_to_vertical_fov_deg(h_fov).to_radians();
        let proj = perspective_rh(v_fov_rad, aspect.max(0.05), VIEWMODEL_NEAR, VIEWMODEL_FAR);

        let has_sun = input.sun_dir_world.length_squared() > 1e-6
            && input.sun_color.length_squared() > 1e-6;
        let (sun_vp, sun_bias) = if has_sun {
            compute_viewmodel_sun_shadow_matrix(
                input.sun_dir_world.normalize(),
                input.camera_to_world,
                combined_min.0,
                combined_min.1,
            )
        } else {
            (Mat4::IDENTITY, 0.001)
        };

        let eye_world = input.camera_to_world.w_axis.truncate();
        let mut vm_to_world_rot = input.camera_to_world;
        vm_to_world_rot.w_axis = Vec4::W;
        let anchor_world = Vec3::new(
            input.player_source_pos[0],
            input.player_source_pos[2],
            -input.player_source_pos[1],
        );

        self.frame_uniforms = ActorPbrFrameUniforms {
            view_proj: proj.to_cols_array_2d(),
            viewmodel_sun_matrix: sun_vp.to_cols_array_2d(),
            viewmodel_to_world: vm_to_world_rot.to_cols_array_2d(),
            eye_pos: [eye_world.x, eye_world.y, eye_world.z, 1.0],
            sun_dir: [
                input.sun_dir_world.x,
                input.sun_dir_world.y,
                input.sun_dir_world.z,
                if has_sun { 1.0 } else { 0.0 },
            ],
            sun_color: [input.sun_color.x, input.sun_color.y, input.sun_color.z, sun_bias],
            sky_color: [
                input.sky_color.x,
                input.sky_color.y,
                input.sky_color.z,
                if input.has_sky_cube { 1.0 } else { 0.0 },
            ],
            ground_color: [input.ground_color.x, input.ground_color.y, input.ground_color.z, 0.0],
            backdrop_intensity: [
                input.backdrop_intensity[0],
                input.backdrop_intensity[1],
                input.backdrop_intensity[2],
                input.backdrop_yaw_rad,
            ],
            viewmodel_anchor: [anchor_world.x, anchor_world.y, anchor_world.z, input.ironsight],
            clip_plane: [0.0, -1.0, 0.0, 1e9],
        };
        self.shadow_uniforms = self.frame_uniforms;
        self.shadow_uniforms.view_proj = sun_vp.to_cols_array_2d();

        gpu.queue
            .write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&self.frame_uniforms));
        gpu.queue.write_buffer(
            &self.shadow_frame_buf,
            0,
            bytemuck::bytes_of(&self.shadow_uniforms),
        );

        self.visible = true;
        true
    }

    /// Renders arms + weapon into the independent 2048×2048 viewmodel sun self-shadow depth map.
    pub fn render_self_shadow(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &ActorPbrPipelines,
        arms: &GpuCosmeticModel,
        weapon: Option<&GpuCosmeticModel>,
    ) {
        if !self.visible || self.frame_uniforms.sun_dir[3] < 0.5 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewmodel-self-shadow-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadow_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipelines.shadow_depth_double);
        pass.set_bind_group(0, &self.shadow_frame_bg, &[]);

        draw_model_depth(&mut pass, arms, self.arms_base_slot);
        if let Some(wpn) = weapon {
            draw_model_depth(&mut pass, wpn, self.weapon_base_slot);
        }
    }

    /// Renders the viewmodel into the HDR target with an independent depth clear so the weapon
    /// never clips into world walls while preserving the rendered world color.
    #[allow(clippy::too_many_arguments)]
    pub fn render_color(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        hdr_color_view: &wgpu::TextureView,
        resolve_target: Option<&wgpu::TextureView>,
        depth_view: &wgpu::TextureView,
        pipelines: &ActorPbrPipelines,
        probes: &ActorProbesGpu,
        shadow_bg: &wgpu::BindGroup,
        arms: &GpuCosmeticModel,
        weapon: Option<&GpuCosmeticModel>,
        samples: u32,
        viewport: Option<(u32, u32, u32, u32)>,
    ) {
        if !self.visible {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewmodel-color-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hdr_color_view,
                depth_slice: None,
                resolve_target,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some((vx, vy, vw, vh)) = viewport {
            pass.set_viewport(vx as f32, vy as f32, vw as f32, vh as f32, 0.0, 1.0);
            pass.set_scissor_rect(vx, vy, vw, vh);
        }
        pass.set_bind_group(0, &self.frame_bg, &[]);
        pass.set_bind_group(1, &probes.bind_group, &[]);
        pass.set_bind_group(3, shadow_bg, &[]);

        // Draw opaque passes first, then blended/additive glass scopes & lenses.
        for transparent_pass in [false, true] {
            draw_model_color(
                &mut pass,
                pipelines,
                arms,
                self.arms_base_slot,
                samples,
                self.left_handed,
                transparent_pass,
            );
            if let Some(wpn) = weapon {
                draw_model_color(
                    &mut pass,
                    pipelines,
                    wpn,
                    self.weapon_base_slot,
                    samples,
                    self.left_handed,
                    transparent_pass,
                );
            }
        }
    }
}

/// Builds the eye-space viewmodel root matrix composing left-hand mirror, view-punch kick,
/// profile offset, bob & sway, and Source-to-eye axis alignment.
#[must_use]
pub fn build_viewmodel_root_matrix(
    left_handed: bool,
    view_punch_deg: [f32; 3],
    profile: ViewmodelProfile,
    bob_sway: ViewmodelBobAndSway,
) -> Mat4 {
    let sign = if left_handed { -1.0 } else { 1.0 };
    let mirror = Mat4::from_scale(Vec3::new(sign, 1.0, 1.0));

    let punch_rot = Quat::from_euler(
        EulerRot::YXZ,
        sign * view_punch_deg[1].to_radians(),
        -view_punch_deg[0].to_radians(),
        -sign * view_punch_deg[2].to_radians(),
    );
    let punch_mat = Mat4::from_quat(punch_rot);
    let offset = punch_mat.transform_vector3(Vec3::new(
        profile.offset_x,
        profile.offset_z,
        -profile.offset_y,
    ));
    let sway = Mat4::from_rotation_translation(punch_rot, offset) * bob_sway.to_matrix();
    mirror * sway * SOURCE_TO_EYE_MAT
}

/// Computes the texel-snapped orthographic sun shadow view-projection matrix and depth bias
/// for the 2048×2048 viewmodel self-shadow map.
#[must_use]
pub fn compute_viewmodel_sun_shadow_matrix(
    sun_dir_world: Vec3,
    camera_to_world: Mat4,
    bounds_min_eye: Vec3,
    bounds_max_eye: Vec3,
) -> (Mat4, f32) {
    let cam_rot = Mat3::from_mat4(camera_to_world);
    let sun_eye = (cam_rot.transpose() * sun_dir_world).normalize_or_zero();
    let up_ref = if sun_eye.y.abs() > 0.99 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let right = up_ref.cross(sun_eye).normalize_or_zero();
    let up = sun_eye.cross(right).normalize_or_zero();
    let light_to_eye = Mat3::from_cols(right, up, sun_eye);
    let eye_to_light = light_to_eye.transpose();

    // Transform the 8 eye-space AABB corners into light space.
    let mut l_min = Vec3::splat(f32::INFINITY);
    let mut l_max = Vec3::splat(f32::NEG_INFINITY);
    for xi in 0..2 {
        for yi in 0..2 {
            for zi in 0..2 {
                let c = Vec3::new(
                    if xi == 0 { bounds_min_eye.x } else { bounds_max_eye.x },
                    if yi == 0 { bounds_min_eye.y } else { bounds_max_eye.y },
                    if zi == 0 { bounds_min_eye.z } else { bounds_max_eye.z },
                );
                let lc = eye_to_light * c;
                l_min = l_min.min(lc);
                l_max = l_max.max(lc);
            }
        }
    }

    let size = (l_max - l_min + Vec3::ONE).ceil().max(Vec3::ONE);
    let edge = VIEWMODEL_SHADOW_EDGE as f32;
    let texel_x = size.x / edge;
    let texel_y = size.y / edge;
    let cx = (f32::midpoint(l_min.x, l_max.x) / texel_x).round() * texel_x;
    let cy = (f32::midpoint(l_min.y, l_max.y) / texel_y).round() * texel_y;

    let cam_pos = light_to_eye * Vec3::new(cx, cy, l_max.z + 1.0);
    let view = Mat4::from_cols(
        Vec4::new(right.x, up.x, sun_eye.x, 0.0),
        Vec4::new(right.y, up.y, sun_eye.y, 0.0),
        Vec4::new(right.z, up.z, sun_eye.z, 0.0),
        Vec4::new(-right.dot(cam_pos), -up.dot(cam_pos), -sun_eye.dot(cam_pos), 1.0),
    );
    let near = 0.5f32;
    let far = (l_max.z - l_min.z + 2.0).max(near + 1.0);
    let proj = ortho_rh(-size.x * 0.5, size.x * 0.5, -size.y * 0.5, size.y * 0.5, near, far);
    let bias = texel_x.max(texel_y) / (far - near);
    (proj * view, bias)
}

// ---------------------------------------------------------------------------
// POV Optics & Flashbang Overlay Renderer (`shaders/pov_overlay.wgsl`)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PovOverlayUniforms {
    /// `[aperture_scale_x, aperture_scale_y, opacity, blur]`.
    pub scope_params: [f32; 4],
    /// `[line_blur_width, flash_alpha, screenshot_alpha, 0.0]`.
    pub extra_params: [f32; 4],
    /// `[dot_r, dot_g, dot_b, 0.0]`.
    pub dot_color: [f32; 4],
}

struct SceneCopyTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
}

struct FlashCaptureTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    onset_tick: f64,
    view_id: Option<String>,
}

/// Full-screen post-tonemap POV overlay renderer for sniper scopes, AUG/SG553 red-dot sights,
/// and CS2 flashbang blind + captured afterimage compositing.
pub struct PovOverlayRenderer {
    bgl: wgpu::BindGroupLayout,
    sniper_pipeline: wgpu::RenderPipeline,
    rifle_pipeline: wgpu::RenderPipeline,
    flash_pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    samp_clamp: wgpu::Sampler,
    scope_circle_view: wgpu::TextureView,
    scope_lens_view: wgpu::TextureView,
    scope_line_blur_view: wgpu::TextureView,
    fallback_transparent: wgpu::TextureView,
    scene_copy: Option<SceneCopyTarget>,
    flash_capture: Option<FlashCaptureTarget>,
    has_scope_sprites: bool,
}

impl std::fmt::Debug for PovOverlayRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PovOverlayRenderer")
            .field("has_scope_sprites", &self.has_scope_sprites)
            .field("has_flash_capture", &self.flash_capture.is_some())
            .finish_non_exhaustive()
    }
}

impl PovOverlayRenderer {
    /// Compiles `shaders/pov_overlay.wgsl` and creates sniper, rifle-sight, and flash pipelines.
    pub fn new(gpu: &GpuContext, target_format: wgpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pov-overlay-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/pov_overlay.wgsl").into()),
        });

        let tex2d = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pov-overlay-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex2d(1),
                tex2d(2),
                tex2d(3),
                tex2d(4),
                tex2d(5),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pov-overlay-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let premult_blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        });

        let make_pipe = |label: &str, fs_entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs_entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: gpu.pipeline_cache.as_ref(),
            })
        };

        let sniper_pipeline = make_pipe("pov-sniper-scope", "fs_sniper_scope", premult_blend);
        let rifle_pipeline = make_pipe("pov-rifle-sight", "fs_rifle_sight", premult_blend);
        let flash_pipeline = make_pipe("pov-flash-overlay", "fs_flash_overlay", None);

        let init = PovOverlayUniforms {
            scope_params: [1.0, 1.0, 0.0, 0.0],
            extra_params: [0.01, 0.0, 0.0, 0.0],
            dot_color: [0.32, 1.0, 0.09, 1.0],
        };
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pov-overlay-uniform"),
            contents: bytemuck::bytes_of(&init),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let samp_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pov-overlay-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_transparent = create_1x1_rgba(device, queue, [0, 0, 0, 0]);

        Self {
            bgl,
            sniper_pipeline,
            rifle_pipeline,
            flash_pipeline,
            uniform_buf,
            samp_clamp,
            scope_circle_view: fallback_transparent.clone(),
            scope_lens_view: fallback_transparent.clone(),
            scope_line_blur_view: fallback_transparent.clone(),
            fallback_transparent,
            scene_copy: None,
            flash_capture: None,
            has_scope_sprites: false,
        }
    }

    /// Uploads CS2 HUD scope textures (`scope_circle`, `scope_lens`, `scope_line_blur`) from
    /// [`NativeUtilitySprites`].
    pub fn set_scope_sprites(&mut self, gpu: &GpuContext, sprites: &NativeUtilitySprites) {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let has_bc = gpu.has_bc_compression;
        if let Some(v) = upload_native_texture_2d(device, queue, &sprites.scope_circle, false, has_bc) {
            self.scope_circle_view = v;
        }
        if let Some(v) = upload_native_texture_2d(device, queue, &sprites.scope_lens, false, has_bc) {
            self.scope_lens_view = v;
        }
        if let Some(v) = upload_native_texture_2d(device, queue, &sprites.scope_line_blur, false, has_bc)
        {
            self.scope_line_blur_view = v;
        }
        self.has_scope_sprites = true;
    }

    /// Renders active sniper scope, AUG/SG553 red-dot sight, and CS2 flashbang blind + afterimage
    /// over the tonemapped presentation target.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_tex: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        target_format: wgpu::TextureFormat,
        state: &PovOverlayState,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let item = state
            .scope_transition
            .map(|t| t.item_def)
            .or(state.weapon_item);
        let is_rifle_sight = matches!(item, Some(ITEM_AUG | ITEM_SG553));
        let is_sniper = item
            .and_then(pov_weapon_optics)
            .is_some_and(|o| o.hide_viewmodel_when_zoomed);

        let scope_opacity = if !self.has_scope_sprites || !is_sniper {
            0.0
        } else if let Some(tr) = state.scope_transition {
            let start = f32::from(u8::from(tr.from_level > 0));
            let target = f32::from(u8::from(tr.to_level > 0));
            start + (target - start) * zoom_progress(tr.item_def, tr.to_level, tr.elapsed_sec)
        } else if state.scope_alpha > 0.0 {
            state.scope_alpha.clamp(0.0, 1.0)
        } else {
            f32::from(u8::from(state.zoom_level > 0))
        };

        let sight_opacity = if !is_rifle_sight {
            0.0
        } else if let Some(tr) = state.scope_transition {
            let start = f32::from(u8::from(tr.from_level > 0));
            let target = f32::from(u8::from(tr.to_level > 0));
            start + (target - start) * zoom_progress(tr.item_def, tr.to_level, tr.elapsed_sec)
        } else {
            f32::from(u8::from(state.zoom_level > 0))
        };

        let (flash_alpha, screenshot_alpha) = pov_flash_alphas(state);
        if scope_opacity <= 0.0
            && sight_opacity <= 0.0
            && flash_alpha <= 0.0
            && state.flash_capture_onset_tick.is_none()
        {
            return;
        }

        let short_side = width.min(height) as f32;
        let move_blur = smoothstep01(((state.movement - 0.25) / 0.6).clamp(0.0, 1.0));
        let blur = state.scope_inaccuracy.clamp(0.0, 1.0).max(move_blur);
        let dot_rgb = state.rifle_dot_color.unwrap_or([0.32, 1.0, 0.09]);

        // 1. Scope or AUG/SG553 red-dot pass.
        if sight_opacity > 0.0 || scope_opacity > 0.0 {
            let (aperture_x, aperture_y, opacity, line_blur_w, pipe) = if sight_opacity > 0.0 {
                let ratio = if item == Some(ITEM_SG553) { 0.51 } else { 0.55 };
                let lens_size = (ratio * short_side).max(1.0);
                (
                    width as f32 / lens_size,
                    height as f32 / lens_size,
                    sight_opacity,
                    0.01,
                    &self.rifle_pipeline,
                )
            } else {
                let lens_size = ((790.0 / 972.0) * short_side).max(1.0);
                (
                    width as f32 / lens_size,
                    height as f32 / lens_size,
                    scope_opacity,
                    (7.0 + 21.0 * blur) / 790.0,
                    &self.sniper_pipeline,
                )
            };

            let u = PovOverlayUniforms {
                scope_params: [aperture_x, aperture_y, opacity, blur],
                extra_params: [line_blur_w, 0.0, 0.0, 0.0],
                dot_color: [dot_rgb[0], dot_rgb[1], dot_rgb[2], 1.0],
            };
            queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
            let bg = self.make_bind_group(
                device,
                &self.fallback_transparent,
                &self.fallback_transparent,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pov-scope-overlay-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // 2. Flashbang blind + captured afterimage pass.
        if flash_alpha > 0.0 {
            let needs_realloc = self.scene_copy.as_ref().is_none_or(|c| {
                c.width != width || c.height != height || c.format != target_format
            });
            if needs_realloc {
                let (texture, view) =
                    create_copy_texture(device, "pov-scene-copy", width, height, target_format);
                self.scene_copy = Some(SceneCopyTarget {
                    texture,
                    view,
                    width,
                    height,
                    format: target_format,
                });
            }
            let scene_copy = self.scene_copy.as_ref().expect("scene copy");
            encoder.copy_texture_to_texture(
                target_tex.as_image_copy(),
                scene_copy.texture.as_image_copy(),
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );

            let matches_capture = self.flash_capture.as_ref().is_some_and(|cap| {
                state
                    .flash_onset_tick
                    .is_some_and(|o| (o - cap.onset_tick).abs() < 1e-3)
                    && cap.view_id == state.flash_view_id
            });
            let (flash_view, eff_shot_alpha) = if matches_capture {
                (&self.flash_capture.as_ref().unwrap().view, screenshot_alpha)
            } else {
                (&self.fallback_transparent, 0.0)
            };

            let u = PovOverlayUniforms {
                scope_params: [1.0, 1.0, 0.0, 0.0],
                extra_params: [0.01, flash_alpha, eff_shot_alpha, 0.0],
                dot_color: [dot_rgb[0], dot_rgb[1], dot_rgb[2], 1.0],
            };
            queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
            let bg = self.make_bind_group(device, &scene_copy.view, flash_view);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pov-flash-overlay-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.flash_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // 3. Capture flash-onset afterimage when a flashbang is about to blind the player.
        if let Some(onset) = state.flash_capture_onset_tick {
            let needs_realloc = self.flash_capture.as_ref().is_none_or(|cap| {
                cap.width != width || cap.height != height || cap.format != target_format
            });
            if needs_realloc {
                let (texture, view) = create_copy_texture(
                    device,
                    "pov-flash-afterimage",
                    width,
                    height,
                    target_format,
                );
                self.flash_capture = Some(FlashCaptureTarget {
                    texture,
                    view,
                    width,
                    height,
                    format: target_format,
                    onset_tick: onset,
                    view_id: state.flash_view_id.clone(),
                });
            } else if let Some(cap) = self.flash_capture.as_mut() {
                cap.onset_tick = onset;
                cap.view_id.clone_from(&state.flash_view_id);
            }
            let cap = self.flash_capture.as_ref().expect("flash capture");
            encoder.copy_texture_to_texture(
                target_tex.as_image_copy(),
                cap.texture.as_image_copy(),
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    fn make_bind_group(
        &self,
        device: &wgpu::Device,
        scene_view: &wgpu::TextureView,
        flash_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pov-overlay-bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.scope_circle_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.scope_lens_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.scope_line_blur_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(scene_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(flash_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.samp_clamp),
                },
            ],
        })
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn draw_model_depth<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    model: &'a GpuCosmeticModel,
    base_slot: u32,
) {
    pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
    pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    for draw in &model.draws {
        if draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend || draw.additive {
            continue;
        }
        pass.draw_indexed(
            draw.first_index..draw.first_index + draw.index_count,
            0,
            base_slot..base_slot + 1,
        );
    }
}

fn draw_model_color<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipelines: &'a ActorPbrPipelines,
    model: &'a GpuCosmeticModel,
    base_slot: u32,
    samples: u32,
    left_handed: bool,
    transparent_pass: bool,
) {
    pass.set_vertex_buffer(0, model.vertex_buffer.slice(..));
    pass.set_index_buffer(model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    for draw in &model.draws {
        let is_trans =
            draw.additive || draw.alpha_mode == vibe_cs_source_assets::NativeAlphaMode::Blend;
        if is_trans != transparent_pass {
            continue;
        }
        pass.set_pipeline(pipelines.select_pipeline(samples, draw, left_handed));
        pass.set_bind_group(2, &draw.material_bg, &[]);
        pass.draw_indexed(
            draw.first_index..draw.first_index + draw.index_count,
            0,
            base_slot..base_slot + 1,
        );
    }
}

fn rifle_sight_shift(item: u16) -> Option<[f32; 3]> {
    match item {
        ITEM_AUG => Some([1.3662, 3.6318, 0.0043]),
        ITEM_SG553 => Some([0.0699, 5.2019, 1.1901]),
        _ => None,
    }
}

fn sample_viewmodel_skeleton(
    bind: &[NativeBoneTransform],
    active: Option<&NativePoseTrack>,
    age: f32,
    idle: Option<&NativePoseTrack>,
    idle_age: f32,
) -> Vec<NativeBoneTransform> {
    let base = if let Some(idle_t) = idle
        && !idle_t.frames.is_empty()
    {
        let phase = if idle_t.duration > 1e-4 {
            (idle_age / idle_t.duration).rem_euclid(1.0)
        } else {
            0.0
        };
        sample_track_frame(&idle_t.frames, phase)
    } else {
        bind.to_vec()
    };

    let Some(act) = active else {
        return base;
    };
    if act.frames.is_empty() {
        return base;
    }
    let phase = if act.duration > 1e-4 {
        (age / act.duration).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let sampled = sample_track_frame(&act.frames, phase);
    if !act.additive {
        return sampled;
    }
    base.iter()
        .zip(&sampled)
        .map(|(b, a)| {
            let qb = Quat::from_array(b.rotation).normalize();
            let qa = Quat::from_array(a.rotation).normalize();
            NativeBoneTransform {
                rotation: (qb * qa).normalize().to_array(),
                translation: [
                    b.translation[0] + a.translation[0],
                    b.translation[1] + a.translation[1],
                    b.translation[2] + a.translation[2],
                ],
                scale: b.scale + a.scale,
            }
        })
        .collect()
}

fn sample_track_frame(
    frames: &[Vec<NativeBoneTransform>],
    phase: f32,
) -> Vec<NativeBoneTransform> {
    if frames.len() <= 1 {
        return frames.first().cloned().unwrap_or_default();
    }
    let max_f = frames.len() - 1;
    let f = phase.clamp(0.0, 1.0) * max_f as f32;
    let low = (f.floor() as usize).min(max_f);
    let high = (low + 1).min(max_f);
    let frac = (f - low as f32).clamp(0.0, 1.0);
    if low == high {
        return frames[low].clone();
    }
    frames[low]
        .iter()
        .zip(&frames[high])
        .map(|(a, b)| {
            let qa = Quat::from_array(a.rotation).normalize();
            let mut qb = Quat::from_array(b.rotation).normalize();
            if qa.dot(qb) < 0.0 {
                qb = -qb;
            }
            NativeBoneTransform {
                rotation: qa.slerp(qb, frac).to_array(),
                translation: Vec3::from_array(a.translation)
                    .lerp(Vec3::from_array(b.translation), frac)
                    .to_array(),
                scale: a.scale + (b.scale - a.scale) * frac,
            }
        })
        .collect()
}

fn find_secondary(track: &NativePoseTrack, rig_id: usize) -> Option<&NativePoseTrack> {
    if track.skeleton_id == rig_id {
        return Some(track);
    }
    for child in &track.secondary {
        if let Some(found) = find_secondary(child, rig_id) {
            return Some(found);
        }
    }
    None
}

fn map_model_bones(
    model_names: &[String],
    model_parents: &[Option<usize>],
    model_bind: &[NativeBoneTransform],
    skel_names: &[String],
    skel_world: &[Mat4],
) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; model_names.len()];
    for i in 0..model_names.len() {
        if let Some(s_idx) = skel_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(&model_names[i]))
            && let Some(&sw) = skel_world.get(s_idx)
        {
            out[i] = sw;
        } else {
            let local = motion_to_mat4(model_bind[i]);
            out[i] = model_parents[i]
                .and_then(|p| out.get(p).copied())
                .map_or(local, |pm| pm * local);
        }
    }
    out
}

fn compose_skeleton(parents: &[Option<usize>], local: &[NativeBoneTransform]) -> Vec<Mat4> {
    let mut out = vec![Mat4::IDENTITY; local.len()];
    for i in 0..local.len() {
        let m = motion_to_mat4(local[i]);
        out[i] = parents[i].map_or(m, |p| out[p] * m);
    }
    out
}

fn motion_to_mat4(m: NativeBoneTransform) -> Mat4 {
    let q = Quat::from_array(m.rotation).normalize();
    let s = if m.scale.is_finite() && m.scale > 0.001 {
        m.scale
    } else {
        1.0
    };
    Mat4::from_scale_rotation_translation(Vec3::splat(s), q, Vec3::from_array(m.translation))
}

fn transform_aabb_min_max(mat: Mat4, bmin: Vec3, bmax: Vec3) -> (Vec3, Vec3) {
    let mut out_min = Vec3::splat(f32::INFINITY);
    let mut out_max = Vec3::splat(f32::NEG_INFINITY);
    for xi in 0..2 {
        for yi in 0..2 {
            for zi in 0..2 {
                let c = Vec3::new(
                    if xi == 0 { bmin.x } else { bmax.x },
                    if yi == 0 { bmin.y } else { bmax.y },
                    if zi == 0 { bmin.z } else { bmax.z },
                );
                let tc = mat.transform_point3(c);
                out_min = out_min.min(tc);
                out_max = out_max.max(tc);
            }
        }
    }
    (out_min, out_max)
}

fn ortho_rh(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let rml = right - left;
    let tmb = top - bottom;
    let fmn = far - near;
    Mat4::from_cols(
        Vec4::new(2.0 / rml, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / tmb, 0.0, 0.0),
        Vec4::new(0.0, 0.0, -1.0 / fmn, 0.0),
        Vec4::new(
            -(right + left) / rml,
            -(top + bottom) / tmb,
            -near / fmn,
            1.0,
        ),
    )
}

fn smoothstep01(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn create_1x1_rgba(device: &wgpu::Device, queue: &wgpu::Queue, px: [u8; 4]) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pov-fallback-1x1"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        tex.as_image_copy(),
        &px,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_copy_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_pov_overlay_and_viewmodel_self_shadow_on_vulkan() {
        let gpu = GpuContext::new(None).expect("headless GPU context");
        let shadow_bgl = crate::shadows_gpu::create_shadow_sample_bgl(&gpu.device);
        let actor_pipes = ActorPbrPipelines::new(&gpu, &shadow_bgl);
        let vm = ViewmodelRenderer::new(&gpu, &actor_pipes);
        assert_eq!(
            vm.shadow_map_dimensions(),
            (VIEWMODEL_SHADOW_EDGE, VIEWMODEL_SHADOW_EDGE)
        );

        let mut overlay = PovOverlayRenderer::new(&gpu, wgpu::TextureFormat::Rgba8Unorm);

        // Execute a real render pass for rifle sight + flash overlay to validate Vulkan bindings.
        let target_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pov-test-target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let target_view = target_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pov-overlay-test-encoder"),
            });
        overlay.render(
            &mut encoder,
            &gpu.device,
            &gpu.queue,
            &target_tex,
            &target_view,
            64,
            64,
            wgpu::TextureFormat::Rgba8Unorm,
            &PovOverlayState {
                weapon_item: Some(ITEM_AUG),
                zoom_level: 1,
                scope_inaccuracy: 0.2,
                movement: 0.4,
                flash_remaining: 1.5,
                flash_max_alpha: 255.0,
                flash_duration: Some(3.0),
                flash_mode: PovFlashMode::InEye,
                flash_capture_onset_tick: Some(500.0),
                ..PovOverlayState::default()
            },
        );
        gpu.queue.submit(Some(encoder.finish()));
    }

    #[test]
    fn viewmodel_left_hand_bob_sway_scope_fov_and_flash_math_match_cs2() {
        // 1. Left-hand mirror flips determinant to -1, right-hand keeps +1.
        let bob = solve_viewmodel_bob_and_sway(250.0, 0.0, false, 0.0, 90.0, -45.0, 0.15);
        assert!(bob.x.abs() > 0.05);
        assert!(bob.yaw_deg < 0.0);
        let rh = build_viewmodel_root_matrix(false, [2.0, -1.0, 0.5], CLASSIC_VIEWMODEL_PROFILE, bob);
        let lh = build_viewmodel_root_matrix(true, [2.0, -1.0, 0.5], CLASSIC_VIEWMODEL_PROFILE, bob);
        assert!(rh.determinant() > 0.99);
        assert!(lh.determinant() < -0.99);

        // 2. Scope FOV & zoom transitions match CS2 VData (AWP 40 / 10, SSG08 40 / 15, AUG 45).
        assert_eq!(pov_zoom_fov(ITEM_AWP, 0, None), 90.0);
        assert_eq!(pov_zoom_fov(ITEM_AWP, 1, None), 40.0);
        assert_eq!(pov_zoom_fov(ITEM_AWP, 2, None), 10.0);
        assert_eq!(pov_zoom_fov(ITEM_SSG08, 2, None), 15.0);
        assert_eq!(pov_zoom_fov(ITEM_AUG, 1, None), 45.0);
        assert!(should_hide_viewmodel_for_zoom(Some(ITEM_AWP), 1));
        assert!(!should_hide_viewmodel_for_zoom(Some(ITEM_AUG), 1));

        let mid_zoom = pov_zoom_fov(
            ITEM_AWP,
            1,
            Some(PovZoomTransition {
                item_def: ITEM_AWP,
                from_level: 0,
                to_level: 1,
                elapsed_sec: 0.025,
            }),
        );
        assert!((mid_zoom - 65.0).abs() < 0.1, "mid_zoom={mid_zoom}");

        // 3. Flashbang observer vs in-eye alpha curves.
        let in_eye = pov_flash_alphas(&PovOverlayState {
            flash_remaining: 2.8,
            flash_max_alpha: 255.0,
            flash_duration: Some(3.0),
            flash_mode: PovFlashMode::InEye,
            ..PovOverlayState::default()
        });
        let observer = pov_flash_alphas(&PovOverlayState {
            flash_remaining: 2.8,
            flash_max_alpha: 255.0,
            flash_duration: Some(3.0),
            flash_mode: PovFlashMode::Observer,
            ..PovOverlayState::default()
        });
        assert!(in_eye.0 > 0.95, "in_eye full blind={in_eye:?}");
        assert!(observer.0 > 0.05 && observer.0 < 0.15, "observer={observer:?}");
    }
}
