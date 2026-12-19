use super::*;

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
