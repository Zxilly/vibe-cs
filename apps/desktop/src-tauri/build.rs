fn read_hlae_release_version(source_path: &str) -> String {
    let source = std::fs::read_to_string(source_path)
        .unwrap_or_else(|error| panic!("failed to read {source_path}: {error}"));
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) =
            trimmed.strip_prefix("pub const HLAE_MANAGED_RELEASE_VERSION: &str = \"")
            && let Some(version) = rest.strip_suffix("\";")
        {
            return version.to_owned();
        }
    }
    panic!("HLAE_MANAGED_RELEASE_VERSION constant not found in {source_path}");
}

fn main() {
    let hlae_managed_source = "../../../crates/hlae/src/managed.rs";
    println!("cargo:rerun-if-changed={hlae_managed_source}");
    let hlae_version = read_hlae_release_version(hlae_managed_source);
    let hlae_archive = format!("../../../.deps/hlae/{hlae_version}/vibe_cs_hlae_source.zip");
    println!("cargo:rerun-if-changed={hlae_archive}");
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        assert!(
            std::path::Path::new(&hlae_archive).is_file(),
            "release builds require a bootstrapped HLAE runtime at {hlae_archive} (run `pnpm hlae:bootstrap`)"
        );
    }

    if let Ok(target) = std::env::var("TARGET") {
        println!("cargo:rustc-env=VIBE_CS_TARGET_TRIPLE={target}");
        let demo_worker = format!("binaries/vibe-cs-demo-worker-{target}.exe");
        let demo_manifest = format!("{demo_worker}.sha256");
        println!("cargo:rerun-if-changed={demo_worker}");
        println!("cargo:rerun-if-changed={demo_manifest}");
        let demo_hash = std::fs::read_to_string(&demo_manifest).unwrap_or_default();
        let demo_hash = demo_hash.trim();
        assert!(
            demo_hash.is_empty()
                || demo_hash.len() == 64 && demo_hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "demo worker sidecar SHA-256 manifest is invalid"
        );
        if std::env::var("PROFILE").as_deref() == Ok("release") {
            assert!(
                std::path::Path::new(&demo_worker).is_file() && !demo_hash.is_empty(),
                "release builds require a generated demo worker sidecar and SHA-256 manifest"
            );
        }
        println!("cargo:rustc-env=VIBE_CS_DEMO_WORKER_SHA256={demo_hash}");
    }
    tauri_build::build();
}
