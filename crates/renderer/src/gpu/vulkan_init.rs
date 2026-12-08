//! Raw Vulkan interop for the official upscaler SDKs: `wgpu-hal` instance/device creation with
//! NVIDIA NGX (DLSS) + AMD FidelityFX (FSR 3.1) extension injection, raw handle accessors, and
//! the persisted driver pipeline cache. All `unsafe` in the GPU bootstrap lives in this file.
#![allow(unsafe_code)]

use std::{fs, path::Path};

/// Outcome of the Vulkan interop device bootstrap (all defaults on the portable path).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct VulkanInteropInfo {
    pub(super) active: bool,
    pub(super) queue_family_index: u32,
    pub(super) ngx_extensions: bool,
}

pub(super) fn load_pipeline_cache(device: &wgpu::Device, path: Option<&Path>) -> wgpu::PipelineCache {
    let initial = path.and_then(|p| fs::read(p).ok());
    if let Some(bytes) = &initial {
        tracing::info!(bytes = bytes.len(), "loaded persisted wgpu pipeline cache");
    }
    // SAFETY: `wgpu::Device::create_pipeline_cache` validates driver header/UUID and safely
    // falls back to an empty cache when `fallback: true` if driver version changed.
    unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("vibe-cs-pipeline-cache"),
            data: initial.as_deref(),
            fallback: true,
        })
    }
}

#[cfg(windows)]
pub(super) use interop::try_create;

#[cfg(windows)]
mod interop {
    use std::{cell::Cell, ffi::CStr, path::Path, rc::Rc, sync::Mutex};

    use ash::vk;
    use wgpu_hal::{api::Vulkan, vulkan as hv};

    use super::{super::GpuContext, VulkanInteropInfo};

    /// Interns extension names reported by NGX so they satisfy wgpu-hal's `&'static CStr` lists.
    pub(super) fn intern(name: &CStr) -> &'static CStr {
        static POOL: Mutex<Vec<&'static CStr>> = Mutex::new(Vec::new());
        let mut pool = POOL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = pool.iter().find(|e| **e == name) {
            return existing;
        }
        let leaked: &'static CStr = Box::leak(name.to_owned().into_boxed_c_str());
        pool.push(leaked);
        leaked
    }

    /// Creates the Vulkan `wgpu` context through `wgpu-hal` callbacks. Returns `None` on any
    /// failure so the caller can fall back to the portable `wgpu::Instance::new` path.
    pub(in super::super) fn try_create(cache_dir: Option<&Path>) -> Option<GpuContext> {
        let ngx_instance = super::ngx::instance_extensions();
        let inst_exts = ngx_instance.clone().unwrap_or_default();
        let inst_ok = Rc::new(Cell::new(true));
        let inst_ok_cb = Rc::clone(&inst_ok);
        let instance_cb: Box<hv::CreateInstanceCallback<'_>> =
            Box::new(move |args: hv::CreateInstanceCallbackArgs<'_, '_, '_>| {
                // SAFETY: `entry` is the live Vulkan loader owned by wgpu-hal for this call.
                let supported =
                    unsafe { args.entry.enumerate_instance_extension_properties(None) }.unwrap_or_default();
                for ext in inst_exts {
                    let ok = supported.iter().any(|p| p.extension_name_as_c_str() == Ok(ext));
                    if !ok {
                        inst_ok_cb.set(false);
                    } else if !args.extensions.contains(&ext) {
                        args.extensions.push(ext);
                    }
                }
            });
        let desc = wgpu_hal::InstanceDescriptor {
            name: "vibe-cs-native-renderer",
            flags: wgpu::InstanceFlags::from_build_config().with_env(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            backend_options: wgpu::BackendOptions::default(),
            telemetry: None,
            display: None,
        };
        // SAFETY: the descriptor is valid and the callback only appends supported extensions.
        let hal_instance = match unsafe { hv::Instance::init_with_callback(&desc, Some(instance_cb)) } {
            Ok(i) => i,
            Err(e) => {
                tracing::warn!(error = %e, "Vulkan interop instance unavailable; using portable wgpu");
                return None;
            }
        };
        // SAFETY: `hal_instance` was created by wgpu-hal's Vulkan backend above.
        let instance = unsafe { wgpu::Instance::from_hal::<Vulkan>(hal_instance) };
        let adapter = super::super::pick_best_adapter(&instance).ok()?;
        if adapter.get_info().backend != wgpu::Backend::Vulkan {
            return None;
        }
        let mut features = super::super::base_features(&adapter);
        // SHADER_F16 makes wgpu-hal enable VK_KHR_shader_float16_int8 (shaderFloat16 + shaderInt8)
        // and VK_KHR_16bit_storage (storageBuffer16BitAccess) used by FidelityFX FSR 3.1 shaders.
        features |= adapter.features() & wgpu::Features::SHADER_F16;
        let limits = super::super::device_limits(&adapter);

        let (open, ngx_ok) = {
            // SAFETY: the adapter belongs to the Vulkan instance created above.
            let hal_adapter = unsafe { adapter.as_hal::<Vulkan>() }?;
            let raw_instance = hal_adapter.shared_instance().raw_instance().handle();
            let physical = hal_adapter.raw_physical_device();
            let caps = hal_adapter.physical_device_capabilities();
            let ngx_device = ngx_instance
                .as_ref()
                .and_then(|_| super::ngx::device_extensions(raw_instance, physical));
            let mut ngx_ok = ngx_device.is_some() && inst_ok.get();
            let mut wanted: Vec<&'static CStr> =
                vec![ash::khr::get_memory_requirements2::NAME, ash::khr::dedicated_allocation::NAME];
            for ext in ngx_device.unwrap_or_default() {
                if caps.supports_extension(ext) {
                    wanted.push(ext);
                } else {
                    ngx_ok = false;
                }
            }
            wanted.retain(|ext| caps.supports_extension(ext));
            let device_cb: Box<hv::CreateDeviceCallback<'_>> =
                Box::new(move |args: hv::CreateDeviceCallbackArgs<'_, '_, '_>| {
                    for ext in wanted {
                        if !args.extensions.contains(&ext) {
                            args.extensions.push(ext);
                        }
                    }
                });
            // SAFETY: features/limits are a subset of what the adapter reports; the callback only
            // appends extensions the physical device supports.
            let open = unsafe {
                hal_adapter.open_with_callback(
                    features,
                    &limits,
                    &wgpu::MemoryHints::Performance,
                    Some(device_cb),
                )
            };
            match open {
                Ok(o) => (o, ngx_ok),
                Err(e) => {
                    tracing::warn!(error = %e, "Vulkan interop device open failed; using portable wgpu");
                    return None;
                }
            }
        };
        let desc = super::super::device_descriptor(features, limits);
        // SAFETY: `open` came from this adapter's hal object with the same features/limits.
        let (device, queue) = unsafe { adapter.create_device_from_hal(open, &desc) }.ok()?;
        // SAFETY: the device was created on the Vulkan backend.
        let queue_family_index =
            unsafe { device.as_hal::<Vulkan>() }.map_or(0, |d| d.queue_family_index());
        let interop = VulkanInteropInfo { active: true, queue_family_index, ngx_extensions: ngx_ok };
        Some(GpuContext::assemble(instance, adapter, device, queue, cache_dir, interop))
    }

    impl GpuContext {
        /// Raw `VkInstance` (Vulkan backend only).
        pub fn vk_instance(&self) -> Option<vk::Instance> {
            // SAFETY: read-only handle query on the live instance.
            unsafe { self.instance.as_hal::<Vulkan>() }.map(|i| i.shared_instance().raw_instance().handle())
        }

        /// Raw `VkPhysicalDevice` of the active device (Vulkan backend only).
        pub fn vk_physical_device(&self) -> Option<vk::PhysicalDevice> {
            // SAFETY: read-only handle query on the live device.
            unsafe { self.device.as_hal::<Vulkan>() }.map(|d| d.raw_physical_device())
        }

        /// Raw `VkDevice` (Vulkan backend only).
        pub fn vk_device(&self) -> Option<vk::Device> {
            // SAFETY: read-only handle query on the live device.
            unsafe { self.device.as_hal::<Vulkan>() }.map(|d| d.raw_device().handle())
        }

        /// Raw `VkQueue` used by the `wgpu` queue (Vulkan backend only).
        pub fn vk_queue(&self) -> Option<vk::Queue> {
            // SAFETY: read-only handle query on the live device.
            unsafe { self.device.as_hal::<Vulkan>() }.map(|d| d.raw_queue())
        }

        /// Loader `vkGetInstanceProcAddr` (Vulkan backend only).
        pub fn vk_get_instance_proc_addr(&self) -> Option<vk::PFN_vkGetInstanceProcAddr> {
            // SAFETY: read-only function-pointer query on the live instance.
            unsafe { self.instance.as_hal::<Vulkan>() }
                .map(|i| i.shared_instance().entry().static_fn().get_instance_proc_addr)
        }

        /// Instance-level `vkGetDeviceProcAddr` (Vulkan backend only).
        pub fn vk_get_device_proc_addr(&self) -> Option<vk::PFN_vkGetDeviceProcAddr> {
            // SAFETY: read-only function-pointer query on the live instance.
            unsafe { self.instance.as_hal::<Vulkan>() }
                .map(|i| i.shared_instance().raw_instance().fp_v1_0().get_device_proc_addr)
        }

        /// Names of every enabled Vulkan device extension (empty when not on Vulkan).
        pub fn vk_enabled_device_extensions(&self) -> Vec<String> {
            // SAFETY: read-only query on the live device.
            unsafe { self.device.as_hal::<Vulkan>() }.map_or_else(Vec::new, |d| {
                d.enabled_device_extensions().iter().map(|e| e.to_string_lossy().into_owned()).collect()
            })
        }
    }
}

/// Stub used when the DLSS SDK is not present: NGX extensions are never requested.
#[cfg(all(windows, not(has_dlss_sdk)))]
mod ngx {
    use std::ffi::CStr;

    pub(super) fn instance_extensions() -> Option<Vec<&'static CStr>> {
        None
    }

    pub(super) fn device_extensions(
        _instance: ash::vk::Instance,
        _physical_device: ash::vk::PhysicalDevice,
    ) -> Option<Vec<&'static CStr>> {
        None
    }
}

/// NVIDIA NGX Vulkan extension-requirement queries (`nvsdk_ngx_vk.h`), linked statically from
/// `nvsdk_ngx_d.lib` when `build.rs` finds the SDK.
#[cfg(all(windows, has_dlss_sdk))]
mod ngx {
    use std::{
        ffi::{CStr, c_char, c_void},
        ptr,
    };

    use ash::vk;

    const NGX_VERSION_API: i32 = 0x15;
    const NGX_FEATURE_SUPER_SAMPLING: i32 = 1;
    const NGX_IDENTIFIER_PROJECT_ID: i32 = 1;
    const NGX_ENGINE_TYPE_CUSTOM: i32 = 0;
    const DATA_PATH: [u16; 2] = [b'.' as u16, 0];

    #[repr(C)]
    struct PathListInfo {
        path: *const *const u16,
        length: u32,
    }
    #[repr(C)]
    struct LoggingInfo {
        callback: Option<unsafe extern "C" fn(*const c_char, i32, i32)>,
        minimum_level: i32,
        disable_other_sinks: bool,
    }
    #[repr(C)]
    struct FeatureCommonInfo {
        path_list: PathListInfo,
        internal: *mut c_void,
        logging: LoggingInfo,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ProjectIdDescription {
        project_id: *const c_char,
        engine_type: i32,
        engine_version: *const c_char,
    }
    #[repr(C)]
    union IdentifierValue {
        project: ProjectIdDescription,
        application_id: u64,
    }
    #[repr(C)]
    struct ApplicationIdentifier {
        identifier_type: i32,
        v: IdentifierValue,
    }
    #[repr(C)]
    struct FeatureDiscoveryInfo {
        sdk_version: i32,
        feature_id: i32,
        identifier: ApplicationIdentifier,
        application_data_path: *const u16,
        feature_info: *const FeatureCommonInfo,
    }

    #[allow(non_snake_case)]
    unsafe extern "C" {
        fn NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements(
            info: *const FeatureDiscoveryInfo,
            out_count: *mut u32,
            out_props: *mut *mut vk::ExtensionProperties,
        ) -> u32;
        fn NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements(
            instance: vk::Instance,
            physical_device: vk::PhysicalDevice,
            info: *const FeatureDiscoveryInfo,
            out_count: *mut u32,
            out_props: *mut *mut vk::ExtensionProperties,
        ) -> u32;
    }

    /// `NVSDK_NGX_SUCCEED`: anything outside the `0xBAD00000` failure range.
    fn succeeded(result: u32) -> bool {
        (result & 0xFFF0_0000) != 0xBAD0_0000
    }

    fn with_discovery_info<R>(f: impl FnOnce(&FeatureDiscoveryInfo) -> R) -> R {
        // Search the SDK's `bin/` (where `nvngx_dlss.dll` lives) after the exe folder.
        let dll_dir: Vec<u16> = option_env!("VIBE_CS_DLSS_BIN")
            .unwrap_or(".")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let paths = [dll_dir.as_ptr()];
        let common = FeatureCommonInfo {
            path_list: PathListInfo { path: paths.as_ptr(), length: 1 },
            internal: ptr::null_mut(),
            logging: LoggingInfo { callback: None, minimum_level: 0, disable_other_sinks: false },
        };
        let info = FeatureDiscoveryInfo {
            sdk_version: NGX_VERSION_API,
            feature_id: NGX_FEATURE_SUPER_SAMPLING,
            identifier: ApplicationIdentifier {
                identifier_type: NGX_IDENTIFIER_PROJECT_ID,
                v: IdentifierValue {
                    project: ProjectIdDescription {
                        project_id: c"5c2b8b6e-5a0f-4c39-9d3e-7a1f0c6b2d41".as_ptr(),
                        engine_type: NGX_ENGINE_TYPE_CUSTOM,
                        engine_version: c"1.0".as_ptr(),
                    },
                },
            },
            application_data_path: DATA_PATH.as_ptr(),
            feature_info: &raw const common,
        };
        f(&info)
    }

    fn collect(result: u32, count: u32, props: *mut vk::ExtensionProperties) -> Option<Vec<&'static CStr>> {
        if !succeeded(result) {
            tracing::warn!(result = format_args!("{result:#x}"), "NGX Vulkan extension query failed");
            return None;
        }
        if props.is_null() || count == 0 {
            return Some(Vec::new());
        }
        // SAFETY: NGX returns `count` valid, NGX-owned `VkExtensionProperties` entries.
        let slice = unsafe { std::slice::from_raw_parts(props, count as usize) };
        Some(
            slice
                .iter()
                .filter_map(|p| p.extension_name_as_c_str().ok())
                .map(super::interop::intern)
                .collect(),
        )
    }

    /// NGX DLSS-SR instance extensions (`None` when the query fails).
    pub(super) fn instance_extensions() -> Option<Vec<&'static CStr>> {
        with_discovery_info(|info| {
            let mut count = 0u32;
            let mut props: *mut vk::ExtensionProperties = ptr::null_mut();
            // SAFETY: valid discovery info and out-pointers per `nvsdk_ngx_vk.h`.
            let r = unsafe {
                NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements(info, &raw mut count, &raw mut props)
            };
            collect(r, count, props)
        })
    }

    /// NGX DLSS-SR device extensions for `physical_device` (`None` when the query fails).
    pub(super) fn device_extensions(
        instance: vk::Instance,
        physical_device: vk::PhysicalDevice,
    ) -> Option<Vec<&'static CStr>> {
        with_discovery_info(|info| {
            let mut count = 0u32;
            let mut props: *mut vk::ExtensionProperties = ptr::null_mut();
            // SAFETY: live instance/physical-device handles and valid out-pointers.
            let r = unsafe {
                NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements(
                    instance,
                    physical_device,
                    info,
                    &raw mut count,
                    &raw mut props,
                )
            };
            collect(r, count, props)
        })
    }
}
