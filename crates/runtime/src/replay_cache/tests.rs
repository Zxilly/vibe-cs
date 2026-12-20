use std::{
    ffi::OsStr,
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};

use chrono::Utc;
use tempfile::TempDir;
use uuid::Uuid;
use vibe_cs_application::REPLAY_WIRE_HEADER;
use vibe_cs_demo::worker_protocol::{read_message, write_message};
use vibe_cs_domain::{
    DemoStatus, ReplayFidelityMetadata, ReplayFidelityMode, ReplayFrame, ReplayPlayer,
    ReplayProjectile,
};

use super::{validation::*, *};

mod filesystem;

#[tokio::test]
async fn concurrent_binary_misses_share_one_encoding() {
    let dir = TempDir::new().unwrap();
    let cache = ReplayCache::new(dir.path().join("replay-cache"));
    let demo = demo();
    let analysis = analysis(demo.id);
    let calls = AtomicUsize::new(0);
    let load = || {
        cache.resolve_binary(&demo, &analysis, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            Ok(artifact())
        })
    };
    let (a, b) = tokio::try_join!(load(), load()).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(a.as_ptr(), b.as_ptr());
}

#[test]
fn cache_document_accepts_only_the_current_exact_shape() {
    let document = CacheDocument::new(
        CacheIdentity {
            key: "a".repeat(64),
            content_sha256: "b".repeat(64),
            analysis_sha256: "c".repeat(64),
        },
        artifact(),
    );
    let mut bytes = Vec::new();
    write_message(&mut bytes, MAXIMUM_CACHE_FILE_BYTES, &document).unwrap();
    assert!(read_message::<CacheDocument>(bytes.as_slice(), MAXIMUM_CACHE_FILE_BYTES).is_ok());

    let mut invalid = serde_json::to_value(&document).unwrap();
    invalid["unexpected"] = serde_json::json!(true);
    bytes.clear();
    write_message(&mut bytes, MAXIMUM_CACHE_FILE_BYTES, &invalid).unwrap();
    assert!(read_message::<CacheDocument>(bytes.as_slice(), MAXIMUM_CACHE_FILE_BYTES).is_err());
}

fn demo() -> DemoRecord {
    let now = Utc::now();
    DemoRecord {
        id: Uuid::new_v4(),
        path: "fixture.dem".to_owned(),
        file_name: "fixture.dem".to_owned(),
        display_name: "fixture".to_owned(),
        source: "test".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some("de_test".to_owned()),
        match_date: None,
        duration_seconds: Some(1.0),
        total_rounds: Some(0),
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: Vec::new(),
        remark: String::new(),
        content_sha256: Some("a".repeat(64)),
        file_size: 1,
        created_at: now,
        updated_at: now,
    }
}

fn analysis(demo_id: Uuid) -> MatchAnalysis {
    MatchAnalysis {
        demo_id,
        map_name: "de_test".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 1.0,
        verified_total_ticks: None,
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: Vec::new(),
        rounds: Vec::new(),
        highlights: Vec::new(),
    }
}

fn frames() -> Vec<ReplayFrame> {
    vec![ReplayFrame {
        tick: 1,
        players: vec![ReplayPlayer {
            pitch: 0.0,
            id: "1".to_owned(),
            name: "Player".to_owned(),
            team: "A".to_owned(),
            position: [1.0, 2.0, 3.0],
            yaw: 90.0,
            health: 100,
            armor: 0,
            alive: true,
            weapon: "ak47".to_owned(),
            input: None,
            side: Some(vibe_cs_domain::ReplaySide::T),
            character: None,
            duck: 0.0,
            weapon_item: None,
            weapon_paint: None,
            pose: None,
            view: None,
            motion: None,
            inventory: None,
        }],
        projectiles: Vec::new(),
        weapon_fires: Vec::new(),
        bomb: None,
    }]
}

fn artifact() -> ReplayArtifact {
    ReplayArtifact {
        he_detonations: Vec::new(),
        bullet_traces: Vec::new(),
        hurt_events: Vec::new(),
        death_events: Vec::new(),
        grenade_throw_events: Vec::new(),
        frames: frames(),
        fidelity: ReplayFidelityMetadata {
            dynamic_props: None,
            mode: ReplayFidelityMode::EntitySnapshots,
            tick_rate: 64.0,
            frame_count: 1,
            positioned_event_count: 1,
            start_tick: 1,
            end_tick: 1,
        },
    }
}

#[test]
fn generated_artifact_rejects_duplicate_ticks() {
    let mut artifact = artifact();
    artifact.frames.push(artifact.frames[0].clone());
    artifact.fidelity.frame_count = 2;

    let error = validate_generated_artifact(&artifact)
        .expect_err("duplicate replay ticks must be rejected before caching");

    assert!(error.to_string().contains("invalid fidelity"));
}

#[test]
fn generated_artifact_rejects_more_than_two_hundred_thousand_player_records() {
    let player = frames()[0].players[0].clone();
    let mut remaining = MAXIMUM_PLAYER_RECORDS + 1;
    let mut replay_frames = Vec::new();
    while remaining > 0 {
        let count = remaining.min(MAXIMUM_PLAYERS_PER_FRAME);
        replay_frames.push(ReplayFrame {
            tick: u64::try_from(replay_frames.len() + 1).unwrap(),
            players: vec![player.clone(); count],
            projectiles: Vec::new(),
            weapon_fires: Vec::new(),
            bomb: None,
        });
        remaining -= count;
    }
    let artifact = ReplayArtifact {
        he_detonations: Vec::new(),
        bullet_traces: Vec::new(),
        hurt_events: Vec::new(),
        death_events: Vec::new(),
        grenade_throw_events: Vec::new(),
        fidelity: ReplayFidelityMetadata {
            dynamic_props: None,
            mode: ReplayFidelityMode::EntitySnapshots,
            tick_rate: 64.0,
            frame_count: u64::try_from(replay_frames.len()).unwrap(),
            positioned_event_count: 0,
            start_tick: 1,
            end_tick: u64::try_from(replay_frames.len()).unwrap(),
        },
        frames: replay_frames,
    };

    let error = validate_generated_artifact(&artifact)
        .expect_err("aggregate player records above the wire budget must be rejected");

    assert!(error.to_string().contains("cache limits"));
}

fn smoke_effect() -> ReplayProjectile {
    ReplayProjectile {
        id: "fixture-projectile".to_owned(),
        owner_id: None,
        phase: vibe_cs_domain::ReplayProjectilePhase::Effect,
        start_tick: 0,
        end_tick: 1_000_000,
        kind: "smoke".to_owned(),
        position: [1.0, 2.0, 3.0],
        angles: None,
        active: true,
        radius: Some(144.0),
        masks_vision: true,
        flames: Vec::new(),
        smoke_field: None,
        smoke_color: Some([180, 129, 50]),
    }
}

#[test]
fn generated_artifact_rejects_more_than_one_hundred_thousand_effect_records() {
    let effect = smoke_effect();
    let mut remaining = MAXIMUM_EFFECT_RECORDS + 1;
    let mut replay_frames = Vec::new();
    while remaining > 0 {
        let count = remaining.min(MAXIMUM_EFFECTS_PER_FRAME);
        replay_frames.push(ReplayFrame {
            tick: u64::try_from(replay_frames.len() + 1).unwrap(),
            players: Vec::new(),
            projectiles: vec![effect.clone(); count],
            weapon_fires: Vec::new(),
            bomb: None,
        });
        remaining -= count;
    }
    let artifact = ReplayArtifact {
        he_detonations: Vec::new(),
        bullet_traces: Vec::new(),
        hurt_events: Vec::new(),
        death_events: Vec::new(),
        grenade_throw_events: Vec::new(),
        fidelity: ReplayFidelityMetadata {
            dynamic_props: None,
            mode: ReplayFidelityMode::EntitySnapshots,
            tick_rate: 64.0,
            frame_count: u64::try_from(replay_frames.len()).unwrap(),
            positioned_event_count: 0,
            start_tick: 1,
            end_tick: u64::try_from(replay_frames.len()).unwrap(),
        },
        frames: replay_frames,
    };

    let error = validate_generated_artifact(&artifact)
        .expect_err("aggregate effect records above the wire budget must be rejected");

    assert!(error.to_string().contains("cache limits"));
}

#[tokio::test]
async fn generated_entry_is_reused_without_regeneration() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let demo = demo();
    let analysis = analysis(demo.id);
    let count = AtomicUsize::new(0);
    let mut colored = artifact();
    colored.frames[0].projectiles.push(smoke_effect());
    let dynamic_props = vec![vibe_cs_domain::ReplayDynamicProp {
        id: 101,
        kind: vibe_cs_domain::ReplayDynamicPropKind::Breakable,
        spawn_origin: [10.0, 20.0, 30.0],
        spawn_angles: [0.0; 3],
        name: None,
        states: vec![vibe_cs_domain::ReplayDynamicPropState {
            tick: 1,
            intact: false,
            angles: [0.0; 3],
            interpolate: false,
        }],
    }];
    colored.fidelity.dynamic_props = Some(dynamic_props.clone());
    let first = cache
        .resolve(&demo, &analysis, || async {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(colored)
        })
        .await
        .expect("generate");
    let second = cache
        .resolve(&demo, &analysis, || async {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(artifact())
        })
        .await
        .expect("hit");

    assert_eq!(first.cache.state, ReplayCacheState::Generated);
    assert_eq!(second.cache.state, ReplayCacheState::Hit);
    assert_eq!(first.fidelity.dynamic_props, Some(dynamic_props));
    assert_eq!(second.fidelity.dynamic_props, first.fidelity.dynamic_props);
    assert_eq!(
        second.frames[0].projectiles[0].smoke_color,
        Some([180, 129, 50])
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn corrupt_entry_is_removed_and_regenerated() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let demo = demo();
    let analysis = analysis(demo.id);
    let first = cache
        .resolve(&demo, &analysis, || async { Ok(artifact()) })
        .await
        .expect("generate");
    let key = first.cache.key.expect("cache key");
    tokio::fs::write(
        temporary
            .path()
            .join("replay-cache")
            .join(format!("{key}.{CACHE_FILE_EXTENSION}")),
        b"invalid cache",
    )
    .await
    .expect("corrupt fixture");

    let repaired = cache
        .resolve(&demo, &analysis, || async { Ok(artifact()) })
        .await
        .expect("repair");
    assert_eq!(repaired.cache.state, ReplayCacheState::Generated);
    assert!(repaired.cache.repaired);
}

#[tokio::test]
async fn noncanonical_team_entry_is_removed_and_regenerated() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let demo = demo();
    let analysis = analysis(demo.id);
    let first = cache
        .resolve(&demo, &analysis, || async { Ok(artifact()) })
        .await
        .expect("generate");
    let key = first.cache.key.expect("cache key");
    let path = temporary
        .path()
        .join("replay-cache")
        .join(format!("{key}.{CACHE_FILE_EXTENSION}"));
    let bytes = fs::read(&path).expect("cache document");
    let mut document: CacheDocument =
        indexed::read_indexed(std::io::Cursor::new(&bytes), bytes.len() as u64, None).unwrap();
    document.frames[0].players[0].team = "T".to_owned();
    let mut invalid = Vec::new();
    indexed::write_indexed(&mut invalid, &mut document).unwrap();
    fs::write(&path, invalid).expect("tamper cache team");

    let repaired = cache
        .resolve(&demo, &analysis, || async { Ok(artifact()) })
        .await
        .expect("repair noncanonical team");

    assert_eq!(repaired.cache.state, ReplayCacheState::Generated);
    assert!(repaired.cache.repaired);
    assert_eq!(repaired.frames[0].players[0].team, "A");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_requests_share_one_generation() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = Arc::new(ReplayCache::new(temporary.path().join("replay-cache")));
    let demo = demo();
    let analysis = analysis(demo.id);
    let count = Arc::new(AtomicUsize::new(0));

    let first_cache = Arc::clone(&cache);
    let first_demo = demo.clone();
    let first_analysis = analysis.clone();
    let first_count = Arc::clone(&count);
    let first = tokio::spawn(async move {
        first_cache
            .resolve(&first_demo, &first_analysis, || async {
                first_count.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(40));
                Ok(artifact())
            })
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let second_cache = Arc::clone(&cache);
    let second_count = Arc::clone(&count);
    let second = tokio::spawn(async move {
        second_cache
            .resolve(&demo, &analysis, || async {
                second_count.fetch_add(1, Ordering::SeqCst);
                Ok(artifact())
            })
            .await
    });
    let first = first.await.expect("first task").expect("first replay");
    let second = second.await.expect("second task").expect("second replay");

    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(first.cache.state, ReplayCacheState::Generated);
    assert_eq!(second.cache.state, ReplayCacheState::Hit);
}

#[tokio::test]
async fn status_and_cleanup_report_real_files() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let demo = demo();
    cache
        .resolve(&demo, &analysis(demo.id), || async { Ok(artifact()) })
        .await
        .expect("generate");

    let status = cache.status().await.expect("status");
    assert_eq!(status.entries, 1);
    assert!(status.bytes > 0);
    let cleanup = cache.clear().await.expect("clear");
    assert_eq!(cleanup.removed_entries, 1);
    assert!(cleanup.freed_bytes > 0);
    assert_eq!(cache.status().await.expect("empty status").entries, 0);
}

#[tokio::test]
async fn resolve_binary_caches_arpl_wire_on_disk_and_in_memory() {
    let temporary = TempDir::new().expect("temp dir");
    let root = temporary.path().join("replay-cache");
    let cache = ReplayCache::new(root.clone());
    let demo = demo();
    let analysis = analysis(demo.id);
    let generate_calls = AtomicUsize::new(0);

    let first = cache
        .resolve_binary(&demo, &analysis, || async {
            generate_calls.fetch_add(1, Ordering::SeqCst);
            Ok(artifact())
        })
        .await
        .expect("generate wire");
    assert!(first.starts_with(REPLAY_WIRE_HEADER));
    assert_eq!(generate_calls.load(Ordering::SeqCst), 1);

    // Remove `.mpk` and instantiate a fresh ReplayCache (empty RAM slot) to prove
    // disk `{key}.arpl` serves directly without reading `.mpk` or calling `generate`.
    for entry in fs::read_dir(&root).expect("read cache dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(OsStr::to_str) == Some(CACHE_FILE_EXTENSION) {
            fs::remove_file(path).expect("remove mpk");
        }
    }
    let cold_cache = ReplayCache::new(root);
    let from_disk = cold_cache
        .resolve_binary(&demo, &analysis, || async {
            generate_calls.fetch_add(1, Ordering::SeqCst);
            Ok(artifact())
        })
        .await
        .expect("disk wire hit");
    assert_eq!(from_disk, first);
    assert_eq!(generate_calls.load(Ordering::SeqCst), 1);

    // Second call hits the in-memory wire cache even without touching disk.
    let from_memory = cold_cache
        .resolve_binary(&demo, &analysis, || async {
            generate_calls.fetch_add(1, Ordering::SeqCst);
            Ok(artifact())
        })
        .await
        .expect("memory wire hit");
    assert_eq!(from_memory, first);
    assert_eq!(from_memory.as_ptr(), from_disk.as_ptr());
    assert_eq!(generate_calls.load(Ordering::SeqCst), 1);

    // `clear()` removes `.arpl` on disk and resets the in-memory wire cache.
    let cleanup = cold_cache.clear().await.expect("clear wire cache");
    assert_eq!(cleanup.removed_entries, 1);
    assert_eq!(cold_cache.status().await.expect("empty").entries, 0);

    let regenerated = cold_cache
        .resolve_binary(&demo, &analysis, || async {
            generate_calls.fetch_add(1, Ordering::SeqCst);
            Ok(artifact())
        })
        .await
        .expect("regenerate after clear");
    assert!(regenerated.starts_with(REPLAY_WIRE_HEADER));
    assert_eq!(generate_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn indexed_preview_reads_only_the_required_chunks_with_bracketing_samples() {
    let temporary = TempDir::new().unwrap();
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let demo = demo();
    let analysis = analysis(demo.id);
    let mut replay = artifact();
    let sample = replay.frames[0].clone();
    replay.frames = (1..=1024)
        .map(|tick| ReplayFrame {
            tick,
            ..sample.clone()
        })
        .collect();
    replay.fidelity.frame_count = 1024;
    replay.fidelity.end_tick = 1024;
    let bytes = cache
        .resolve_binary(&demo, &analysis, || async { Ok(replay) })
        .await
        .unwrap();
    drop(cache);
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let hit = cache
        .resolve_binary(&demo, &analysis, || async {
            panic!("unexpected second extraction")
        })
        .await
        .unwrap();
    assert_eq!(hit, bytes);
    for (start, end, count) in [
        (300, 340, 256),
        (510, 520, 512),
        (257, 512, 768),
        (1, 10, 256),
        (1024, 1024, 256),
    ] {
        let frames = cache
            .resolve_frames(&demo, &analysis, start, end, || async {
                panic!("unexpected second extraction")
            })
            .await
            .unwrap();
        assert_eq!(frames.len(), count);
        let selected = crate::recording::capture_replay_frames(&frames, start, end);
        assert_eq!(
            selected.first().unwrap().tick,
            start.saturating_sub(1).max(1)
        );
        assert_eq!(selected.last().unwrap().tick, (end + 1).min(1024));
    }
}
