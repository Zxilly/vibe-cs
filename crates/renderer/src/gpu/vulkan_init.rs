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

pub(super) fn load_pipeline_cache(
    device: &wgpu::Device,
    path: Option<&Path>,
) -> (wgpu::PipelineCache, usize) {
    let initial = path.and_then(|p| fs::read(p).ok());
    let initial_len = initial.as_ref().map_or(0, Vec::len);
    if initial_len > 0 {
        tracing::info!(bytes = initial_len, "loaded persisted wgpu pipeline cache");
    }
    // SAFETY: `wgpu::Device::create_pipeline_cache` validates driver header/UUID and safely
    // falls back to an empty cache when `fallback: true` if driver version changed.
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("vibe-cs-pipeline-cache"),
            data: initial.as_deref(),
            fallback: true,
        })
    };
    (cache, initial_len)
}

#[cfg(windows)]
pub(super) use interop::try_create;

#[cfg(windows)]
#[derive(Debug)]
pub(super) struct WinDisplayHandle;

#[cfg(windows)]
impl raw_window_handle::HasDisplayHandle for WinDisplayHandle {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        // SAFETY: `WindowsDisplayHandle` carries no borrowed pointers.
        Ok(unsafe {
            raw_window_handle::DisplayHandle::borrow_raw(
                raw_window_handle::RawDisplayHandle::Windows(
                    raw_window_handle::WindowsDisplayHandle::new(),
                ),
            )
        })
    }
}

#[cfg(windows)]
mod interop {
    #[cfg(has_dlss_sdk)]
    use std::sync::Mutex;
    use std::{cell::Cell, ffi::CStr, path::Path, rc::Rc};

    use ash::vk;
    use wgpu_hal::{api::Vulkan, vulkan as hv};

    use super::{super::GpuContext, VulkanInteropInfo};

    /// Interns extension names reported by NGX so they satisfy wgpu-hal's `&'static CStr` lists.
    #[cfg(has_dlss_sdk)]
    pub(super) fn intern(name: &CStr) -> &'static CStr {
        static POOL: Mutex<Vec<&'static CStr>> = Mutex::new(Vec::new());
        let mut pool = POOL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                let supported = unsafe { args.entry.enumerate_instance_extension_properties(None) }
                    .unwrap_or_default();
                for ext in inst_exts {
                    let ok = supported
                        .iter()
                        .any(|p| p.extension_name_as_c_str() == Ok(ext));
                    if !ok {
                        inst_ok_cb.set(false);
                    } else if !args.extensions.contains(&ext) {
                        args.extensions.push(ext);
                    }
                }
            });
        let display_handle = unsafe {
            raw_window_handle::DisplayHandle::borrow_raw(
                raw_window_handle::RawDisplayHandle::Windows(
                    raw_window_handle::WindowsDisplayHandle::new(),
                ),
            )
        };
        let desc = wgpu_hal::InstanceDescriptor {
            name: "vibe-cs-native-renderer",
            flags: wgpu::InstanceFlags::from_build_config().with_env(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            backend_options: wgpu::BackendOptions::default(),
            telemetry: None,
            display: Some(display_handle),
        };
        // SAFETY: the descriptor is valid and the callback only appends supported extensions.
        let hal_instance = match unsafe {
            hv::Instance::init_with_callback(&desc, Some(instance_cb))
        } {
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
            let mut wanted: Vec<&'static CStr> = vec![
                ash::khr::swapchain::NAME,
                ash::khr::get_memory_requirements2::NAME,
                ash::khr::dedicated_allocation::NAME,
            ];
            for ext in ngx_device.unwrap_or_default() {
                if caps.supports_extension(ext) {
                    wanted.push(ext);
                } else if ext != ash::ext::buffer_device_address::NAME {
                    ngx_ok = false;
                }
            }
            wanted.retain(|ext| caps.supports_extension(ext));
            let device_cb: Box<hv::CreateDeviceCallback<'_>> =
                Box::new(move |args: hv::CreateDeviceCallbackArgs<'_, '_, '_>| {
                    let khr_bda = args
                        .extensions
                        .contains(&ash::khr::buffer_device_address::NAME);
                    for ext in wanted {
                        let dup_bda = khr_bda && ext == ash::ext::buffer_device_address::NAME;
                        if !dup_bda && !args.extensions.contains(&ext) {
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
        let interop = VulkanInteropInfo {
            active: true,
            queue_family_index,
            ngx_extensions: ngx_ok,
        };
        Some(GpuContext::assemble(
            instance, adapter, device, queue, cache_dir, interop,
        ))
    }

    impl GpuContext {
        /// Raw `VkInstance` (Vulkan backend only).
        pub fn vk_instance(&self) -> Option<vk::Instance> {
            // SAFETY: read-only handle query on the live instance.
            unsafe { self.instance.as_hal::<Vulkan>() }
                .map(|i| i.shared_instance().raw_instance().handle())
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
            unsafe { self.instance.as_hal::<Vulkan>() }.map(|i| {
                i.shared_instance()
                    .entry()
                    .static_fn()
                    .get_instance_proc_addr
            })
        }

        /// Instance-level `vkGetDeviceProcAddr` (Vulkan backend only).
        pub fn vk_get_device_proc_addr(&self) -> Option<vk::PFN_vkGetDeviceProcAddr> {
            // SAFETY: read-only function-pointer query on the live instance.
            unsafe { self.instance.as_hal::<Vulkan>() }.map(|i| {
                i.shared_instance()
                    .raw_instance()
                    .fp_v1_0()
                    .get_device_proc_addr
            })
        }

        /// Names of every enabled Vulkan device extension (empty when not on Vulkan).
        pub fn vk_enabled_device_extensions(&self) -> Vec<String> {
            // SAFETY: read-only query on the live device.
            unsafe { self.device.as_hal::<Vulkan>() }.map_or_else(Vec::new, |d| {
                d.enabled_device_extensions()
                    .iter()
                    .map(|e| e.to_string_lossy().into_owned())
                    .collect()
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
/// `nvsdk_ngx_s.lib` (static CRT `/MT`, matching Tauri's `static_vcruntime`) when `build.rs` finds the SDK.
#[cfg(all(windows, has_dlss_sdk))]
mod ngx {
    use std::{
        ffi::{CStr, c_char},
        ptr,
    };

    use ash::vk;

    use crate::upscaler_vk::ngx_abi::{
        ApplicationIdentifier, CommonInfoStorage, FeatureDiscoveryInfo, IdentifierValue,
        NGX_ENGINE_TYPE_CUSTOM, NGX_FEATURE_SUPER_SAMPLING, NGX_IDENTIFIER_PROJECT_ID,
        NGX_VERSION_API, NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements,
        NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements,
        NVSDK_NGX_VULKAN_RequiredExtensions, ProjectIdDescription, diag, module_loaded, succeeded,
    };

    /// Documented NGX DLSS-SR Vulkan requirements, used when the driver-side query fails.
    const FALLBACK_INSTANCE: [&CStr; 3] = [
        c"VK_KHR_get_physical_device_properties2",
        c"VK_KHR_external_memory_capabilities",
        c"VK_KHR_external_semaphore_capabilities",
    ];
    const FALLBACK_DEVICE: [&CStr; 4] = [
        c"VK_NVX_binary_import",
        c"VK_NVX_image_view_handle",
        c"VK_KHR_push_descriptor",
        c"VK_EXT_buffer_device_address",
    ];

    /// Deprecated `NVSDK_NGX_VULKAN_RequiredExtensions` cross-check, merged with the documented list.
    fn fallback(device: bool) -> Vec<&'static CStr> {
        let (mut ic, mut dc) = (0u32, 0u32);
        let (mut ip, mut dp): (*const *const c_char, *const *const c_char) =
            (ptr::null(), ptr::null());
        // SAFETY: valid out-pointers per `nvsdk_ngx_vk.h:114`; NGX owns the returned string arrays.
        let r = unsafe {
            NVSDK_NGX_VULKAN_RequiredExtensions(&raw mut ic, &raw mut ip, &raw mut dc, &raw mut dp)
        };
        diag(&format!(
            "NVSDK_NGX_VULKAN_RequiredExtensions -> {r:#x} ({ic} instance / {dc} device)"
        ));
        let (list, n) = if device { (dp, dc) } else { (ip, ic) };
        let mut out: Vec<&'static CStr> = Vec::new();
        if succeeded(r) && !list.is_null() {
            // SAFETY: NGX returned `n` valid NUL-terminated strings.
            for &name in unsafe { std::slice::from_raw_parts(list, n as usize) } {
                if !name.is_null() {
                    out.push(super::interop::intern(unsafe { CStr::from_ptr(name) }));
                }
            }
        }
        for ext in if device {
            &FALLBACK_DEVICE[..]
        } else {
            &FALLBACK_INSTANCE[..]
        } {
            if !out.contains(ext) {
                out.push(ext);
            }
        }
        out
    }

    fn with_discovery_info<R>(f: impl FnOnce(&FeatureDiscoveryInfo) -> R) -> R {
        let storage = CommonInfoStorage::new();
        let common = storage.common();
        let info = FeatureDiscoveryInfo {
            sdk_version: NGX_VERSION_API,
            feature_id: NGX_FEATURE_SUPER_SAMPLING,
            identifier: ApplicationIdentifier {
                identifier_type: NGX_IDENTIFIER_PROJECT_ID,
                v: IdentifierValue {
                    project: ProjectIdDescription {
                        project_id: crate::upscaler_vk::ngx_abi::PROJECT_ID.as_ptr(),
                        engine_type: NGX_ENGINE_TYPE_CUSTOM,
                        engine_version: c"1.0".as_ptr(),
                    },
                },
            },
            application_data_path: storage.data.as_ptr(),
            feature_info: &raw const common,
        };
        f(&info)
    }

    fn collect(
        result: u32,
        count: u32,
        props: *mut vk::ExtensionProperties,
    ) -> Option<Vec<&'static CStr>> {
        if !succeeded(result) {
            diag(&format!(
                "NGX Vulkan extension query failed: {result:#x} (_nvngx.dll loaded: {}, nvngx_dlss.dll loaded: {})",
                module_loaded("_nvngx.dll"),
                module_loaded("nvngx_dlss.dll")
            ));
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
                NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements(
                    info,
                    &raw mut count,
                    &raw mut props,
                )
            };
            collect(r, count, props)
        })
        .or_else(|| Some(fallback(false)))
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
        .or_else(|| Some(fallback(true)))
    }
}
