mod agent;
mod agent_context;
mod bridge;
mod renderer;
mod renderer_state;
mod surface_hwnd;

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use tauri::Manager;
use tokio::sync::OnceCell;
use tracing_subscriber::fmt::writer::MakeWriterExt;

const LOG_RETENTION_DAYS: usize = 14;
const GSI_RECEIVER_ADDRESS: &str = "127.0.0.1:47831";
/// Passing any argument replaces wry's own, so they are repeated here. The last
/// one is ours: Chromium blocklists some graphics drivers, virtual machines'
/// among them, and then draws the 3D preview with the CPU, too slowly to use.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --autoplay-policy=no-user-gesture-required --ignore-gpu-blocklist";

/// A debug build may open the `WebView2` debugger on a loopback port; a release
/// build never does.
fn browser_args(debug_build: bool, cdp_port: Option<&OsStr>) -> String {
    let port = cdp_port
        .filter(|_| debug_build)
        .and_then(OsStr::to_str)
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port >= 1024);
    match port {
        Some(port) => format!(
            "{BROWSER_ARGS} --remote-debugging-address=127.0.0.1 --remote-debugging-port={port}"
        ),
        None => BROWSER_ARGS.to_owned(),
    }
}

struct LogGuard {
    _guard: tracing_appender::non_blocking::WorkerGuard,
}

/// Starts the desktop shell and its in-process command services.
///
/// # Panics
///
/// Panics when the process-wide tracing subscriber was already installed or when Tauri cannot
/// construct the platform application from the bundled configuration.
pub fn run() {
    let router = Arc::new(OnceCell::new());
    let setup_router = Arc::clone(&router);
    let bridge = bridge::DesktopBridge::new(router);
    let agent_dispatcher = bridge.clone();
    let media_bridge = bridge.clone();
    tauri::Builder::default()
        .manage(bridge)
        .manage(renderer::NativeRendererState::new())
        .invoke_handler(tauri::generate_handler![
            bridge::desktop_call,
            bridge::desktop_binary,
            bridge::desktop_upload,
            agent::agent_status,
            agent::agent_chat,
            agent::agent_cancel,
            renderer::scene3d_info,
            renderer::scene3d_create_viewport,
            renderer::scene3d_destroy_viewport,
            renderer::scene3d_sync_surface,
            renderer::scene3d_present_frame,
            renderer::scene3d_render_frame,
            renderer::scene3d_load_replay,
            renderer::scene3d_set_replay_control,
            renderer::scene3d_unload_replay,
            renderer::scene3d_load_map,
            renderer::scene3d_unload_map,
            renderer::scene3d_camera_input,
            renderer::scene3d_set_quality,
            renderer::scene3d_pick_player
        ])
        .register_asynchronous_uri_scheme_protocol(
            "vibe-cs-media",
            move |_context, request, responder| {
                let bridge = media_bridge.clone();
                tauri::async_runtime::spawn(async move {
                    responder.respond(bridge.dispatch_media(request).await);
                });
            },
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .setup(move |app| {
            let data_dir = app.path().app_data_dir().map_err(|error| {
                format!("failed to resolve application data directory: {error}")
            })?;
            let log_directory = data_dir.join("logs");
            std::fs::create_dir_all(&log_directory).map_err(|error| {
                format!(
                    "failed to create log directory {}: {error}",
                    log_directory.display()
                )
            })?;
            if let Err(error) =
                vibe_cs_runtime::prune_daily_logs(&log_directory, "vibe-cs.log", LOG_RETENTION_DAYS)
            {
                eprintln!("unable to prune old local logs: {error}");
            }
            let appender = tracing_appender::rolling::daily(log_directory, "vibe-cs.log");
            let (file_writer, guard) = tracing_appender::non_blocking(appender);
            tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                        "vibe_cs_desktop=info,vibe_cs_application=info,vibe_cs_renderer=info".into()
                    }),
                )
                .with_writer(std::io::stdout.and(file_writer))
                .with_ansi(false)
                .with_target(false)
                .compact()
                .init();
            app.manage(LogGuard { _guard: guard });
            let hlae_root =
                resolve_bundled_hlae_root(app.path().resource_dir().ok(), cfg!(debug_assertions));
            tracing::info!(hlae_root = %hlae_root.display(), "resolved bundled HLAE root");
            let shader_cache_dir = data_dir.join("shader-cache");
            let application = tauri::async_runtime::block_on(build_application(
                data_dir,
                hlae_root,
                agent_dispatcher,
            ))?;
            {
                let renderer = app.state::<renderer::NativeRendererState>();
                renderer.set_cache_dir(shader_cache_dir);
                renderer.set_source_assets(application.source_assets);
                renderer.set_replay_source(application.replay_source);
            }
            app.manage(application.agent_bridge.clone());
            setup_router
                .set(application.dispatcher)
                .map_err(|_| io::Error::other("desktop application state was initialized twice"))?;
            tauri::async_runtime::spawn(async move {
                if let Err(error) =
                    axum::serve(application.gsi_listener, application.gsi_receiver).await
                {
                    tracing::error!(%error, "CS2 GSI receiver stopped");
                }
            });
            create_main_window(app)?;
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let renderer = handle.state::<renderer::NativeRendererState>();
                if let Err(error) = renderer.ensure_scene_host().await {
                    tracing::error!(%error, "native wgpu renderer failed to initialize");
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("failed to run desktop application");
}

fn create_main_window(app: &mut tauri::App) -> tauri::Result<()> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .cloned()
        .ok_or_else(|| tauri::Error::WindowNotFound)?;
    let builder =
        tauri::WebviewWindowBuilder::from_config(app, &config)?.on_page_load(|window, load| {
            if load.event() == tauri::webview::PageLoadEvent::Started {
                renderer::release_page_viewports(window);
            }
        });
    #[cfg(target_os = "windows")]
    let builder = builder.additional_browser_args(&browser_args(
        cfg!(debug_assertions),
        std::env::var_os("VIBE_CS_CDP_PORT").as_deref(),
    ));
    let window = builder.build()?;
    let app_handle = app.handle().clone();
    window.on_window_event(move |event| {
        if let Some(state) = app_handle.try_state::<renderer::NativeRendererState>() {
            match event {
                tauri::WindowEvent::Destroyed => state.shutdown(),
                tauri::WindowEvent::Moved(_)
                | tauri::WindowEvent::Resized(_)
                | tauri::WindowEvent::Focused(_)
                | tauri::WindowEvent::ScaleFactorChanged { .. } => state.reposition_surfaces(),
                _ => {}
            }
        }
    });
    Ok(())
}

struct DesktopApplication {
    dispatcher: axum::Router,
    gsi_receiver: axum::Router,
    gsi_listener: tokio::net::TcpListener,
    agent_bridge: agent::AgentBridge,
    source_assets: Arc<vibe_cs_runtime::RuntimeSourceAssetPort>,
    replay_source: ReplayBytesSource,
}

#[derive(Debug)]
struct ReplayBytesSource {
    storage: vibe_cs_storage::Storage,
    analysis: Arc<vibe_cs_runtime::RuntimeAnalysisPort>,
}

impl ReplayBytesSource {
    async fn fetch(
        &self,
        source: renderer::ReplaySourceRef,
        supplements: &mut vibe_cs_renderer::ReplaySupplements,
    ) -> Result<axum::body::Bytes, String> {
        use renderer::ReplaySourceRef;
        use vibe_cs_application::AnalysisPort;

        match source {
            ReplaySourceRef::Demo { demo_id } => {
                let demo = self
                    .storage
                    .get_demo(demo_id)
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "replay demo not found".to_owned())?;
                self.analysis.replay_binary(demo).await
            }
            ReplaySourceRef::Run { run_id } => {
                let (bytes, rounds) = self
                    .analysis
                    .viewport_replay(run_id)
                    .await
                    .map_err(|e| e.to_string())?;
                #[allow(clippy::cast_precision_loss, reason = "demo ticks fit in 32 bits")]
                let tick = |value: u64| value as f64;
                supplements.rounds = Some(
                    rounds
                        .into_iter()
                        .map(|(start, end)| vibe_cs_renderer::ReplayRound {
                            start_tick: tick(start),
                            end_tick: tick(end),
                        })
                        .collect(),
                );
                return Ok(bytes);
            }
        }
        .map_err(|e| e.to_string())
    }
}

async fn build_application(
    data_dir: PathBuf,
    hlae_root: PathBuf,
    agent_dispatcher: bridge::DesktopBridge,
) -> Result<DesktopApplication, Box<dyn std::error::Error>> {
    tokio::fs::create_dir_all(&data_dir).await?;
    let storage = vibe_cs_storage::Storage::open(data_dir.join("vibe-cs.db")).await?;
    let agent_bridge = agent::AgentBridge::new(storage.clone(), agent_dispatcher);
    let source_assets = Arc::new(vibe_cs_runtime::RuntimeSourceAssetPort::new(
        storage.clone(),
        data_dir.join("map-geometry"),
    ));
    let demo_worker = bundled_demo_worker()?;
    let replay_source = ReplayBytesSource {
        storage: storage.clone(),
        analysis: Arc::new(vibe_cs_runtime::RuntimeAnalysisPort::new_with_worker(
            storage.clone(),
            data_dir.join("worker-tasks"),
            data_dir.join("replay-cache"),
            demo_worker.clone(),
        )),
    };
    let state = vibe_cs_runtime::build_app_state_with_bundled_runtime(
        storage,
        data_dir,
        hlae_root,
        demo_worker,
    )
    .await?
    .with_analysis(replay_source.analysis.clone());
    let gsi_listener = tokio::net::TcpListener::bind(GSI_RECEIVER_ADDRESS).await?;
    tracing::info!(address = GSI_RECEIVER_ADDRESS, "CS2 GSI receiver ready");
    Ok(DesktopApplication {
        dispatcher: vibe_cs_application::build_dispatcher(state.clone()),
        gsi_receiver: vibe_cs_application::build_gsi_receiver(state),
        gsi_listener,
        agent_bridge,
        source_assets,
        replay_source,
    })
}

fn resolve_bundled_hlae_root(resource_dir: Option<PathBuf>, debug_build: bool) -> PathBuf {
    let bundled = resource_dir.map(|dir| dir.join("runtimes").join("hlae"));
    if let Some(candidate) = bundled.as_ref()
        && vibe_cs_hlae::verify_managed_hlae_installation(candidate).is_ok()
    {
        return candidate.clone();
    }
    if debug_build
        && let Some(workspace_root) = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3)
    {
        let workspace_candidate = workspace_root.join(".deps").join("hlae");
        if vibe_cs_hlae::verify_managed_hlae_installation(&workspace_candidate).is_ok() {
            return workspace_candidate;
        }
    }
    bundled.unwrap_or_else(|| PathBuf::from("runtimes").join("hlae"))
}

fn bundled_demo_worker()
-> Result<Option<vibe_cs_runtime::DemoWorkerSidecar>, Box<dyn std::error::Error>> {
    let expected_sha256 = env!("VIBE_CS_DEMO_WORKER_SHA256");
    if expected_sha256.is_empty() {
        if cfg!(debug_assertions) {
            tracing::warn!(
                "demo worker integrity manifest is unavailable; using the cooperative parser in-process"
            );
            return Ok(None);
        }
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "release build is missing the demo worker integrity manifest",
        )
        .into());
    }
    let executable = std::env::current_exe()?;
    let path = executable.with_file_name(if cfg!(windows) {
        "vibe-cs-demo-worker.exe"
    } else {
        "vibe-cs-demo-worker"
    });
    Ok(Some(
        vibe_cs_runtime::DemoWorkerSidecar::new(path, expected_sha256).map_err(io::Error::other)?,
    ))
}

#[cfg(test)]
mod demo_worker_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires pnpm demo-worker:sidecar before compiling the desktop crate"]
    async fn published_demo_worker_matches_the_build_manifest() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join(format!(
                "vibe-cs-demo-worker-{}.exe",
                env!("VIBE_CS_TARGET_TRIPLE")
            ));
        let worker =
            vibe_cs_runtime::DemoWorkerSidecar::new(path, env!("VIBE_CS_DEMO_WORKER_SHA256"))
                .expect("generated worker descriptor");
        worker
            .verify_integrity()
            .await
            .expect("worker must match the compile-time SHA-256 manifest");
    }
}

#[cfg(test)]
mod desktop_window_tests {
    use std::ffi::OsStr;

    use super::{BROWSER_ARGS, browser_args};

    #[test]
    fn the_preview_is_never_left_to_the_cpu_by_a_blocklisted_driver() {
        let args = browser_args(false, None);

        assert!(args.contains("--ignore-gpu-blocklist"));
        assert!(args.contains("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
        assert!(args.contains("--autoplay-policy=no-user-gesture-required"));
    }

    #[test]
    fn release_builds_never_enable_cdp() {
        assert_eq!(browser_args(false, Some(OsStr::new("9222"))), BROWSER_ARGS);
    }

    #[test]
    fn debug_builds_bind_cdp_to_loopback() {
        let args = browser_args(true, Some(OsStr::new("9222")));

        assert!(args.starts_with(BROWSER_ARGS));
        assert!(args.contains("--remote-debugging-address=127.0.0.1"));
        assert!(args.contains("--remote-debugging-port=9222"));
    }

    #[test]
    fn debug_builds_reject_non_decimal_or_privileged_ports() {
        for value in [
            "",
            "1023",
            "65536",
            " 9222",
            "+9222",
            "9e3",
            "9222 --remote-allow-origins=*",
        ] {
            assert_eq!(
                browser_args(true, Some(OsStr::new(value))),
                BROWSER_ARGS,
                "unexpectedly accepted {value:?}"
            );
        }
    }

    #[test]
    fn release_builds_keep_resource_dir_as_bundled_hlae_root() {
        let resource_dir = tempfile::tempdir().expect("resource dir");
        let resolved =
            super::resolve_bundled_hlae_root(Some(resource_dir.path().to_path_buf()), false);
        assert_eq!(resolved, resource_dir.path().join("runtimes").join("hlae"));
    }

    #[test]
    fn debug_builds_fall_back_to_bootstrapped_workspace_hlae_root() {
        let workspace_hlae = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("workspace root")
            .join(".deps")
            .join("hlae");
        if !workspace_hlae
            .join(vibe_cs_hlae::HLAE_MANAGED_RELEASE_VERSION)
            .is_dir()
        {
            return;
        }
        let empty_resource_dir = tempfile::tempdir().expect("resource dir");
        let resolved =
            super::resolve_bundled_hlae_root(Some(empty_resource_dir.path().to_path_buf()), true);
        assert_eq!(resolved, workspace_hlae);
        assert!(vibe_cs_hlae::verify_managed_hlae_installation(&resolved).is_ok());
    }
}
