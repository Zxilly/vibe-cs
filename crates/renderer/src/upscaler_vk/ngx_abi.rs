//! Exact `#[repr(C)]` bindings for the NVIDIA NGX (DLSS) Vulkan SDK v310.9.16
//! (`.deps/dlss/include/nvsdk_ngx_defs.h`, `nvsdk_ngx_vk.h`, `nvsdk_ngx_params.h`), linked statically
//! from `nvsdk_ngx_d.lib`, plus shared path / logging helpers used by every NGX entry point.
#![allow(non_snake_case)]

use std::{
    ffi::{CStr, c_char, c_void},
    path::{Path, PathBuf},
};

use ash::vk;

/// `NVSDK_NGX_Version_API` (`NVSDK_NGX_VERSION_API_MACRO = 0x0000015`).
pub(crate) const NGX_VERSION_API: i32 = 0x15;
/// `NVSDK_NGX_Feature_SuperSampling`.
pub(crate) const NGX_FEATURE_SUPER_SAMPLING: i32 = 1;
/// `NVSDK_NGX_Application_Identifier_Type_Project_Id`.
pub(crate) const NGX_IDENTIFIER_PROJECT_ID: i32 = 1;
/// `NVSDK_NGX_ENGINE_TYPE_CUSTOM`.
pub(crate) const NGX_ENGINE_TYPE_CUSTOM: i32 = 0;
/// `NVSDK_NGX_LOGGING_LEVEL_VERBOSE`.
pub(crate) const NGX_LOGGING_LEVEL_VERBOSE: i32 = 2;
/// Project GUID passed to `NVSDK_NGX_VULKAN_Init_with_ProjectID` / feature discovery.
pub(crate) const PROJECT_ID: &CStr = c"5c2b8b6e-5a0f-4c39-9d3e-7a1f0c6b2d41";
pub(crate) const ENGINE_VERSION: &CStr = c"1.0";

/// `NVSDK_NGX_PathListInfo`.
#[repr(C)]
pub(crate) struct PathListInfo {
    pub(crate) path: *const *const u16,
    pub(crate) length: u32,
}

/// `NVSDK_NGX_AppLogCallback(const char*, NVSDK_NGX_Logging_Level, NVSDK_NGX_Feature)`.
pub(crate) type AppLogCallback = unsafe extern "C" fn(*const c_char, i32, i32);

/// `NVSDK_NGX_LoggingInfo` (C++ `bool` = 1 byte).
#[repr(C)]
pub(crate) struct LoggingInfo {
    pub(crate) callback: Option<AppLogCallback>,
    pub(crate) minimum_level: i32,
    pub(crate) disable_other_sinks: bool,
}

/// `NVSDK_NGX_FeatureCommonInfo`.
#[repr(C)]
pub(crate) struct FeatureCommonInfo {
    pub(crate) path_list: PathListInfo,
    pub(crate) internal: *mut c_void,
    pub(crate) logging: LoggingInfo,
}

/// `NVSDK_NGX_ProjectIdDescription`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct ProjectIdDescription {
    pub(crate) project_id: *const c_char,
    pub(crate) engine_type: i32,
    pub(crate) engine_version: *const c_char,
}

/// `NVSDK_NGX_Application_Identifier::v`.
#[repr(C)]
pub(crate) union IdentifierValue {
    pub(crate) project: ProjectIdDescription,
    pub(crate) application_id: u64,
}

/// `NVSDK_NGX_Application_Identifier`.
#[repr(C)]
pub(crate) struct ApplicationIdentifier {
    pub(crate) identifier_type: i32,
    pub(crate) v: IdentifierValue,
}

/// `NVSDK_NGX_FeatureDiscoveryInfo`.
#[repr(C)]
pub(crate) struct FeatureDiscoveryInfo {
    pub(crate) sdk_version: i32,
    pub(crate) feature_id: i32,
    pub(crate) identifier: ApplicationIdentifier,
    pub(crate) application_data_path: *const u16,
    pub(crate) feature_info: *const FeatureCommonInfo,
}

unsafe extern "C" {
    pub(crate) fn NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements(
        info: *const FeatureDiscoveryInfo,
        out_count: *mut u32,
        out_props: *mut *mut vk::ExtensionProperties,
    ) -> u32;
    pub(crate) fn NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements(
        instance: vk::Instance,
        physical_device: vk::PhysicalDevice,
        info: *const FeatureDiscoveryInfo,
        out_count: *mut u32,
        out_props: *mut *mut vk::ExtensionProperties,
    ) -> u32;
    /// Deprecated cross-check (`nvsdk_ngx_vk.h:114`).
    pub(crate) fn NVSDK_NGX_VULKAN_RequiredExtensions(
        out_instance_count: *mut u32,
        out_instance: *mut *const *const c_char,
        out_device_count: *mut u32,
        out_device: *mut *const *const c_char,
    ) -> u32;
    pub(crate) fn NVSDK_NGX_VULKAN_Init_with_ProjectID(
        project_id: *const c_char,
        engine_type: i32,
        engine_version: *const c_char,
        application_data_path: *const u16,
        instance: vk::Instance,
        physical_device: vk::PhysicalDevice,
        device: vk::Device,
        gipa: Option<vk::PFN_vkGetInstanceProcAddr>,
        gdpa: Option<vk::PFN_vkGetDeviceProcAddr>,
        feature_info: *const FeatureCommonInfo,
        sdk_version: i32,
    ) -> u32;
    pub(crate) fn NVSDK_NGX_VULKAN_GetCapabilityParameters(out: *mut *mut c_void) -> u32;
    pub(crate) fn NVSDK_NGX_VULKAN_DestroyParameters(params: *mut c_void) -> u32;
    pub(crate) fn NVSDK_NGX_VULKAN_Shutdown1(device: vk::Device) -> u32;
    pub(crate) fn NVSDK_NGX_Parameter_GetI(
        params: *mut c_void,
        name: *const c_char,
        out: *mut i32,
    ) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

/// `NVSDK_NGX_SUCCEED`: anything outside the `0xBAD00000` failure range.
pub(crate) const fn succeeded(result: u32) -> bool {
    (result & 0xFFF0_0000) != 0xBAD0_0000
}

/// Emits an NGX diagnostic to `tracing` and, when `VIBE_CS_NGX_LOG` is set, to stderr.
pub(crate) fn diag(msg: &str) {
    tracing::info!("{msg}");
    if std::env::var_os("VIBE_CS_NGX_LOG").is_some() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!("{msg}");
        }
    }
}

/// NGX log sink (`NVSDK_NGX_AppLogCallback`).
pub(crate) unsafe extern "C" fn ngx_log(message: *const c_char, level: i32, feature: i32) {
    if message.is_null() {
        return;
    }
    // SAFETY: NGX passes a NUL-terminated message valid for the duration of the callback.
    let msg = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    diag(&format!("[NGX {level}/{feature}] {}", msg.trim_end()));
}

/// NUL-terminated UTF-16 copy of `p`.
pub(crate) fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// True when module `name` is loaded in this process (diagnostics only).
pub(crate) fn module_loaded(name: &str) -> bool {
    let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: valid NUL-terminated UTF-16 string; no reference count is taken.
    !unsafe { GetModuleHandleW(w.as_ptr()) }.is_null()
}

/// Existing directories searched for `nvngx_dlss.dll`, in order: `VIBE_CS_DLSS_DIR` (`bin/` and
/// itself), the executable directory, then the workspace `.deps/dlss/bin`.
pub(crate) fn dlss_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("VIBE_CS_DLSS_DIR").map(PathBuf::from) {
        dirs.push(d.join("bin"));
        dirs.push(d);
    }
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.push(d);
    }
    if let Some(root) = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
    {
        dirs.push(root.join(".deps").join("dlss").join("bin"));
    }
    dirs.retain(|d| d.is_dir());
    dirs
}

/// Real, writable NGX application data directory (`%TEMP%/vibe-cs-ngx`).
pub(crate) fn data_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("vibe-cs-ngx");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        tracing::warn!(error = %e, "cannot create NGX data dir");
    }
    dir
}

/// Owned UTF-16 search paths + data dir backing a [`FeatureCommonInfo`] (keep alive while in use).
pub(crate) struct CommonInfoStorage {
    _dirs: Vec<Vec<u16>>,
    paths: Vec<*const u16>,
    pub(crate) data: Vec<u16>,
}

impl CommonInfoStorage {
    pub(crate) fn new() -> Self {
        let dirs: Vec<Vec<u16>> = dlss_search_dirs()
            .iter()
            .map(PathBuf::as_path)
            .map(wide)
            .collect();
        let paths = dirs.iter().map(Vec::as_ptr).collect();
        Self {
            _dirs: dirs,
            paths,
            data: wide(&data_dir()),
        }
    }

    /// Feature info with the DLL search path list and the verbose log callback.
    pub(crate) fn common(&self) -> FeatureCommonInfo {
        FeatureCommonInfo {
            path_list: PathListInfo {
                path: self.paths.as_ptr(),
                length: u32::try_from(self.paths.len()).unwrap_or(0),
            },
            internal: std::ptr::null_mut(),
            logging: LoggingInfo {
                callback: Some(ngx_log),
                minimum_level: NGX_LOGGING_LEVEL_VERBOSE,
                disable_other_sinks: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::{
        ApplicationIdentifier, FeatureCommonInfo, FeatureDiscoveryInfo, LoggingInfo, PathListInfo,
    };

    #[test]
    fn ngx_struct_layouts_match_msvc_x64_headers() {
        assert_eq!(size_of::<PathListInfo>(), 16);
        assert_eq!(size_of::<LoggingInfo>(), 16);
        assert_eq!(offset_of!(LoggingInfo, minimum_level), 8);
        assert_eq!(offset_of!(LoggingInfo, disable_other_sinks), 12);
        assert_eq!(size_of::<FeatureCommonInfo>(), 40);
        assert_eq!(offset_of!(FeatureCommonInfo, internal), 16);
        assert_eq!(offset_of!(FeatureCommonInfo, logging), 24);
        assert_eq!(size_of::<ApplicationIdentifier>(), 32);
        assert_eq!(offset_of!(ApplicationIdentifier, v), 8);
        assert_eq!(offset_of!(FeatureDiscoveryInfo, identifier), 8);
        assert_eq!(offset_of!(FeatureDiscoveryInfo, application_data_path), 40);
        assert_eq!(offset_of!(FeatureDiscoveryInfo, feature_info), 48);
        assert_eq!(size_of::<FeatureDiscoveryInfo>(), 56);
    }

    #[test]
    fn ngx_dll_search_dirs_find_workspace_sdk() {
        let dirs = super::dlss_search_dirs();
        assert!(
            dirs.iter().any(|d| d.join("nvngx_dlss.dll").is_file()),
            "{dirs:?}"
        );
        assert!(super::data_dir().is_dir());
    }
}
