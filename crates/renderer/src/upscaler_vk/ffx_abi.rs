//! `#[repr(C)]` mirror of the AMD FidelityFX API (SDK v2.4.0) headers in `.deps/fsr3/include`:
//! `ffx_api.h`, `ffx_api_types.h`, `ffx_upscale.h` and `vk/ffx_api_vk.h` (x86_64 layouts).

use std::ffi::{c_char, c_void};

pub type FfxContext = *mut c_void;
pub type FfxReturnCode = u32;
pub type FfxStructType = u64;
pub type FfxApiMessage = Option<unsafe extern "C" fn(msg_type: u32, message: *const u16)>;

pub type PfnFfxCreateContext = unsafe extern "C" fn(
    context: *mut FfxContext,
    desc: *mut FfxApiHeader,
    mem_cb: *const c_void,
) -> FfxReturnCode;
pub type PfnFfxDestroyContext =
    unsafe extern "C" fn(context: *mut FfxContext, mem_cb: *const c_void) -> FfxReturnCode;
pub type PfnFfxQuery =
    unsafe extern "C" fn(context: *mut FfxContext, desc: *mut FfxApiHeader) -> FfxReturnCode;
pub type PfnFfxDispatch =
    unsafe extern "C" fn(context: *mut FfxContext, desc: *const FfxApiHeader) -> FfxReturnCode;

pub const FFX_API_RETURN_OK: FfxReturnCode = 0;

pub const FFX_API_EFFECT_MASK: u64 = 0x00ff_0000;
pub const FFX_API_BACKEND_MASK: u64 = 0xff00_0000;
pub const FFX_API_EFFECT_ID_UPSCALE: u64 = 0x0001_0000;
pub const FFX_API_BACKEND_ID_VK: u64 = 0x0100_0000;

const fn effect_sub_id(effect: u64, sub: u64) -> u64 {
    (effect & FFX_API_EFFECT_MASK) | (sub & !FFX_API_EFFECT_MASK)
}
const fn backend_sub_id(backend: u64, sub: u64) -> u64 {
    (backend & FFX_API_BACKEND_MASK) | (sub & !FFX_API_BACKEND_MASK)
}

pub const FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION: u64 = 6;
pub const FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK: u64 =
    backend_sub_id(FFX_API_BACKEND_ID_VK, 0x03);
pub const FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE: u64 =
    effect_sub_id(FFX_API_EFFECT_ID_UPSCALE, 0x00);
pub const FFX_API_DISPATCH_DESC_TYPE_UPSCALE: u64 = effect_sub_id(FFX_API_EFFECT_ID_UPSCALE, 0x01);
pub const FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTERPHASECOUNT: u64 =
    effect_sub_id(FFX_API_EFFECT_ID_UPSCALE, 0x04);
pub const FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTEROFFSET: u64 =
    effect_sub_id(FFX_API_EFFECT_ID_UPSCALE, 0x05);
pub const FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION: u64 =
    effect_sub_id(FFX_API_EFFECT_ID_UPSCALE, 0x0b);

/// `FFX_UPSCALER_VERSION` of the shipped `ffx_upscale.h` (4.1.2).
pub const FFX_UPSCALER_VERSION: u32 = (4 << 22) | (1 << 12) | 2;

pub const FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE: u32 = 1 << 0;
pub const FFX_UPSCALE_ENABLE_DEPTH_INVERTED: u32 = 1 << 3;
pub const FFX_UPSCALE_ENABLE_DEPTH_INFINITE: u32 = 1 << 4;
pub const FFX_UPSCALE_ENABLE_AUTO_EXPOSURE: u32 = 1 << 5;

pub const FFX_API_RESOURCE_TYPE_TEXTURE2D: u32 = 2;
pub const FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT: u32 = 4;
pub const FFX_API_SURFACE_FORMAT_R16G16_FLOAT: u32 = 18;
pub const FFX_API_SURFACE_FORMAT_R8_UNORM: u32 = 25;
pub const FFX_API_SURFACE_FORMAT_R32_FLOAT: u32 = 28;
pub const FFX_API_RESOURCE_FLAGS_NONE: u32 = 0;
pub const FFX_API_RESOURCE_USAGE_READ_ONLY: u32 = 0;
pub const FFX_API_RESOURCE_USAGE_UAV: u32 = 1 << 1;
pub const FFX_API_RESOURCE_USAGE_DEPTHTARGET: u32 = 1 << 2;
pub const FFX_API_RESOURCE_STATE_UNORDERED_ACCESS: u32 = 1 << 1;
pub const FFX_API_RESOURCE_STATE_COMPUTE_READ: u32 = 1 << 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FfxApiHeader {
    pub type_: FfxStructType,
    pub p_next: *mut FfxApiHeader,
}

impl FfxApiHeader {
    #[must_use]
    pub const fn new(type_: FfxStructType) -> Self {
        Self {
            type_,
            p_next: std::ptr::null_mut(),
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FfxApiDimensions2D {
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FfxApiFloatCoords2D {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FfxApiResourceDescription {
    pub type_: u32,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mip_count: u32,
    pub flags: u32,
    pub usage: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FfxApiResource {
    pub resource: *mut c_void,
    pub description: FfxApiResourceDescription,
    pub state: u32,
}

impl FfxApiResource {
    /// Null resource (optional dispatch inputs).
    #[must_use]
    pub fn null() -> Self {
        Self {
            resource: std::ptr::null_mut(),
            description: FfxApiResourceDescription::default(),
            state: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VkDeviceContext {
    pub vk_device: *mut c_void,
    pub vk_physical_device: *mut c_void,
    pub vk_device_proc_addr: *const c_void,
}

#[repr(C)]
#[derive(Debug)]
pub struct FfxCreateBackendVkDesc {
    pub header: FfxApiHeader,
    pub device_context: VkDeviceContext,
}

#[repr(C)]
#[derive(Debug)]
pub struct FfxCreateContextDescUpscale {
    pub header: FfxApiHeader,
    pub flags: u32,
    pub max_render_size: FfxApiDimensions2D,
    pub max_upscale_size: FfxApiDimensions2D,
    pub fp_message: FfxApiMessage,
}

#[repr(C)]
#[derive(Debug)]
pub struct FfxCreateContextDescUpscaleVersion {
    pub header: FfxApiHeader,
    pub version: u32,
}

#[repr(C)]
#[derive(Debug)]
pub struct FfxDispatchDescUpscale {
    pub header: FfxApiHeader,
    pub command_list: *mut c_void,
    pub color: FfxApiResource,
    pub depth: FfxApiResource,
    pub motion_vectors: FfxApiResource,
    pub exposure: FfxApiResource,
    pub reactive: FfxApiResource,
    pub transparency_and_composition: FfxApiResource,
    pub output: FfxApiResource,
    pub jitter_offset: FfxApiFloatCoords2D,
    pub motion_vector_scale: FfxApiFloatCoords2D,
    pub render_size: FfxApiDimensions2D,
    pub upscale_size: FfxApiDimensions2D,
    pub enable_sharpening: bool,
    pub sharpness: f32,
    pub frame_time_delta: f32,
    pub pre_exposure: f32,
    pub reset: bool,
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov_angle_vertical: f32,
    pub view_space_to_meters_factor: f32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Debug)]
pub struct FfxQueryGetProviderVersion {
    pub header: FfxApiHeader,
    pub version_id: u64,
    pub version_name: *const c_char,
}

#[repr(C)]
#[derive(Debug)]
pub struct FfxQueryDescUpscaleGetJitterPhaseCount {
    pub header: FfxApiHeader,
    pub render_width: u32,
    pub display_width: u32,
    pub p_out_phase_count: *mut i32,
}

#[repr(C)]
#[derive(Debug)]
pub struct FfxQueryDescUpscaleGetJitterOffset {
    pub header: FfxApiHeader,
    pub index: i32,
    pub phase_count: i32,
    pub p_out_x: *mut f32,
    pub p_out_y: *mut f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn ffx_abi_layouts_match_x64_headers() {
        assert_eq!(size_of::<FfxApiHeader>(), 16);
        assert_eq!(size_of::<FfxApiResourceDescription>(), 32);
        assert_eq!(size_of::<FfxApiResource>(), 48);
        assert_eq!(offset_of!(FfxApiResource, state), 40);
        assert_eq!(size_of::<VkDeviceContext>(), 24);
        assert_eq!(size_of::<FfxCreateBackendVkDesc>(), 40);
        assert_eq!(size_of::<FfxCreateContextDescUpscale>(), 48);
        assert_eq!(offset_of!(FfxCreateContextDescUpscale, max_render_size), 20);
        assert_eq!(offset_of!(FfxCreateContextDescUpscale, fp_message), 40);
        assert_eq!(size_of::<FfxCreateContextDescUpscaleVersion>(), 24);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, color), 24);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, output), 24 + 6 * 48);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, jitter_offset), 360);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, enable_sharpening), 392);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, sharpness), 396);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, reset), 408);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, camera_near), 412);
        assert_eq!(offset_of!(FfxDispatchDescUpscale, flags), 428);
        assert_eq!(size_of::<FfxDispatchDescUpscale>(), 432);
        assert_eq!(size_of::<FfxQueryGetProviderVersion>(), 32);
        assert_eq!(size_of::<FfxQueryDescUpscaleGetJitterPhaseCount>(), 32);
        assert_eq!(size_of::<FfxQueryDescUpscaleGetJitterOffset>(), 40);
    }

    #[test]
    fn ffx_struct_type_ids_match_header_macros() {
        assert_eq!(
            FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION,
            0x0001_000b
        );
        assert_eq!(FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK, 0x0100_0003);
    }
}
