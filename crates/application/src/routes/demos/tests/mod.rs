use std::io::Write as _;

use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use chrono::Utc;
use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::{DemoRecord, DemoStatus, MatchAnalysis};

use crate::AppState;

use super::catalog::{DemoListQuery, DemoSummaryDto, list_demo_map_names};
use super::playback::DemoPlaybackRequest;
use super::scan::build_demo_record;
use super::{parse_demo_sort, parse_status, validate_demo_window};

mod archive_import;
mod playback;
mod scan;

pub(super) async fn persist_completed_analysis(
    storage: &vibe_cs_storage::Storage,
    analysis: MatchAnalysis,
) {
    let demo = storage.get_demo(analysis.demo_id).await.unwrap().unwrap();
    let fingerprint = vibe_cs_domain::AnalysisInputFingerprint {
        sha256: demo.content_sha256.unwrap(),
        size: demo.file_size,
    };
    storage
        .set_demo_status(demo.id, DemoStatus::Discovered)
        .await
        .unwrap();
    let run_id = storage.start_analysis_run(demo.id).await.unwrap().run.id;
    storage
        .bind_analysis_run_input(run_id, fingerprint.clone())
        .await
        .unwrap();
    storage.mark_analysis_parser_started(run_id).await.unwrap();
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(run_id)
        .await
        .unwrap();
    storage
        .complete_analysis_run(run_id, analysis, fingerprint)
        .await
        .unwrap();
}

pub(super) fn demo_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut bytes);
        for (name, content) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("zip entry");
            writer.write_all(content).expect("zip content");
        }
        writer.finish().expect("finish zip");
    }
    bytes.into_inner()
}

#[test]
fn demo_list_query_parses_exact_statuses_and_whitelisted_sorts() {
    assert!(
        serde_json::from_value::<DemoListQuery>(json!({ "map": "de_mirage" })).is_err(),
        "the retired map alias must not deserialize"
    );
    assert_eq!(
        parse_status("indexing").expect("indexing"),
        DemoStatus::Indexing
    );
    assert_eq!(
        parse_status("parsing")
            .expect_err("summary status alias must be rejected")
            .into_response()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        parse_demo_sort(Some("map_desc")).expect("map sort"),
        Some(vibe_cs_domain::DemoSort::MapDesc)
    );
    for sort in [
        "updated_desc",
        "updated_asc",
        "file_asc",
        "file_desc",
        "status_asc",
        "status_desc",
        "map_asc",
        "map_desc",
        "score_asc",
        "score_desc",
        "duration_asc",
        "duration_desc",
        "rounds_asc",
        "rounds_desc",
    ] {
        assert!(
            parse_demo_sort(Some(sort))
                .expect("canonical sort")
                .is_some()
        );
    }
    assert_eq!(parse_demo_sort(None).expect("default sort"), None);
    assert_eq!(
        parse_demo_sort(Some("updated_at; DROP TABLE demos"))
            .expect_err("unknown sort must be rejected")
            .into_response()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        parse_demo_sort(Some("newest"))
            .expect_err("retired sort alias must be rejected")
            .into_response()
            .status(),
        StatusCode::BAD_REQUEST
    );
    for (page, page_size) in [
        (Some(0), None),
        (Some(100_001), None),
        (None, Some(0)),
        (None, Some(201)),
    ] {
        assert_eq!(
            validate_demo_window(page, page_size)
                .expect_err("invalid window must be rejected at the route boundary")
                .into_response()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
}

#[test]
fn playback_request_rejects_unknown_control_fields() {
    assert!(
        serde_json::from_value::<DemoPlaybackRequest>(json!({
            "start_tick": 42,
            "console_command": "quit"
        }))
        .is_err()
    );
}

#[tokio::test]
async fn map_names_are_the_whole_catalogue_distinct_and_sorted() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let demo = |map: Option<&str>| {
        let id = Uuid::new_v4();
        DemoRecord {
            id,
            path: format!("C:/matches/{id}.dem"),
            file_name: format!("{id}.dem"),
            display_name: id.to_string(),
            source: "local".to_owned(),
            status: DemoStatus::Ready,
            map_name: map.map(str::to_owned),
            match_date: Some(now),
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: vec![],
            remark: String::new(),
            content_sha256: Some(id.simple().to_string().repeat(2)),
            file_size: 42,
            created_at: now,
            updated_at: now,
        }
    };
    storage
        .put_demos(vec![
            demo(Some("de_mirage")),
            demo(Some("de_ancient")),
            demo(Some("de_mirage")),
            demo(None),
        ])
        .await
        .expect("persist demos");
    let directory = tempfile::tempdir().expect("temporary directory");
    let state = AppState::new(storage, directory.path().join("data"));

    let Json(names) = list_demo_map_names(State(state)).await.expect("map names");

    // A facet over every record — not the page on screen — with no
    // duplicates and no entry for a record that has no map yet.
    assert_eq!(names, vec!["de_ancient".to_owned(), "de_mirage".to_owned()]);
}

#[tokio::test]
async fn catalog_path_never_carries_the_verbatim_prefix() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("catalogued.dem");
    std::fs::write(&path, b"PBDEMS2\0fixture!").expect("demo fixture");

    let demo = build_demo_record(&path.to_string_lossy(), "local")
        .await
        .expect("demo record");

    // The Inspector prints `path` as the file's 「位置」; `canonicalize`'s
    // `\\?\` is an API namespace, not a place a user can recognise.
    assert!(!demo.path.starts_with(r"\\?\"), "{}", demo.path);
    assert_eq!(
        std::fs::canonicalize(&demo.path).expect("catalogued path resolves"),
        std::fs::canonicalize(&path).expect("fixture path resolves")
    );
}

#[cfg(windows)]
#[test]
fn summary_dto_strips_the_verbatim_prefix_from_a_stored_path() {
    let now = Utc::now();
    let demo = DemoRecord {
        id: Uuid::new_v4(),
        path: r"\\?\C:\Users\kael\Desktop\iem-cologne\m3-inferno.dem".to_owned(),
        file_name: "m3-inferno.dem".to_owned(),
        display_name: "m3-inferno".to_owned(),
        source: "local".to_owned(),
        status: DemoStatus::Ready,
        map_name: Some("de_inferno".to_owned()),
        match_date: Some(now),
        duration_seconds: None,
        total_rounds: None,
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: vec![],
        remark: String::new(),
        content_sha256: None,
        file_size: 42,
        created_at: now,
        updated_at: now,
    };

    // A row catalogued straight from `canonicalize` still reaches the
    // Inspector as a path the user recognises.
    let summary = DemoSummaryDto::from(demo);
    assert_eq!(
        summary.path,
        r"C:\Users\kael\Desktop\iem-cologne\m3-inferno.dem"
    );
}
