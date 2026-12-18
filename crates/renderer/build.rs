//! Detects the locally bootstrapped NVIDIA DLSS SDK (`.deps/dlss`, see `scripts/bootstrap-upscalers.mjs`)
//! and links the static NGX loader so the renderer can query NGX Vulkan extension requirements.

use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_dlss_sdk)");
    println!("cargo:rerun-if-env-changed=VIBE_CS_DLSS_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let dlss_dir = env::var_os("VIBE_CS_DLSS_DIR").map_or_else(
        || manifest.join("..").join("..").join(".deps").join("dlss"),
        PathBuf::from,
    );
    let lib_dir = dlss_dir.join("lib");
    let lib = lib_dir.join("nvsdk_ngx_s.lib");
    println!("cargo:rerun-if-changed={}", lib.display());
    let target = env::var("TARGET").unwrap_or_default();
    if target.ends_with("windows-msvc") && lib.is_file() {
        println!("cargo:rustc-cfg=has_dlss_sdk");
        println!("cargo:rustc-link-search=native={}", lib_dir.display());
        println!("cargo:rustc-link-lib=static=nvsdk_ngx_s");
        for sys in ["advapi32", "user32", "ole32", "shell32", "version"] {
            println!("cargo:rustc-link-lib=dylib={sys}");
        }
    }
}
