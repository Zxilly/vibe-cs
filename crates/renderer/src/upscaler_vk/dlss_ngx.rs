//! Official NVIDIA DLSS 4 (NGX SDK v310.9.16) Vulkan backend: SDK init + DLSS-SR capability probe.
//! `CreateFeature1` / `EvaluateFeature` dispatch is not wired yet; `UpscalerMethod::Dlss` falls back
//! to the official FSR 3.1 temporal path until it is.

use std::sync::OnceLock;

use crate::gpu::GpuContext;

/// Outcome of probing NGX DLSS Super Resolution on the live Vulkan device.
#[derive(Debug, Clone, Default)]
pub struct DlssProbe {
    /// `SuperSampling.Available != 0`.
    pub super_sampling_available: bool,
    /// `SuperSampling.NeedsUpdatedDriver != 0`.
    pub needs_updated_driver: bool,
    /// `SuperSampling.FeatureInitResult` (`-1` when unavailable).
    pub feature_init_result: i32,
    /// Failure reason (NGX result code) when init / capability query failed.
    pub error: Option<String>,
}

static AVAILABLE: OnceLock<bool> = OnceLock::new();

/// True once [`probe`] found DLSS-SR available on this machine.
#[must_use]
pub fn dlss_available() -> bool {
    AVAILABLE.get().copied().unwrap_or(false)
}

/// Initializes NGX on `gpu`'s Vulkan device, queries DLSS-SR capability, then shuts NGX down.
#[must_use]
pub fn probe(gpu: &GpuContext) -> DlssProbe {
    #[cfg(all(windows, has_dlss_sdk))]
    let p = imp::probe(gpu).unwrap_or_else(|e| DlssProbe {
        error: Some(e),
        feature_init_result: -1,
        ..DlssProbe::default()
    });
    #[cfg(not(all(windows, has_dlss_sdk)))]
    let p = {
        let _ = gpu;
        DlssProbe {
            error: Some("DLSS SDK not built in".into()),
            feature_init_result: -1,
            ..DlssProbe::default()
        }
    };
    let _ = AVAILABLE.set(p.super_sampling_available);
    p
}

#[cfg(all(windows, has_dlss_sdk))]
mod imp {
    use std::{
        ffi::{CStr, c_void},
        ptr,
    };

    use super::DlssProbe;
    use crate::{
        gpu::GpuContext,
        upscaler_vk::ngx_abi::{
            CommonInfoStorage, ENGINE_VERSION, NGX_ENGINE_TYPE_CUSTOM, NGX_VERSION_API,
            NVSDK_NGX_Parameter_GetI, NVSDK_NGX_VULKAN_DestroyParameters,
            NVSDK_NGX_VULKAN_GetCapabilityParameters, NVSDK_NGX_VULKAN_Init_with_ProjectID,
            NVSDK_NGX_VULKAN_Shutdown1, PROJECT_ID, diag, module_loaded, succeeded,
        },
    };

    pub(super) fn probe(gpu: &GpuContext) -> Result<DlssProbe, String> {
        let (Some(inst), Some(pd), Some(dev), Some(gipa), Some(gdpa)) = (
            gpu.vk_instance(),
            gpu.vk_physical_device(),
            gpu.vk_device(),
            gpu.vk_get_instance_proc_addr(),
            gpu.vk_get_device_proc_addr(),
        ) else {
            return Err("not running on the Vulkan backend".into());
        };
        let storage = CommonInfoStorage::new();
        let common = storage.common();
        // SAFETY: live Vulkan handles owned by `gpu`; strings / feature info outlive the call.
        let r = unsafe {
            NVSDK_NGX_VULKAN_Init_with_ProjectID(
                PROJECT_ID.as_ptr(),
                NGX_ENGINE_TYPE_CUSTOM,
                ENGINE_VERSION.as_ptr(),
                storage.data.as_ptr(),
                inst,
                pd,
                dev,
                Some(gipa),
                Some(gdpa),
                &raw const common,
                NGX_VERSION_API,
            )
        };
        diag(&format!(
            "NVSDK_NGX_VULKAN_Init_with_ProjectID -> {r:#x} (_nvngx.dll loaded: {})",
            module_loaded("_nvngx.dll")
        ));
        if !succeeded(r) {
            return Err(format!(
                "NVSDK_NGX_VULKAN_Init_with_ProjectID failed: {r:#x}"
            ));
        }
        let mut out = DlssProbe {
            feature_init_result: -1,
            ..DlssProbe::default()
        };
        let mut params: *mut c_void = ptr::null_mut();
        // SAFETY: NGX is initialized; valid out-pointer.
        let r = unsafe { NVSDK_NGX_VULKAN_GetCapabilityParameters(&raw mut params) };
        if succeeded(r) && !params.is_null() {
            let get = |name: &CStr| {
                let mut v = -1i32;
                // SAFETY: `params` is a live NGX parameter block; `name` is NUL-terminated.
                let ok = unsafe { NVSDK_NGX_Parameter_GetI(params, name.as_ptr(), &raw mut v) };
                if succeeded(ok) { v } else { -1 }
            };
            out.super_sampling_available = get(c"SuperSampling.Available") > 0;
            out.needs_updated_driver = get(c"SuperSampling.NeedsUpdatedDriver") > 0;
            out.feature_init_result = get(c"SuperSampling.FeatureInitResult");
            // SAFETY: parameters were allocated by `GetCapabilityParameters`.
            unsafe { NVSDK_NGX_VULKAN_DestroyParameters(params) };
        } else {
            out.error = Some(format!(
                "NVSDK_NGX_VULKAN_GetCapabilityParameters failed: {r:#x}"
            ));
        }
        // SAFETY: matching shutdown for the successful init above.
        unsafe { NVSDK_NGX_VULKAN_Shutdown1(dev) };
        diag(&format!("NGX DLSS-SR capability: {out:?}"));
        Ok(out)
    }
}
