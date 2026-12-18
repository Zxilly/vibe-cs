//! GPU bootstrap tests: Vulkan interop raw handles + NGX / FidelityFX extension injection.

use super::GpuContext;

#[test]
fn vulkan_interop_context_exposes_raw_handles_and_upscaler_extensions() {
    let Ok(gpu) = GpuContext::new(None) else {
        eprintln!("skipping: no GPU adapter available");
        return;
    };
    if gpu.backend != wgpu::Backend::Vulkan {
        eprintln!("skipping: backend {:?} is not Vulkan", gpu.backend);
        return;
    }
    #[cfg(windows)]
    {
        use ash::vk::Handle;
        if std::env::var_os("VIBE_CS_DISABLE_VK_INTEROP").is_some() {
            assert!(
                !gpu.vulkan_interop,
                "the portable Vulkan path was requested"
            );
            return;
        }
        assert!(
            gpu.vulkan_interop,
            "Windows Vulkan must use the wgpu-hal interop path"
        );
        assert!(
            gpu.vk_instance().is_some_and(|h| !h.is_null()),
            "VkInstance"
        );
        assert!(
            gpu.vk_physical_device().is_some_and(|h| !h.is_null()),
            "VkPhysicalDevice"
        );
        assert!(gpu.vk_device().is_some_and(|h| !h.is_null()), "VkDevice");
        assert!(gpu.vk_queue().is_some_and(|h| !h.is_null()), "VkQueue");
        assert!(
            gpu.vk_get_instance_proc_addr().is_some(),
            "vkGetInstanceProcAddr"
        );
        assert!(
            gpu.vk_get_device_proc_addr().is_some(),
            "vkGetDeviceProcAddr"
        );
        let exts = gpu.vk_enabled_device_extensions();
        eprintln!(
            "adapter={} qfi={} ngx={} device_exts={exts:?}",
            gpu.adapter_name, gpu.vk_queue_family_index, gpu.has_ngx_vulkan_extensions
        );
        assert!(
            exts.iter().any(|e| e == "VK_KHR_dedicated_allocation"),
            "FidelityFX requires VK_KHR_dedicated_allocation"
        );
        if gpu.adapter.features().contains(wgpu::Features::SHADER_F16) {
            assert!(
                gpu.device.features().contains(wgpu::Features::SHADER_F16),
                "FP16 for FSR 3.1"
            );
        }
    }
}

/// On the RTX 5060 Ti dev box `NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements` still returns
/// `FAIL_PlatformError` (`0xBAD00002`; NGX log: `NGXGetPath failed to obtain path to models`), so the
/// instance list comes from the `NVSDK_NGX_VULKAN_RequiredExtensions` + documented-list fallback.
#[test]
fn ngx_dlss_vulkan_extensions_are_enabled_on_nvidia() {
    let Ok(gpu) = GpuContext::new(None) else {
        return;
    };
    if cfg!(has_dlss_sdk)
        && gpu.backend == wgpu::Backend::Vulkan
        && gpu.adapter_name.contains("NVIDIA")
        && std::env::var_os("VIBE_CS_DISABLE_VK_INTEROP").is_none()
    {
        assert!(
            gpu.has_ngx_vulkan_extensions,
            "NGX DLSS Vulkan extensions must be enabled on NVIDIA"
        );
        let exts = gpu.vk_enabled_device_extensions();
        for ext in [
            "VK_NVX_binary_import",
            "VK_NVX_image_view_handle",
            "VK_KHR_push_descriptor",
        ] {
            assert!(exts.iter().any(|e| e == ext), "missing {ext}: {exts:?}");
        }
    }
}

/// Live NGX init + DLSS-SR capability probe (prints the outcome; asserts only on success paths).
#[test]
fn dlss_ngx_probe_reports_capability() {
    let Ok(gpu) = GpuContext::new(None) else {
        return;
    };
    if gpu.backend != wgpu::Backend::Vulkan {
        return;
    }
    let p = crate::upscaler_vk::probe_dlss(&gpu);
    eprintln!("DLSS probe on {}: {p:?}", gpu.adapter_name);
    assert_eq!(
        crate::upscaler_vk::dlss_available(),
        p.super_sampling_available
    );
}
