//! Official NVIDIA DLSS 4 (NGX SDK v310.9.16) Vulkan backend: ref-counted NGX device init,
//! capability probe, and `DlssUpscaler` feature creation with DLSS 4 Transformer presets (K/M/L).

use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

use crate::{engine::FsrMode, gpu::GpuContext};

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

/// Per-frame resources and camera parameters for [`DlssUpscaler::dispatch`].
#[derive(Debug)]
pub struct DlssDispatchInputs<'a> {
    pub color_view: &'a wgpu::TextureView,
    pub depth_view: &'a wgpu::TextureView,
    pub motion_view: &'a wgpu::TextureView,
    pub reactive_view: &'a wgpu::TextureView,
    pub output_view: &'a wgpu::TextureView,
    /// Sub-pixel jitter handed to DLSS (`InJitterOffsetX/Y`, render pixel space).
    pub jitter_px: [f32; 2],
    /// Motion vector scale converting texture units to render pixels.
    pub motion_vector_scale: [f32; 2],
    pub render_size: (u32, u32),
    pub frame_time_ms: f32,
    pub reset: bool,
}

static AVAILABLE: OnceLock<bool> = OnceLock::new();
static PROBE_CACHE: OnceLock<DlssProbe> = OnceLock::new();
static DLSS_DISPATCHES: AtomicU64 = AtomicU64::new(0);
static DLSS_RESETS: AtomicU64 = AtomicU64::new(0);
static LAST_DLSS_INFO: Mutex<Option<String>> = Mutex::new(None);

/// True once [`probe`] found DLSS-SR available on this machine.
#[must_use]
pub fn dlss_available() -> bool {
    AVAILABLE.get().copied().unwrap_or(false)
}

/// `(official DLSS dispatches, of which history resets)` since process start.
#[must_use]
pub fn dlss_dispatch_stats() -> (u64, u64) {
    (DLSS_DISPATCHES.load(Relaxed), DLSS_RESETS.load(Relaxed))
}

/// Description of the most recently created DLSS 4 context (preset + version).
#[must_use]
pub fn last_dlss_info() -> Option<String> {
    LAST_DLSS_INFO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(all(windows, has_dlss_sdk))]
pub(super) fn record_dlss_dispatch(reset: bool) {
    DLSS_DISPATCHES.fetch_add(1, Relaxed);
    if reset {
        DLSS_RESETS.fetch_add(1, Relaxed);
    }
}

#[cfg(all(windows, has_dlss_sdk))]
pub(super) fn record_dlss_info(info: String) {
    *LAST_DLSS_INFO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(info);
}

/// Probes NGX DLSS-SR capability once per process and caches the result.
#[must_use]
pub fn probe(gpu: &GpuContext) -> DlssProbe {
    if let Some(cached) = PROBE_CACHE.get() {
        return cached.clone();
    }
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
    let _ = PROBE_CACHE.set(p.clone());
    p
}

/// Live NVIDIA DLSS 4 Super Resolution context bound to a Vulkan `wgpu::Device`.
pub struct DlssUpscaler {
    #[cfg(all(windows, has_dlss_sdk))]
    pub(super) inner: imp::DlssContext,
    pub render: (u32, u32),
    pub display: (u32, u32),
    pub mode: FsrMode,
    pub flags: i32,
    pub preset_label: &'static str,
}

impl std::fmt::Debug for DlssUpscaler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DlssUpscaler")
            .field("render", &self.render)
            .field("display", &self.display)
            .field("mode", &self.mode)
            .field("preset", &self.preset_label)
            .finish_non_exhaustive()
    }
}

impl DlssUpscaler {
    /// Creates a DLSS 4 Super Resolution feature using Transformer Presets (K for DLAA/Quality/Balanced,
    /// M for Performance, L for Ultra Performance).
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        render: (u32, u32),
        display: (u32, u32),
        mode: FsrMode,
        depth_inverted: bool,
    ) -> Result<Self, String> {
        #[cfg(all(windows, has_dlss_sdk))]
        {
            let (inner, flags, preset_label) =
                imp::DlssContext::new(device, queue, render, display, mode, depth_inverted)?;
            record_dlss_info(format!("DLSS 4 (v310.9.16, {preset_label})"));
            Ok(Self {
                inner,
                render,
                display,
                mode,
                flags,
                preset_label,
            })
        }
        #[cfg(not(all(windows, has_dlss_sdk)))]
        {
            let _ = (device, queue, render, display, mode, depth_inverted);
            Err("DLSS SDK not built in".into())
        }
    }

    /// Evaluates DLSS 4 Super Resolution into `inputs.output_view`.
    pub fn dispatch(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &DlssDispatchInputs<'_>,
    ) -> Result<(), String> {
        #[cfg(all(windows, has_dlss_sdk))]
        {
            super::dlss_dispatch::dispatch(&mut self.inner, queue, encoder, inputs)
        }
        #[cfg(not(all(windows, has_dlss_sdk)))]
        {
            let _ = (queue, encoder, inputs);
            Err("DLSS SDK not built in".into())
        }
    }
}

#[cfg(all(windows, has_dlss_sdk))]
pub(super) mod imp {
    use std::{
        collections::HashMap,
        ffi::{CStr, c_void},
        ptr,
        sync::Mutex,
    };

    use ash::vk;
    use wgpu_hal::api::Vulkan;

    use super::DlssProbe;
    use crate::{
        engine::FsrMode,
        gpu::GpuContext,
        upscaler_vk::ngx_abi::{
            self as ngx, CommonInfoStorage, ENGINE_VERSION, NGX_DLSS_FLAG_AUTO_EXPOSURE,
            NGX_DLSS_FLAG_DEPTH_INVERTED, NGX_DLSS_FLAG_IS_HDR, NGX_DLSS_FLAG_MV_LOW_RES,
            NGX_DLSS_PRESET_K, NGX_DLSS_PRESET_L, NGX_DLSS_PRESET_M, NGX_ENGINE_TYPE_CUSTOM,
            NGX_FEATURE_SUPER_SAMPLING, NGX_PERF_BALANCED, NGX_PERF_DLAA, NGX_PERF_MAX_PERF,
            NGX_PERF_MAX_QUALITY, NGX_VERSION_API, NVSDK_NGX_Parameter_GetI,
            NVSDK_NGX_Parameter_SetI, NVSDK_NGX_Parameter_SetUI,
            NVSDK_NGX_VULKAN_AllocateParameters, NVSDK_NGX_VULKAN_CreateFeature1,
            NVSDK_NGX_VULKAN_DestroyParameters, NVSDK_NGX_VULKAN_GetCapabilityParameters,
            NVSDK_NGX_VULKAN_Init_with_ProjectID, NVSDK_NGX_VULKAN_ReleaseFeature,
            NVSDK_NGX_VULKAN_Shutdown1, PROJECT_ID, diag, module_loaded, succeeded,
        },
    };

    static NGX_DEVICE_REFS: Mutex<Option<HashMap<u64, usize>>> = Mutex::new(None);

    pub(super) struct NgxDeviceGuard {
        pub(super) vk_device: vk::Device,
    }

    // SAFETY: `vk::Device` handle is an opaque 64-bit Vulkan identifier; shutdown is mutex-guarded.
    unsafe impl Send for NgxDeviceGuard {}
    unsafe impl Sync for NgxDeviceGuard {}

    impl Drop for NgxDeviceGuard {
        fn drop(&mut self) {
            let mut guard = NGX_DEVICE_REFS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let map = guard.get_or_insert_with(HashMap::new);
            let key = vk::Handle::as_raw(self.vk_device);
            let shutdown = match map.get_mut(&key) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                Some(_) => {
                    map.remove(&key);
                    true
                }
                None => false,
            };
            if shutdown {
                // SAFETY: refcount reached zero for this VkDevice; matching shutdown.
                unsafe { NVSDK_NGX_VULKAN_Shutdown1(self.vk_device) };
            }
        }
    }

    pub(super) fn acquire_ngx_device(device: &wgpu::Device) -> Result<NgxDeviceGuard, String> {
        // SAFETY: read-only Vulkan handle queries on live wgpu device.
        let (inst, pd, vk_dev, gipa, gdpa) = unsafe { device.as_hal::<Vulkan>() }
            .map(|d| {
                let shared = d.shared_instance();
                (
                    shared.raw_instance().handle(),
                    d.raw_physical_device(),
                    d.raw_device().handle(),
                    shared.entry().static_fn().get_instance_proc_addr,
                    shared.raw_instance().fp_v1_0().get_device_proc_addr,
                )
            })
            .ok_or("wgpu device is not Vulkan")?;

        let mut guard = NGX_DEVICE_REFS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let map = guard.get_or_insert_with(HashMap::new);
        let key = vk::Handle::as_raw(vk_dev);
        if let Some(count) = map.get_mut(&key) {
            *count += 1;
            return Ok(NgxDeviceGuard { vk_device: vk_dev });
        }

        let storage = CommonInfoStorage::new();
        let common = storage.common();
        // SAFETY: live Vulkan handles owned by `device`; strings and common info outlive the call.
        let r = unsafe {
            NVSDK_NGX_VULKAN_Init_with_ProjectID(
                PROJECT_ID.as_ptr(),
                NGX_ENGINE_TYPE_CUSTOM,
                ENGINE_VERSION.as_ptr(),
                storage.data.as_ptr(),
                inst,
                pd,
                vk_dev,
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
        map.insert(key, 1);
        Ok(NgxDeviceGuard { vk_device: vk_dev })
    }

    pub(super) fn probe(gpu: &GpuContext) -> Result<DlssProbe, String> {
        let _dev_guard = acquire_ngx_device(&gpu.device)?;
        let mut out = DlssProbe {
            feature_init_result: -1,
            ..DlssProbe::default()
        };
        let mut params: *mut c_void = ptr::null_mut();
        // SAFETY: NGX is initialized for this device; valid out-pointer.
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
        diag(&format!("NGX DLSS-SR capability: {out:?}"));
        Ok(out)
    }

    pub(in crate::upscaler_vk) struct DlssContext {
        pub(in crate::upscaler_vk) device: wgpu::Device,
        pub(in crate::upscaler_vk) params: *mut c_void,
        pub(in crate::upscaler_vk) handle: *mut c_void,
        _ngx: NgxDeviceGuard,
    }

    // SAFETY: touched exclusively behind `&mut self` (Mutex in Fsr3State).
    unsafe impl Send for DlssContext {}
    unsafe impl Sync for DlssContext {}

    fn perf_quality_and_preset(mode: FsrMode) -> (i32, &'static str) {
        match mode {
            FsrMode::NativeAA | FsrMode::Off => (NGX_PERF_DLAA, "Preset K (DLAA Transformer)"),
            FsrMode::UltraQuality | FsrMode::Quality => {
                (NGX_PERF_MAX_QUALITY, "Preset K (Quality Transformer)")
            }
            FsrMode::Balanced => (NGX_PERF_BALANCED, "Preset K (Balanced Transformer)"),
            FsrMode::Performance => (NGX_PERF_MAX_PERF, "Preset M (Performance Transformer)"),
        }
    }

    impl DlssContext {
        pub(super) fn new(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            render: (u32, u32),
            output: (u32, u32),
            mode: FsrMode,
            depth_inverted: bool,
        ) -> Result<(Self, i32, &'static str), String> {
            let ngx_guard = acquire_ngx_device(device)?;
            let mut params: *mut c_void = ptr::null_mut();
            // SAFETY: NGX is initialized; valid out-pointer.
            let r = unsafe { NVSDK_NGX_VULKAN_AllocateParameters(&raw mut params) };
            if !succeeded(r) || params.is_null() {
                return Err(format!(
                    "NVSDK_NGX_VULKAN_AllocateParameters failed: {r:#x}"
                ));
            }

            let (perf_quality, preset_label) = perf_quality_and_preset(mode);
            let mut flags =
                NGX_DLSS_FLAG_IS_HDR | NGX_DLSS_FLAG_MV_LOW_RES | NGX_DLSS_FLAG_AUTO_EXPOSURE;
            if depth_inverted {
                flags |= NGX_DLSS_FLAG_DEPTH_INVERTED;
            }
            // SAFETY: `params` is a freshly allocated NGX parameter block; all keys are NUL-terminated.
            unsafe {
                NVSDK_NGX_Parameter_SetUI(
                    params,
                    c"DLSS.Hint.Render.Preset.DLAA".as_ptr(),
                    NGX_DLSS_PRESET_K,
                );
                NVSDK_NGX_Parameter_SetUI(
                    params,
                    c"DLSS.Hint.Render.Preset.Quality".as_ptr(),
                    NGX_DLSS_PRESET_K,
                );
                NVSDK_NGX_Parameter_SetUI(
                    params,
                    c"DLSS.Hint.Render.Preset.Balanced".as_ptr(),
                    NGX_DLSS_PRESET_K,
                );
                NVSDK_NGX_Parameter_SetUI(
                    params,
                    c"DLSS.Hint.Render.Preset.Performance".as_ptr(),
                    NGX_DLSS_PRESET_M,
                );
                NVSDK_NGX_Parameter_SetUI(
                    params,
                    c"DLSS.Hint.Render.Preset.UltraPerformance".as_ptr(),
                    NGX_DLSS_PRESET_L,
                );
                NVSDK_NGX_Parameter_SetUI(params, c"CreationNodeMask".as_ptr(), 1);
                NVSDK_NGX_Parameter_SetUI(params, c"VisibilityNodeMask".as_ptr(), 1);
                NVSDK_NGX_Parameter_SetUI(params, c"Width".as_ptr(), render.0);
                NVSDK_NGX_Parameter_SetUI(params, c"Height".as_ptr(), render.1);
                NVSDK_NGX_Parameter_SetUI(params, c"OutWidth".as_ptr(), output.0);
                NVSDK_NGX_Parameter_SetUI(params, c"OutHeight".as_ptr(), output.1);
                NVSDK_NGX_Parameter_SetI(params, c"PerfQualityValue".as_ptr(), perf_quality);
                NVSDK_NGX_Parameter_SetI(params, c"DLSS.Feature.Create.Flags".as_ptr(), flags);
                NVSDK_NGX_Parameter_SetI(params, c"DLSS.Enable.Output.Subrects".as_ptr(), 0);
            }

            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("dlss-create-feature"),
            });
            let mut handle: *mut c_void = ptr::null_mut();
            let vk_dev = ngx_guard.vk_device;
            // SAFETY: records DLSS feature initialization into the open Vulkan command buffer.
            let create_rc = unsafe {
                enc.as_hal_mut::<Vulkan, _, _>(|raw| -> Result<u32, String> {
                    let raw = raw.ok_or("encoder is not Vulkan")?;
                    Ok(NVSDK_NGX_VULKAN_CreateFeature1(
                        vk_dev,
                        raw.raw_handle(),
                        NGX_FEATURE_SUPER_SAMPLING,
                        params,
                        &raw mut handle,
                    ))
                })
            }?;
            queue.submit([enc.finish()]);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());

            if !ngx::succeeded(create_rc) || handle.is_null() {
                // SAFETY: free allocated parameters on creation failure.
                unsafe { NVSDK_NGX_VULKAN_DestroyParameters(params) };
                return Err(format!(
                    "NVSDK_NGX_VULKAN_CreateFeature1(SuperSampling) failed: {create_rc:#x}"
                ));
            }
            tracing::info!(
                render_w = render.0,
                render_h = render.1,
                out_w = output.0,
                out_h = output.1,
                preset = preset_label,
                flags,
                "NVIDIA DLSS 4 context created"
            );
            Ok((
                Self {
                    device: device.clone(),
                    params,
                    handle,
                    _ngx: ngx_guard,
                },
                flags,
                preset_label,
            ))
        }
    }

    impl Drop for DlssContext {
        fn drop(&mut self) {
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
            // SAFETY: GPU idle; release feature and destroy parameters before NgxDeviceGuard drops.
            unsafe {
                if !self.handle.is_null() {
                    let _ = NVSDK_NGX_VULKAN_ReleaseFeature(self.handle);
                    self.handle = ptr::null_mut();
                }
                if !self.params.is_null() {
                    let _ = NVSDK_NGX_VULKAN_DestroyParameters(self.params);
                    self.params = ptr::null_mut();
                }
            }
        }
    }
}
