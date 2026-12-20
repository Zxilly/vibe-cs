use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Instant};

use tempfile::TempDir;
use uuid::Uuid;
use vibe_cs_application::{AnalysisPort, ReplayCacheState, ReplayFidelityMode};

use super::super::RuntimeAnalysisPort;
use super::real_major_fixture;

#[tokio::test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR, VIBE_CS_REAL_ANALYSIS_JSON, VIBE_CS_REAL_WORKER and VIBE_CS2_INSTALL"]
async fn real_major_camera_preview_uses_the_production_round_worker_and_map() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;
    let (storage, analysis, demo, worker) = real_major_fixture().await;
    storage
        .put_config(vibe_cs_domain::AppConfig {
            cs2_path: std::env::var("VIBE_CS2_INSTALL").unwrap(),
            ..vibe_cs_domain::AppConfig::default()
        })
        .await
        .unwrap();
    let directory = TempDir::new().unwrap();
    let runtime_analysis = Arc::new(RuntimeAnalysisPort::new_with_worker(
        storage.clone(),
        directory.path().join("tasks"),
        directory.path().join("replay-cache"),
        Some(worker),
    ));
    let assets = Arc::new(crate::RuntimeSourceAssetPort::new(
        storage.clone(),
        directory.path().join("map-geometry"),
    ));
    let camera = Arc::new(crate::RuntimeCameraPreviewPort::new(
        storage.clone(),
        runtime_analysis.clone(),
        assets,
    ));
    let app = vibe_cs_application::build_dispatcher(
        vibe_cs_application::AppState::new(storage, directory.path().to_path_buf())
            .with_camera_preview(camera)
            .with_analysis(runtime_analysis.clone()),
    );
    let highlight = analysis
        .highlights
        .iter()
        .find(|highlight| highlight.round == 20 && highlight.player_id == "76561197960690195")
        .unwrap();
    let mut previews = Vec::new();
    for style in [
        vibe_cs_domain::HlaeCameraStyle::Flyby,
        vibe_cs_domain::HlaeCameraStyle::Crane,
        vibe_cs_domain::HlaeCameraStyle::Pov,
    ] {
        let capture = vibe_cs_domain::RecordingRequest {
            id: None,
            demo_id: demo.id,
            highlight_id: (style != vibe_cs_domain::HlaeCameraStyle::Pov)
                .then(|| highlight.id.clone()),
            player_id: highlight.player_id.clone(),
            title: "Real camera acceptance".to_owned(),
            start_tick: 160_800,
            end_tick: if style == vibe_cs_domain::HlaeCameraStyle::Pov {
                highlight.end_tick
            } else {
                161_310
            },
            pre_roll_seconds: 0.0,
            post_roll_seconds: 0.0,
            victim_pov: false,
            camera_style: style,
            camera_keys: Vec::new(),
            presentation: None,
        };
        let start = Instant::now();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/camera-preview")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"capture": capture}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        assert!(
            status.is_success(),
            "camera preview {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let preview: vibe_cs_application::CameraPreview = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(preview.replay.demo_id, capture.demo_id);
        assert_eq!(preview.player_id, highlight.player_id);
        assert_eq!(preview.start_tick, capture.start_tick);
        assert_eq!(preview.end_tick, capture.end_tick);
        if style == vibe_cs_domain::HlaeCameraStyle::Pov {
            let source = runtime_analysis
                .replay_from_run(preview.replay.producer_run_id)
                .await
                .unwrap();
            let captured = source
                .frames
                .iter()
                .filter(|frame| {
                    frame.tick >= capture.start_tick.saturating_sub(16)
                        && frame.tick <= capture.end_tick + 16
                })
                .collect::<Vec<_>>();
            assert!(
                captured
                    .windows(2)
                    .all(|pair| pair[1].tick - pair[0].tick <= 16)
            );
            assert!(
                captured.last().unwrap().tick + 16 >= capture.end_tick,
                "preview frames end at {}, but the valid capture ends at {}",
                source.frames.last().unwrap().tick,
                capture.end_tick
            );
            assert!(
                preview.plan.is_none(),
                "POV must not invent a generated campath"
            );
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!(
                            "/api/analysis-runs/{}/replay.bin",
                            preview.replay.producer_run_id
                        ))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(response.status().is_success());
            let scene = to_bytes(response.into_body(), 16 * 1024 * 1024)
                .await
                .unwrap();
            assert_eq!(&scene[..8], b"ARPL\x12\0\x01\0");
            if let Ok(output) = std::env::var("VIBE_CAMERA_SCENE_OUTPUT") {
                std::fs::write(output, &scene).unwrap();
            }
            eprintln!(
                "production POV: exact-run scene {} bytes, no campath",
                scene.len()
            );
            previews.push(serde_json::json!({"preview": preview, "inspection": null}));
            continue;
        }
        let plan = preview.plan.as_ref().unwrap();
        let inspection = plan.inspection();
        eprintln!(
            "production camera {style:?}: {} poses, adjusted={}, original intervals={}, remaining={}, {} ms",
            plan.samples.len(),
            plan.adjusted,
            inspection.original_issues.len(),
            inspection.issues.len(),
            start.elapsed().as_millis()
        );
        assert!(plan.geometry_unavailable.is_none());
        assert!(plan.adjusted);
        assert!(inspection.issues.is_empty(), "{inspection:?}");
        assert_eq!(plan.shot.start_tick, capture.start_tick);
        assert_eq!(plan.shot.end_tick, capture.end_tick);
        previews.push(serde_json::json!({"preview": preview, "inspection": inspection}));
    }
    if let Ok(output) = std::env::var("VIBE_CAMERA_API_OUTPUT") {
        std::fs::write(output, serde_json::to_vec_pretty(&previews).unwrap()).unwrap();
    }
}

#[tokio::test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR, VIBE_CS_REAL_ANALYSIS_JSON and VIBE_CS_REAL_WORKER"]
async fn real_major_m1_whole_replay_is_dense_and_reuses_its_cache() {
    let (storage, analysis, demo, worker) = real_major_fixture().await;
    let round = analysis
        .rounds
        .iter()
        .find(|round| round.number == 20)
        .expect("real M1 round 20");
    let positioned_events = round
        .events
        .iter()
        .filter(|event| event.position.is_some())
        .count();
    let temporary = TempDir::new().expect("temporary replay cache");
    let task_dir = temporary.path().join("worker-tasks");
    let port = RuntimeAnalysisPort::new_with_worker(
        storage,
        task_dir.clone(),
        temporary.path().join("replay-cache"),
        Some(worker),
    );

    let started = Instant::now();
    let generated = port
        .replay(demo.clone())
        .await
        .expect("generate real replay");
    let generated_latency = started.elapsed();
    let started = Instant::now();
    let cached = port.replay(demo).await.expect("read cached real replay");
    let cached_latency = started.elapsed();
    let round_frames = generated
        .frames
        .iter()
        .filter(|frame| frame.tick >= round.start_tick && frame.tick <= round.end_tick)
        .collect::<Vec<_>>();
    let players = round_frames
        .iter()
        .flat_map(|frame| frame.players.iter().map(|player| player.name.as_str()))
        .collect::<BTreeSet<_>>();

    eprintln!(
        "M1 R20 replay: frames={}, players={:?}, positioned_events={}, total_frames={}, ticks={}-{}, generated_ms={}, hit_ms={}, cache_bytes={}",
        round_frames.len(),
        players,
        positioned_events,
        generated.frames.len(),
        generated.fidelity.start_tick,
        generated.fidelity.end_tick,
        generated_latency.as_millis(),
        cached_latency.as_millis(),
        generated.cache.bytes,
    );
    assert_eq!(generated.cache.state, ReplayCacheState::Generated);
    assert_eq!(cached.cache.state, ReplayCacheState::Hit);
    assert_eq!(generated.fidelity.mode, ReplayFidelityMode::Hybrid);
    assert!((generated.fidelity.tick_rate - analysis.tick_rate).abs() < f64::EPSILON);
    assert_eq!(cached.frames.len(), generated.frames.len());
    for (cached, generated) in cached.frames.iter().zip(&generated.frames) {
        assert!(
            cached == generated,
            "cached replay differs at tick {}",
            generated.tick
        );
    }
    assert_eq!(cached.fidelity, generated.fidelity);
    assert_eq!(generated.bullet_traces.len(), 349);
    assert_eq!(cached.bullet_traces, generated.bullet_traces);
    assert_eq!(generated.hurt_events.len(), 491);
    assert_eq!(generated.death_events.len(), 134);
    assert_eq!(generated.grenade_throw_events.len(), 453);
    assert_eq!(cached.hurt_events, generated.hurt_events);
    assert_eq!(cached.death_events, generated.death_events);
    assert_eq!(cached.grenade_throw_events, generated.grenade_throw_events);
    assert!(!task_dir.exists());
    assert_ne!(round_frames, [] as [&vibe_cs_domain::ReplayFrame; 0]);
    assert!(players.contains("FalleN"));
    assert!(players.contains("m0NESY"));
    assert!(positioned_events > 0);
    assert!(round_frames.len() > positioned_events);
    let field = generated
        .frames
        .iter()
        .flat_map(|frame| &frame.projectiles)
        .filter_map(|effect| effect.smoke_field.as_deref())
        .find(|field| field.len() > 10)
        .expect("native smoke keyframes");
    assert!(vibe_cs_domain::smoke_field_size(field).is_ok());
    assert!(field.iter().any(|step| !step.cells.is_empty()));
    assert!(generated.frames.iter().any(|frame| {
        frame.players.iter().any(|player| {
            player.inventory.as_ref().is_some_and(|inventory| {
                inventory
                    .weapons
                    .iter()
                    .any(|weapon| !weapon.active && weapon.paint().is_some())
            })
        })
    }));
    assert!(
        generated
            .frames
            .iter()
            .flat_map(|frame| &frame.players)
            .any(|player| player.pitch.abs() > 0.01)
    );
}

#[tokio::test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR, VIBE_CS_REAL_ANALYSIS_JSON and VIBE_CS_REAL_WORKER"]
async fn real_major_m1_round_20_dense_replay_is_exact_run_bound_and_cached() {
    let (storage, _, demo, worker) = real_major_fixture().await;
    let runs = storage.list_analysis_runs(demo.id).await.unwrap();
    let [run] = runs.as_slice() else {
        panic!("exactly one completed producer")
    };
    let run_id = run.id;
    let temporary = TempDir::new().expect("temporary runtime directories");
    let cache_dir = temporary.path().join("replay-cache");
    let port = RuntimeAnalysisPort::new_with_worker(
        storage,
        temporary.path().join("tasks"),
        cache_dir.clone(),
        Some(worker),
    );

    let first = port
        .replay_round(run_id, 20)
        .await
        .expect("generate exact selected-round replay");
    let second = port
        .replay_round(run_id, 20)
        .await
        .expect("read exact selected-round replay cache");

    assert!(
        first == second,
        "round cache preserves POV and combat event tables"
    );
    assert_eq!(first.metadata.producer_run_id, run_id);
    assert_eq!(first.metadata.round, 20);
    assert_eq!(first.metadata.start_tick, 156_234);
    assert_eq!(first.metadata.end_tick, 161_310);
    assert!(first.metadata.event_tick_count > 0);
    assert!(first.frames.len() >= 319);
    assert!(first.frames.iter().all(|frame| frame.players.len() == 10));
    assert_eq!(
        (
            first.hurt_events.len(),
            first.death_events.len(),
            first.grenade_throw_events.len()
        ),
        (14, 5, 14)
    );
    assert_eq!(
        std::fs::read_dir(cache_dir.join("rounds"))
            .expect("round cache directory")
            .filter_map(Result::ok)
            .count(),
        1
    );
}

#[tokio::test]
#[ignore = "requires VIBE_CS_REAL_APP_DATA_DIR with a copied imported Major M1 analysis"]
async fn real_major_m1_heatmap_keeps_round_20_killer_and_victim_evidence_distinct() {
    let data_dir = PathBuf::from(
        std::env::var("VIBE_CS_REAL_APP_DATA_DIR")
            .expect("VIBE_CS_REAL_APP_DATA_DIR points at a copied app-data directory"),
    );
    let demo_id = std::env::var("VIBE_CS_REAL_DEMO_ID")
        .unwrap_or_else(|_| "bc6043de-b77e-4f79-afcb-3193a40a3bf2".to_owned())
        .parse::<Uuid>()
        .expect("VIBE_CS_REAL_DEMO_ID is a UUID");
    let storage = vibe_cs_storage::Storage::open(data_dir.join("vibe-cs.db"))
        .await
        .expect("open copied desktop storage");
    let demo = storage
        .get_demo(demo_id)
        .await
        .expect("read real demo")
        .expect("imported real M1 demo");
    let temporary = TempDir::new().expect("temporary runtime directories");
    let port = RuntimeAnalysisPort::new(
        storage,
        temporary.path().join("tasks"),
        temporary.path().join("replay-cache"),
    );

    let points = port.heatmap(demo).await.expect("real heatmap evidence");
    let unique_ids = points
        .iter()
        .map(|point| point.id.as_str())
        .collect::<BTreeSet<_>>();
    let fallen_kill_ticks = points
        .iter()
        .filter(|point| {
            point.round == Some(20)
                && point.kind == "kill"
                && point.player_id.as_deref() == Some("76561197960690195")
        })
        .map(|point| point.tick)
        .collect::<BTreeSet<_>>();
    let round_death_ticks = points
        .iter()
        .filter(|point| point.round == Some(20) && point.kind == "death")
        .map(|point| point.tick)
        .collect::<BTreeSet<_>>();

    eprintln!(
        "M1 heatmap: points={}, R20 FalleN kills={}, R20 deaths={}",
        points.len(),
        fallen_kill_ticks.len(),
        round_death_ticks.len(),
    );
    assert_eq!(unique_ids.len(), points.len());
    assert!(points.iter().all(|point| {
        point.round.is_some()
            && point.x.is_finite()
            && point.y.is_finite()
            && point
                .side
                .as_deref()
                .is_none_or(|side| matches!(side, "T" | "CT"))
    }));
    assert!(fallen_kill_ticks.len() >= 4);
    assert!(fallen_kill_ticks.is_subset(&round_death_ticks));
}
