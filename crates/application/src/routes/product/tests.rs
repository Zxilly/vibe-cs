use super::*;

#[test]
fn update_urls_require_public_https_without_credentials() {
    assert!(
        validate_public_https_url("https://updates.example.com/manifest.json", "manifest").is_ok()
    );
    for invalid in [
        "http://updates.example.com/manifest.json",
        "https://localhost/manifest.json",
        "https://127.0.0.1/manifest.json",
        "https://user:secret@updates.example.com/manifest.json",
        "https://updates.example.com/manifest.json?token=secret",
        "https://updates.example.com:8443/manifest.json",
        "https://updates.example.com/manifest.json#fragment",
    ] {
        assert!(
            validate_public_https_url(invalid, "manifest").is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn public_ip_filter_rejects_non_global_ranges() {
    for rejected in [
        "0.1.2.3",
        "10.0.0.1",
        "100.64.0.1",
        "100.127.255.254",
        "127.0.0.1",
        "169.254.1.1",
        "172.16.0.1",
        "192.0.0.9",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.1.1",
        "198.18.0.1",
        "198.19.255.254",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::1",
        "::ffff:127.0.0.1",
        "::ffff:100.64.0.1",
        "2001:db8::1",
    ] {
        assert!(
            !is_public_ip(rejected.parse().expect("IP address")),
            "{rejected}"
        );
    }
    for accepted in ["1.1.1.1", "8.8.8.8", "100.128.0.1", "2606:4700:4700::1111"] {
        assert!(
            is_public_ip(accepted.parse().expect("IP address")),
            "{accepted}"
        );
    }
}

#[tokio::test]
async fn concurrent_diagnostic_publication_never_overwrites() {
    let directory = tempfile::tempdir().expect("diagnostic directory");
    let created_at = Utc::now();
    let first_id = Uuid::new_v4();
    let second_id = Uuid::new_v4();
    let (first, second) = tokio::join!(
        publish_diagnostic(directory.path(), created_at, first_id, b"first"),
        publish_diagnostic(directory.path(), created_at, second_id, b"second"),
    );
    let first = first.expect("first diagnostic");
    let second = second.expect("second diagnostic");
    assert_ne!(first, second);
    assert_eq!(std::fs::read(first).expect("first bytes"), b"first");
    assert_eq!(std::fs::read(second).expect("second bytes"), b"second");

    let collision_id = Uuid::new_v4();
    let (first, second) = tokio::join!(
        publish_diagnostic(directory.path(), created_at, collision_id, b"winner one"),
        publish_diagnostic(directory.path(), created_at, collision_id, b"winner two"),
    );
    assert_ne!(first.is_ok(), second.is_ok());
    let published = first.or(second).expect("one collision winner");
    let bytes = std::fs::read(published).expect("winner bytes");
    assert!(bytes == b"winner one" || bytes == b"winner two");
}
