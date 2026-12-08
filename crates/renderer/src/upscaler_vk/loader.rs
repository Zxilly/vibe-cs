//! Locates and loads `amd_fidelityfx_loader_vk.dll` (+ the upscaler provider DLL from the same folder).

use std::{path::PathBuf, sync::OnceLock};

use super::ffx_abi::{PfnFfxCreateContext, PfnFfxDestroyContext, PfnFfxDispatch, PfnFfxQuery};

const LOADER_DLL: &str = "amd_fidelityfx_loader_vk.dll";
const PROVIDER_DLL: &str = "amd_fidelityfx_upscaler_vk.dll";

/// Loaded FFX API entry points; the libraries stay resident for the process lifetime.
pub(crate) struct FfxLibrary {
    _provider: Option<libloading::Library>,
    _loader: libloading::Library,
    pub create_context: PfnFfxCreateContext,
    pub destroy_context: PfnFfxDestroyContext,
    pub query: PfnFfxQuery,
    pub dispatch: PfnFfxDispatch,
    pub origin: String,
}

fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("VIBE_CS_FSR3_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
    {
        dirs.push(dir);
    }
    dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.deps/fsr3/bin"));
    dirs
}

fn open(dir: Option<&PathBuf>) -> Result<FfxLibrary, String> {
    let path = |name: &str| dir.map_or_else(|| PathBuf::from(name), |d| d.join(name));
    // Pre-load the provider by absolute path so the loader's by-name `LoadLibrary` resolves to it.
    // SAFETY: AMD-signed SDK DLLs; their DllMain has no preconditions.
    let provider = unsafe { libloading::Library::new(path(PROVIDER_DLL)) }.ok();
    // SAFETY: as above.
    let loader =
        unsafe { libloading::Library::new(path(LOADER_DLL)) }.map_err(|e| e.to_string())?;
    // SAFETY: symbol signatures match `ffx_api.h` (`PfnFfx*`).
    unsafe {
        let create_context = *loader
            .get::<PfnFfxCreateContext>(b"ffxCreateContext\0")
            .map_err(|e| e.to_string())?;
        let destroy_context = *loader
            .get::<PfnFfxDestroyContext>(b"ffxDestroyContext\0")
            .map_err(|e| e.to_string())?;
        let query = *loader
            .get::<PfnFfxQuery>(b"ffxQuery\0")
            .map_err(|e| e.to_string())?;
        let dispatch = *loader
            .get::<PfnFfxDispatch>(b"ffxDispatch\0")
            .map_err(|e| e.to_string())?;
        Ok(FfxLibrary {
            _provider: provider,
            _loader: loader,
            create_context,
            destroy_context,
            query,
            dispatch,
            origin: path(LOADER_DLL).display().to_string(),
        })
    }
}

/// Process-wide FFX loader (searched once: `VIBE_CS_FSR3_DIR`, exe dir, `<workspace>/.deps/fsr3/bin`, PATH).
pub(crate) fn library() -> Option<&'static FfxLibrary> {
    static LIB: OnceLock<Option<FfxLibrary>> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut last_err = String::from("not found");
        for dir in candidate_dirs() {
            if !dir.join(LOADER_DLL).is_file() {
                continue;
            }
            match open(Some(&dir)) {
                Ok(lib) => {
                    tracing::info!(path = %lib.origin, "loaded AMD FidelityFX API loader");
                    return Some(lib);
                }
                Err(e) => last_err = e,
            }
        }
        match open(None) {
            Ok(lib) => Some(lib),
            Err(e) => {
                tracing::warn!(error = %e, previous = %last_err, "AMD FidelityFX loader unavailable; FSR 1 fallback");
                None
            }
        }
    })
    .as_ref()
}
