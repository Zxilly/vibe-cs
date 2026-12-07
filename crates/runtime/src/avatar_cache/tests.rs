use std::sync::atomic::{AtomicUsize, Ordering};

use tempfile::TempDir;

use super::*;

const STEAM_ID: &str = "76561198000000001";

fn image(marker: u8) -> SteamAvatarImage {
    SteamAvatarImage {
        bytes: vec![0xff, 0xd8, 0xff, marker],
        mime_type: "image/jpeg",
    }
}

#[tokio::test]
async fn generated_avatar_is_reused() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = AvatarCache::new(temporary.path().join("avatar-cache"));
    let count = AtomicUsize::new(0);
    let first = cache
        .resolve(STEAM_ID, || async {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(image(1))
        })
        .await
        .expect("generate");
    let second = cache
        .resolve(STEAM_ID, || async {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(image(2))
        })
        .await
        .expect("cache hit");

    assert!(!first.cached);
    assert!(second.cached);
    assert_eq!(first.bytes, second.bytes);
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn tampered_avatar_is_removed_and_refetched() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = AvatarCache::new(temporary.path().join("avatar-cache"));
    cache
        .resolve(STEAM_ID, || async { Ok(image(1)) })
        .await
        .expect("generate");
    let (entries, _) = cache.scan_entries().await.expect("entries");
    tokio::fs::write(&entries[0].path, image(9).bytes)
        .await
        .expect("tamper");

    let repaired = cache
        .resolve(STEAM_ID, || async { Ok(image(2)) })
        .await
        .expect("repair");
    assert!(!repaired.cached);
    assert_eq!(repaired.bytes, image(2).bytes);
    assert_eq!(cache.status().await.expect("status").entries, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_requests_share_one_fetch() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = Arc::new(AvatarCache::new(temporary.path().join("avatar-cache")));
    let count = Arc::new(AtomicUsize::new(0));
    let first_cache = Arc::clone(&cache);
    let first_count = Arc::clone(&count);
    let first = tokio::spawn(async move {
        first_cache
            .resolve(STEAM_ID, || async move {
                first_count.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                Ok(image(1))
            })
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let second_cache = Arc::clone(&cache);
    let second_count = Arc::clone(&count);
    let second = tokio::spawn(async move {
        second_cache
            .resolve(STEAM_ID, || async move {
                second_count.fetch_add(1, Ordering::SeqCst);
                Ok(image(2))
            })
            .await
    });

    let first = first.await.expect("first task").expect("first avatar");
    let second = second.await.expect("second task").expect("second avatar");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(!first.cached);
    assert!(second.cached);
}

#[tokio::test]
async fn limits_status_and_cleanup_are_enforced() {
    let temporary = TempDir::new().expect("temp dir");
    let cache = AvatarCache::new(temporary.path().join("avatar-cache"));
    let oversized = SteamAvatarImage {
        bytes: vec![0xff; MAXIMUM_STEAM_AVATAR_BYTES + 1],
        mime_type: "image/jpeg",
    };
    assert!(
        cache
            .resolve(STEAM_ID, || async { Ok(oversized) })
            .await
            .is_err()
    );
    cache
        .resolve(STEAM_ID, || async { Ok(image(1)) })
        .await
        .expect("valid avatar");
    let status = cache.status().await.expect("status");
    assert_eq!(status.entries, 1);
    assert!(status.bytes > 0);
    let cleanup = cache.clear().await.expect("cleanup");
    assert_eq!(cleanup.removed_entries, 1);
    assert!(cleanup.scan_complete);
    assert_eq!(cache.status().await.expect("empty").entries, 0);
}
