//! Official AMD FSR upscaler context (FFX API `UPSCALE` effect) driven from a `wgpu` Vulkan device.

use std::ffi::{CStr, c_void};

use ash::vk;
use glam::Mat4;
use wgpu_hal::api::Vulkan;

use super::{ffx_abi as ffx, loader};

unsafe extern "C" fn ffx_message(msg_type: u32, message: *const u16) {
    if message.is_null() {
        return;
    }
    let mut len = 0usize;
    // SAFETY: FFX passes a NUL-terminated wide string valid for the duration of the callback.
    let text = unsafe {
        while *message.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(message, len))
    };
    if msg_type == 0 {
        tracing::error!(target: "ffx", "{text}");
    } else {
        tracing::warn!(target: "ffx", "{text}");
    }
}

/// Near / far plane distances and whether depth is reversed (`near -> 1`), derived from a
/// right-handed `[0, 1]`-clip projection matrix. `far` is `f32::INFINITY` for infinite projections.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthRange {
    pub near: f32,
    pub far: f32,
    pub inverted: bool,
}

#[must_use]
pub fn depth_range_from_projection(proj: &Mat4) -> DepthRange {
    // ndc_z(d) = -A + B / d for a view-space distance d > 0.
    let (a, b) = (proj.z_axis.z, proj.w_axis.z);
    let d_at = |ndc: f32| {
        if (ndc + a).abs() < 1e-12 {
            f32::INFINITY
        } else {
            b / (ndc + a)
        }
    };
    let (d0, d1) = (d_at(0.0), d_at(1.0));
    if d0.abs() <= d1.abs() {
        DepthRange {
            near: d0.abs(),
            far: d1.abs(),
            inverted: false,
        }
    } else {
        DepthRange {
            near: d1.abs(),
            far: d0.abs(),
            inverted: true,
        }
    }
}

/// Per-frame resources and camera parameters for [`FfxUpscaler::dispatch`].
#[derive(Debug)]
pub struct FfxDispatchInputs<'a> {
    pub color: &'a wgpu::Texture,
    pub depth: &'a wgpu::Texture,
    pub motion: &'a wgpu::Texture,
    pub reactive: &'a wgpu::Texture,
    pub output: &'a wgpu::Texture,
    /// Jitter in render pixels (`+x` right, `+y` down), identical to `jitter_projection`'s input.
    pub jitter_px: [f32; 2],
    /// Scale from the motion texture's units to render pixels (UV motion => `(render_w, render_h)`).
    pub motion_vector_scale: [f32; 2],
    pub render_size: (u32, u32),
    pub sharpness: f32,
    pub frame_time_ms: f32,
    pub reset: bool,
    pub camera_near: f32,
    pub camera_far: f32,
    pub fov_y_rad: f32,
}

/// Live `ffxContext` for the official upscaler.
pub struct FfxUpscaler {
    pub(super) ctx: ffx::FfxContext,
    pub(super) lib: &'static loader::FfxLibrary,
    pub(super) device: wgpu::Device,
    pub max_render: (u32, u32),
    pub display: (u32, u32),
    pub flags: u32,
    pub provider_version: String,
}

// SAFETY: the FFX context is only touched through `&mut self` (no interior aliasing).
unsafe impl Send for FfxUpscaler {}
// SAFETY: as above; shared references never call into FFX.
unsafe impl Sync for FfxUpscaler {}

impl FfxUpscaler {
    /// Creates the upscaler context on `device` (must be a Vulkan `wgpu` device).
    pub fn new(
        device: &wgpu::Device,
        max_render: (u32, u32),
        display: (u32, u32),
        flags: u32,
    ) -> Result<Self, String> {
        let lib = loader::library().ok_or("AMD FidelityFX loader DLL not found")?;
        // SAFETY: read-only handle queries on the live device.
        let (vk_device, vk_phys, gdpa) = unsafe { device.as_hal::<Vulkan>() }
            .map(|d| {
                (
                    d.raw_device().handle(),
                    d.raw_physical_device(),
                    d.shared_instance()
                        .raw_instance()
                        .fp_v1_0()
                        .get_device_proc_addr,
                )
            })
            .ok_or("wgpu device is not Vulkan")?;
        let mut backend = ffx::FfxCreateBackendVkDesc {
            header: ffx::FfxApiHeader::new(ffx::FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK),
            device_context: ffx::VkDeviceContext {
                vk_device: vk::Handle::as_raw(vk_device) as *mut c_void,
                vk_physical_device: vk::Handle::as_raw(vk_phys) as *mut c_void,
                vk_device_proc_addr: gdpa as *const c_void,
            },
        };
        let mut version = ffx::FfxCreateContextDescUpscaleVersion {
            header: ffx::FfxApiHeader::new(ffx::FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION),
            version: ffx::FFX_UPSCALER_VERSION,
        };
        version.header.p_next = (&raw mut backend).cast();
        let mut desc = ffx::FfxCreateContextDescUpscale {
            header: ffx::FfxApiHeader::new(ffx::FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE),
            flags,
            max_render_size: ffx::FfxApiDimensions2D {
                width: max_render.0,
                height: max_render.1,
            },
            max_upscale_size: ffx::FfxApiDimensions2D {
                width: display.0,
                height: display.1,
            },
            fp_message: Some(ffx_message),
        };
        desc.header.p_next = (&raw mut version).cast();
        let mut ctx: ffx::FfxContext = std::ptr::null_mut();
        // SAFETY: the descriptor chain lives on this stack frame for the duration of the call.
        let rc =
            unsafe { (lib.create_context)(&raw mut ctx, (&raw mut desc).cast(), std::ptr::null()) };
        if rc != ffx::FFX_API_RETURN_OK || ctx.is_null() {
            return Err(format!("ffxCreateContext(UPSCALE) failed: {rc}"));
        }
        let mut me = Self {
            ctx,
            lib,
            device: device.clone(),
            max_render,
            display,
            flags,
            provider_version: String::new(),
        };
        me.provider_version = me.query_provider_version();
        super::record_provider_version(&me.provider_version);
        tracing::info!(provider = %me.provider_version, max_render = ?me.max_render, display_size = ?me.display, flags, "AMD FidelityFX upscaler context created");
        Ok(me)
    }

    fn query_provider_version(&mut self) -> String {
        let mut q = ffx::FfxQueryGetProviderVersion {
            header: ffx::FfxApiHeader::new(ffx::FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION),
            version_id: 0,
            version_name: std::ptr::null(),
        };
        // SAFETY: valid context + query struct.
        let rc = unsafe { (self.lib.query)(&raw mut self.ctx, (&raw mut q).cast()) };
        if rc != ffx::FFX_API_RETURN_OK || q.version_name.is_null() {
            return format!("unknown (rc={rc})");
        }
        // SAFETY: FFX returns a static NUL-terminated string.
        let name = unsafe { CStr::from_ptr(q.version_name) }
            .to_string_lossy()
            .into_owned();
        format!("{name} (id {:#x})", q.version_id)
    }

    /// Official jitter phase count for `render_w -> display_w`.
    pub fn jitter_phase_count(&mut self, render_w: u32, display_w: u32) -> Option<i32> {
        let mut out = 0i32;
        let mut q = ffx::FfxQueryDescUpscaleGetJitterPhaseCount {
            header: ffx::FfxApiHeader::new(
                ffx::FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTERPHASECOUNT,
            ),
            render_width: render_w,
            display_width: display_w,
            p_out_phase_count: &raw mut out,
        };
        // SAFETY: valid context + query struct with live out-pointer.
        let rc = unsafe { (self.lib.query)(&raw mut self.ctx, (&raw mut q).cast()) };
        (rc == ffx::FFX_API_RETURN_OK).then_some(out)
    }

    /// Official jitter offset (render pixels) for `index` within `phase_count`.
    pub fn jitter_offset(&mut self, index: i32, phase_count: i32) -> Option<[f32; 2]> {
        let (mut x, mut y) = (0f32, 0f32);
        let mut q = ffx::FfxQueryDescUpscaleGetJitterOffset {
            header: ffx::FfxApiHeader::new(ffx::FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTEROFFSET),
            index,
            phase_count,
            p_out_x: &raw mut x,
            p_out_y: &raw mut y,
        };
        // SAFETY: valid context + query struct with live out-pointers.
        let rc = unsafe { (self.lib.query)(&raw mut self.ctx, (&raw mut q).cast()) };
        (rc == ffx::FFX_API_RETURN_OK).then_some([x, y])
    }
}

impl Drop for FfxUpscaler {
    fn drop(&mut self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        // SAFETY: GPU idle; context created by this loader.
        unsafe { (self.lib.destroy_context)(&raw mut self.ctx, std::ptr::null()) };
    }
}

impl std::fmt::Debug for FfxUpscaler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfxUpscaler")
            .field("provider_version", &self.provider_version)
            .field("max_render", &self.max_render)
            .field("display", &self.display)
            .field("flags", &self.flags)
            .finish_non_exhaustive()
    }
}
