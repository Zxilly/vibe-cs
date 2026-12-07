use std::future::Future;

use vibe_cs_domain::{DemoQuery, DemoStatus};

use super::*;

async fn wait_for(mut condition: impl FnMut() -> std::pin::Pin<Box<dyn Future<Output = bool>>>) {
    for _ in 0..30 {
        if condition().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("condition was not reached before timeout");
}

#[tokio::test]
async fn watcher_imports_changes_marks_missing_and_restores() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let watcher = RuntimeDemoWatchPort::start(
        storage.clone(),
        EventHub::default(),
        vec![directory.path().to_string_lossy().into_owned()],
    )
    .await;
    assert!(watcher.status().await.running);

    let demo = directory.path().join("watched.dem");
    std::fs::write(&demo, b"PBDEMS2\0version1").expect("write demo");
    wait_for(|| {
        let storage = storage.clone();
        Box::pin(async move {
            storage
                .list_demos(DemoQuery::default())
                .await
                .is_ok_and(|page| page.total == 1)
        })
    })
    .await;
    let record = storage
        .list_demos(DemoQuery::default())
        .await
        .expect("demos")
        .items
        .remove(0);
    let unchanged = watcher.rescan().await.expect("unchanged rescan");
    assert_eq!(unchanged.imported, 0);
    assert_eq!(unchanged.updated, 0);
    assert_eq!(
        storage
            .get_demo(record.id)
            .await
            .expect("demo")
            .expect("record")
            .updated_at,
        record.updated_at
    );
    storage
        .set_demo_status(record.id, DemoStatus::Ready)
        .await
        .expect("ready");

    std::fs::write(&demo, b"NOTADEMOinvalid!").expect("write invalid replacement");
    wait_for(|| {
        let storage = storage.clone();
        Box::pin(async move {
            storage
                .get_demo(record.id)
                .await
                .ok()
                .flatten()
                .is_some_and(|demo| demo.status == DemoStatus::Failed)
        })
    })
    .await;
    std::fs::write(&demo, b"PBDEMS2\0version2").expect("write valid replacement");
    wait_for(|| {
        let storage = storage.clone();
        Box::pin(async move {
            storage
                .get_demo(record.id)
                .await
                .ok()
                .flatten()
                .is_some_and(|demo| demo.status == DemoStatus::Discovered)
        })
    })
    .await;
    let mut summarized = storage
        .get_demo(record.id)
        .await
        .expect("demo")
        .expect("record");
    summarized.status = DemoStatus::Ready;
    summarized.player_names = vec!["FalleN".to_owned(), "m0NESY".to_owned()];
    storage.put_demo(summarized).await.expect("ready summary");

    std::fs::remove_file(&demo).expect("remove demo");
    wait_for(|| {
        let storage = storage.clone();
        Box::pin(async move {
            storage
                .get_demo(record.id)
                .await
                .ok()
                .flatten()
                .is_some_and(|demo| demo.status == DemoStatus::Missing)
        })
    })
    .await;

    std::fs::write(&demo, b"PBDEMS2\0version2").expect("restore demo");
    wait_for(|| {
        let storage = storage.clone();
        Box::pin(async move {
            storage
                .get_demo(record.id)
                .await
                .ok()
                .flatten()
                .is_some_and(|demo| demo.status == DemoStatus::Discovered)
        })
    })
    .await;
    assert_eq!(
        storage
            .get_demo(record.id)
            .await
            .expect("demo")
            .expect("record")
            .player_names,
        vec!["FalleN", "m0NESY"]
    );
}

#[tokio::test]
async fn hot_reload_switches_watched_directories_and_rejects_files() {
    let first = tempfile::tempdir().expect("first directory");
    let second = tempfile::tempdir().expect("second directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let watcher = RuntimeDemoWatchPort::start(
        storage.clone(),
        EventHub::default(),
        vec![first.path().to_string_lossy().into_owned()],
    )
    .await;
    let status = watcher
        .reconfigure(vec![second.path().to_string_lossy().into_owned()])
        .await
        .expect("reconfigure");
    assert_eq!(status.roots[0].state, "watching");

    std::fs::write(first.path().join("ignored.dem"), b"PBDEMS2\0ignored!")
        .expect("write ignored demo");
    std::fs::write(second.path().join("accepted.dem"), b"PBDEMS2\0accepted")
        .expect("write accepted demo");
    wait_for(|| {
        let storage = storage.clone();
        Box::pin(async move {
            storage
                .list_demos(DemoQuery::default())
                .await
                .is_ok_and(|page| page.total == 1)
        })
    })
    .await;
    assert!(
        storage
            .list_demos(DemoQuery::default())
            .await
            .expect("demos")
            .items[0]
            .path
            .contains("accepted.dem")
    );

    let file_root = second.path().join("accepted.dem");
    let status = watcher
        .reconfigure(vec![file_root.to_string_lossy().into_owned()])
        .await
        .expect("file root status");
    assert_eq!(status.roots[0].state, "rejected");
    assert!(!status.running);
}

#[tokio::test]
async fn deleting_and_recreating_a_watch_root_reconciles_records() {
    let parent = tempfile::tempdir().expect("temporary parent");
    let root = parent.path().join("watched");
    std::fs::create_dir(&root).expect("watch root");
    let path = root.join("match.dem");
    std::fs::write(&path, b"PBDEMS2\0rootdemo").expect("demo");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let watcher = RuntimeDemoWatchPort::start(
        storage.clone(),
        EventHub::default(),
        vec![root.to_string_lossy().into_owned()],
    )
    .await;
    let record = storage
        .list_demos(DemoQuery::default())
        .await
        .expect("demos")
        .items
        .remove(0);
    storage
        .set_demo_status(record.id, DemoStatus::Ready)
        .await
        .expect("ready");

    std::fs::remove_file(&path).expect("remove demo");
    std::fs::remove_dir(&root).expect("remove root");
    let status = watcher.rescan().await.expect("scan missing root");
    assert_eq!(status.roots[0].state, "missing");
    assert_eq!(
        storage
            .get_demo(record.id)
            .await
            .expect("demo")
            .expect("record")
            .status,
        DemoStatus::Missing
    );

    std::fs::write(&root, b"not a directory").expect("replace root with file");
    let status = watcher.rescan().await.expect("scan rejected root");
    assert_eq!(status.roots[0].state, "rejected");
    std::fs::remove_file(&root).expect("remove replacement file");
    std::fs::create_dir(&root).expect("restore root");
    std::fs::write(&path, b"PBDEMS2\0rootdemo").expect("restore demo");
    let status = watcher.rescan().await.expect("scan restored root");
    assert_eq!(status.roots[0].state, "watching");
    assert_eq!(
        storage
            .get_demo(record.id)
            .await
            .expect("demo")
            .expect("record")
            .status,
        DemoStatus::Discovered
    );
}

#[tokio::test]
async fn dropping_the_manager_stops_the_actor() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let watcher = RuntimeDemoWatchPort::start(
        storage,
        EventHub::default(),
        vec![directory.path().to_string_lossy().into_owned()],
    )
    .await;
    let status = Arc::clone(&watcher.status);
    drop(watcher);
    for _ in 0..20 {
        if !status.read().await.running {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("watch actor did not shut down");
}
