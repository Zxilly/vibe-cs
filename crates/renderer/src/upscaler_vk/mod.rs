//! Official AMD FidelityFX FSR 3.1 + NVIDIA DLSS 4 upscaler backends (Vulkan). All `unsafe` FFI lives here.
#![allow(unsafe_code)]

mod dispatch;
#[cfg(all(windows, has_dlss_sdk))]
mod dlss_dispatch;
mod dlss_ngx;
pub mod ffx_abi;
mod fsr3_ffx;
mod loader;
#[cfg(all(windows, has_dlss_sdk))]
pub(crate) mod ngx_abi;

pub use dlss_ngx::{
    DlssDispatchInputs, DlssProbe, DlssUpscaler, dlss_available, dlss_dispatch_stats,
    last_dlss_info, probe as probe_dlss,
};
pub use fsr3_ffx::{DepthRange, FfxDispatchInputs, FfxUpscaler, depth_range_from_projection};

/// True when the official AMD FSR 3.1 backend is usable (alias of [`official_fsr_available`]).
#[must_use]
pub fn fsr3_available() -> bool {
    official_fsr_available()
}

/// True when the official FFX loader DLL could be loaded on this machine.
#[must_use]
pub fn official_fsr_available() -> bool {
    loader::library().is_some()
}

static LAST_PROVIDER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Provider version string of the most recently created official FSR context.
#[must_use]
pub fn last_provider_version() -> Option<String> {
    LAST_PROVIDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn record_provider_version(v: &str) {
    *LAST_PROVIDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(v.to_owned());
}

static DISPATCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static RESETS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `(official FSR dispatches, of which history resets)` since process start.
#[must_use]
pub fn dispatch_stats() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (DISPATCHES.load(Relaxed), RESETS.load(Relaxed))
}
