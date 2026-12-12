use super::*;

#[tokio::test]
async fn canceled_request_keeps_disk_locked_until_blocking_io_completes() {
    let temporary = TempDir::new().unwrap();
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let disk = cache.lock_disk().await;
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let request = tokio::spawn(async move {
        disk.run("test", move |_| {
            started.send(()).unwrap();
            wait.recv().unwrap();
            Ok(())
        })
        .await
    });
    ready.await.unwrap();
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert!(cache.disk.try_lock().is_err());
    release.send(()).unwrap();
    cache.status().await.unwrap();
}

#[tokio::test]
async fn pruning_retains_the_protected_entry_and_leaves_unmanaged_files_alone() {
    let temporary = TempDir::new().unwrap();
    let root = temporary.path();
    let cache = ReplayCache::new(root.to_owned());
    let protected = format!("{:064x}.arpl", 0);
    fs::write(root.join(&protected), b"current").unwrap();
    fs::write(root.join("sentinel"), b"unmanaged").unwrap();
    let limit = cache.status().await.unwrap().maximum_entries;
    for i in 1..=limit + 2 {
        fs::write(root.join(format!("{i:064x}.mpk")), b"old").unwrap();
    }
    cache
        .lock_disk()
        .await
        .run("prune", move |dir| disk::prune(dir, OsStr::new(&protected)))
        .await
        .unwrap();
    assert_eq!(cache.status().await.unwrap().entries, limit);
    assert_eq!(
        fs::read(root.join(format!("{:064x}.arpl", 0))).unwrap(),
        b"current"
    );
    assert_eq!(fs::read(root.join("sentinel")).unwrap(), b"unmanaged");
}

#[tokio::test]
async fn clear_rejects_invalid_managed_entries_without_recursive_deletion() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let invalid_name = format!("{}.{CACHE_FILE_EXTENSION}", "b".repeat(64));
    let invalid = temporary.path().join("replay-cache").join(&invalid_name);
    fs::create_dir(&invalid).expect("invalid directory fixture");
    fs::write(invalid.join("sentinel.txt"), b"outside managed files").expect("sentinel fixture");

    let cleanup = cache.clear().await.expect("bounded clear");

    assert_eq!(cleanup.removed_entries, 0);
    assert_eq!(cleanup.failed_entries, 1);
    assert_eq!(
        fs::read(invalid.join("sentinel.txt")).expect("sentinel remains"),
        b"outside managed files"
    );
}

#[tokio::test]
async fn an_ambient_ancestor_swap_is_rejected_before_cache_access() {
    let temporary = TempDir::new().expect("temp dir");
    let data = temporary.path().join("data");
    let root = data.join("replay-cache");
    let cache = ReplayCache::new(root.clone());
    let displaced = temporary.path().join("bound-data");
    if fs::rename(&data, &displaced).is_err() {
        // Some Windows filesystem policies deny renaming an open directory.
        // That denial itself prevents the tested ancestor/root swap.
        return;
    }
    fs::create_dir_all(&root).expect("replacement root");
    let sentinel = root.join("sentinel.txt");
    fs::write(&sentinel, b"replacement").expect("replacement sentinel");

    let error = cache.status().await.expect_err("identity swap must fail");

    assert!(error.to_string().contains("identity changed"));
    assert_eq!(
        fs::read(sentinel).expect("sentinel remains"),
        b"replacement"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn clear_does_not_follow_a_managed_symlink_to_an_external_sentinel() {
    use std::os::unix::fs::symlink;

    let temporary = TempDir::new().expect("temp dir");
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let sentinel = temporary.path().join("external-sentinel.txt");
    fs::write(&sentinel, b"external").expect("sentinel fixture");
    let link = temporary
        .path()
        .join("replay-cache")
        .join(format!("{}.{CACHE_FILE_EXTENSION}", "c".repeat(64)));
    symlink(&sentinel, &link).expect("symlink fixture");

    let cleanup = cache.clear().await.expect("bounded clear");

    assert_eq!(cleanup.removed_entries, 0);
    assert_eq!(cleanup.failed_entries, 1);
    assert_eq!(fs::read(sentinel).expect("sentinel remains"), b"external");
    assert!(fs::symlink_metadata(link).is_ok());
}

#[cfg(windows)]
#[tokio::test]
async fn clear_does_not_follow_a_managed_junction_to_an_external_sentinel() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = ReplayCache::new(temporary.path().join("replay-cache"));
    let external = temporary.path().join("external");
    fs::create_dir(&external).expect("external directory");
    let sentinel = external.join("sentinel.txt");
    fs::write(&sentinel, b"external").expect("sentinel fixture");
    let junction = temporary
        .path()
        .join("replay-cache")
        .join(format!("{}.{CACHE_FILE_EXTENSION}", "c".repeat(64)));
    let status = std::process::Command::new("cmd")
        .args([
            "/d",
            "/c",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &external.to_string_lossy(),
        ])
        .status()
        .expect("invoke mklink");
    if !status.success() {
        // Locked-down runners can forbid creating reparse points. Runtime
        // protection still rejects FILE_ATTRIBUTE_REPARSE_POINT entries.
        return;
    }

    let cleanup = cache.clear().await.expect("bounded clear");

    assert_eq!(cleanup.removed_entries, 0);
    assert_eq!(cleanup.failed_entries, 1);
    assert_eq!(fs::read(sentinel).expect("sentinel remains"), b"external");
    assert!(fs::symlink_metadata(junction).is_ok());
}
