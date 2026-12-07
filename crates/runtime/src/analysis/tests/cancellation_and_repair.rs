use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use chrono::Utc;
use uuid::Uuid;
use vibe_cs_application::{AnalysisCancellation, AnalysisPort};
use vibe_cs_demo::{DemoError, ParseCancellation};
use vibe_cs_domain::{DemoRecord, DemoStatus, DomainError, MatchAnalysis};

use super::super::{
    RuntimeAnalysisPort,
    execution::{
        ANALYSIS_TIMEOUT, await_in_process_analysis, run_cancellable_demo_task,
        run_cancellable_repair_task, should_attempt_terminal_tail_recovery,
    },
    map_demo_error,
};
use super::CountingAnalysisProgress;

#[test]
fn demo_errors_map_to_stable_domain_categories() {
    assert!(matches!(
        map_demo_error(DemoError::NotFound(PathBuf::from("missing.dem"))),
        DomainError::NotFound(_)
    ));
    assert!(matches!(
        map_demo_error(DemoError::InvalidMagic),
        DomainError::InvalidInput(_)
    ));
    assert!(matches!(
        map_demo_error(DemoError::ParserResourceLimit {
            resource: "game events".to_owned(),
            limit: 500_000,
            actual: 500_001,
        }),
        DomainError::InvalidInput(message)
            if message.starts_with("demo parser resource limit exceeded")
    ));
    assert!(matches!(
        map_demo_error(DemoError::Unavailable {
            capability: "replay",
            reason: "coordinates are absent".to_owned(),
        }),
        DomainError::DependencyUnavailable(_)
    ));
    assert!(matches!(
        map_demo_error(DemoError::ParserPanicked),
        DomainError::Internal(_)
    ));
}

#[test]
fn production_analysis_budget_covers_large_real_demos() {
    assert!(ANALYSIS_TIMEOUT >= Duration::from_mins(10));
}

#[test]
fn terminal_tail_recovery_is_only_considered_for_parser_failures() {
    assert!(should_attempt_terminal_tail_recovery(
        &DomainError::InvalidInput("demo parser failed: unexpected EOF".to_owned())
    ));
    assert!(!should_attempt_terminal_tail_recovery(
        &DomainError::Conflict("demo worker exceeded 720 seconds and was terminated".to_owned())
    ));
    assert!(!should_attempt_terminal_tail_recovery(
        &DomainError::InvalidInput("invalid Source 2 demo magic".to_owned())
    ));
    assert!(!should_attempt_terminal_tail_recovery(
        &DomainError::Internal("demo parser panicked while handling malformed input".to_owned())
    ));
}

#[tokio::test]
async fn timeout_cancels_in_process_analysis() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let port = RuntimeAnalysisPort::new(
        storage,
        PathBuf::from("unused"),
        PathBuf::from("unused-cache"),
    )
    .with_timeout(Duration::ZERO);
    assert_eq!(port.timeout, Duration::ZERO);
}

#[tokio::test]
async fn analysis_resource_gate_allows_only_one_heavy_worker() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let port = RuntimeAnalysisPort::new(
        storage,
        PathBuf::from("unused"),
        PathBuf::from("unused-cache"),
    );
    let first = port
        .acquire_analysis_permit(&AnalysisCancellation::default())
        .await
        .expect("first permit");
    let second_port = port.clone();
    let mut second = tokio::spawn(async move {
        second_port
            .acquire_analysis_permit(&AnalysisCancellation::default())
            .await
            .expect("second permit")
    });

    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut second)
            .await
            .is_err(),
        "a second high-memory parser must wait for the first one"
    );
    drop(first);
    let _second_permit = tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second permit should become available")
        .expect("permit task");
}

#[tokio::test]
async fn cancelling_while_queued_does_not_start_a_heavy_worker() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let port = RuntimeAnalysisPort::new(
        storage,
        PathBuf::from("unused"),
        PathBuf::from("unused-cache"),
    );
    let _blocker = port
        .acquire_analysis_permit(&AnalysisCancellation::default())
        .await
        .expect("occupy gate");
    let (cancellation_source, cancellation) = AnalysisCancellation::channel();
    let progress = Arc::new(CountingAnalysisProgress::default());
    let task_port = port.clone();
    let task_progress = Arc::clone(&progress);
    let task = tokio::spawn(async move {
        task_port
            .analyze(
                DemoRecord {
                    id: Uuid::new_v4(),
                    path: "C:/unused/queued.dem".to_owned(),
                    file_name: "queued.dem".to_owned(),
                    display_name: "Queued".to_owned(),
                    source: "test".to_owned(),
                    status: DemoStatus::Analyzing,
                    map_name: None,
                    match_date: None,
                    duration_seconds: None,
                    total_rounds: None,
                    team_a_name: None,
                    team_b_name: None,
                    team_a_score: None,
                    team_b_score: None,
                    player_names: Vec::new(),
                    remark: String::new(),
                    content_sha256: Some("a".repeat(64)),
                    file_size: 512,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                },
                task_progress,
                cancellation,
            )
            .await
    });
    tokio::task::yield_now().await;

    cancellation_source.cancel();
    let error = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("queued cancellation")
        .expect("analysis task")
        .expect_err("queued analysis must be cancelled");

    assert!(error.to_string().contains("cancelled"));
    assert_eq!(progress.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cancelling_a_blocking_demo_task_waits_until_the_operation_stops() {
    let (source, cancellation) = AnalysisCancellation::channel();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let stopped_by_task = Arc::clone(&stopped);
    let task = tokio::spawn(async move {
        run_cancellable_demo_task(cancellation, "fixture", move |parse_cancellation| {
            let _ = entered_tx.send(());
            while !parse_cancellation.is_cancelled() {
                std::thread::yield_now();
            }
            stopped_by_task.store(true, Ordering::SeqCst);
            Err::<(), _>(DemoError::Cancelled)
        })
        .await
    });
    entered_rx.await.expect("blocking task entered");

    source.cancel();
    let error = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("blocking task stopped")
        .expect("join blocking bridge")
        .expect_err("cancelled blocking task");

    assert!(error.to_string().contains("cancelled"));
    assert!(stopped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn cancelling_in_process_analysis_waits_for_the_parser_future_to_stop() {
    let (source, cancellation) = AnalysisCancellation::channel();
    let parse_cancellation = ParseCancellation::default();
    let observed_cancellation = parse_cancellation.clone();
    let stopped = Arc::new(AtomicBool::new(false));
    let stopped_by_parser = Arc::clone(&stopped);
    let parsing = async move {
        while !observed_cancellation.is_cancelled() {
            tokio::task::yield_now().await;
        }
        stopped_by_parser.store(true, Ordering::SeqCst);
        Err::<MatchAnalysis, _>(DemoError::Cancelled)
    };
    let task = tokio::spawn(await_in_process_analysis(
        cancellation,
        parse_cancellation,
        Duration::from_secs(30),
        parsing,
    ));
    tokio::task::yield_now().await;

    source.cancel();
    let error = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("in-process parser stopped")
        .expect("parser bridge")
        .expect_err("parser cancelled");

    assert!(error.to_string().contains("cancelled"));
    assert!(stopped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn cancelling_repair_waits_for_blocking_exit_before_cleaning_the_copy() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repair_path = directory.path().join("repair.dem");
    let operation_path = repair_path.clone();
    let (source, cancellation) = AnalysisCancellation::channel();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (allow_exit_tx, allow_exit_rx) = std::sync::mpsc::channel();
    let task = tokio::spawn(run_cancellable_repair_task(
        cancellation,
        repair_path.clone(),
        move |parse_cancellation| {
            std::fs::write(&operation_path, b"partial repair").unwrap();
            let _ = entered_tx.send(());
            while !parse_cancellation.is_cancelled() {
                std::thread::yield_now();
            }
            allow_exit_rx.recv().unwrap();
            Err::<(), _>(DemoError::Cancelled)
        },
    ));
    entered_rx.await.expect("repair entered");

    source.cancel();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        !task.is_finished(),
        "repair cancellation detached blocking work"
    );
    assert!(repair_path.exists());
    allow_exit_tx.send(()).unwrap();
    let error = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("repair stopped")
        .expect("repair bridge")
        .expect_err("repair cancelled");

    assert!(error.to_string().contains("cancelled"));
    assert!(
        !repair_path.exists(),
        "repair copy must be removed after exit"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn cancelling_repair_surfaces_a_locked_copy_as_cleanup_debt() {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;

    let directory = tempfile::tempdir().unwrap();
    let repair_path = directory.path().join("locked-repair.dem");
    let operation_path = repair_path.clone();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (source, cancellation) = AnalysisCancellation::channel();
    let task = tokio::spawn(run_cancellable_repair_task(
        cancellation,
        repair_path.clone(),
        move |_parse_cancellation| {
            std::fs::write(&operation_path, b"partial repair").unwrap();
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok::<_, DemoError>(())
        },
    ));
    entered_rx.await.expect("repair entered");
    let deletion_blocker = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&repair_path)
        .expect("lock repair copy against deletion");

    source.cancel();
    release_tx.send(()).unwrap();
    let error = task
        .await
        .expect("repair bridge")
        .expect_err("locked repair cleanup must be explicit");

    assert!(matches!(error, DomainError::CleanupFailed(_)));
    assert!(repair_path.exists());
    drop(deletion_blocker);
    std::fs::remove_file(repair_path).expect("test cleanup");
}

#[tokio::test]
async fn panicking_repair_still_cleans_its_exact_copy_and_reports_cleanup_uncertainty() {
    let directory = tempfile::tempdir().unwrap();
    let repair_path = directory.path().join("panicking-repair.dem");
    let operation_path = repair_path.clone();

    let error = run_cancellable_repair_task(
        AnalysisCancellation::default(),
        repair_path.clone(),
        move |_parse_cancellation| -> Result<(), DemoError> {
            std::fs::write(&operation_path, b"partial repair").unwrap();
            panic!("repair panic fixture")
        },
    )
    .await
    .expect_err("repair panic must not look like an ordinary parser error");

    assert!(matches!(error, DomainError::CleanupFailed(_)));
    assert!(
        !repair_path.exists(),
        "repair panic path must still be cleaned"
    );
}
