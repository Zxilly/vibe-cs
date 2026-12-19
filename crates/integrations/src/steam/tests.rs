use std::{io::Write, path::PathBuf};

use url::Url;

use super::*;

#[test]
fn validates_history_identifiers() {
    let mut request = MatchHistoryRequest {
        steam_id: "76561198000000000".to_owned(),
        authentication_code: SecretString::new("ABCD-EFGHI-JKLM"),
        known_code: "CSGO-ABCDE-ABCDE-ABCDE-ABCDE-ABCDE".to_owned(),
        maximum_results: 5,
    };
    assert!(request.validate().is_ok());
    let rendered = format!("{request:?}");
    assert!(!rendered.contains("ABCD-EFGHI-JKLM"));
    assert!(!rendered.contains("CSGO-ABCDE"));
    request.known_code = "CSGO-ABCDI-ABCDE-ABCDE-ABCDE-ABCDE".to_owned();
    assert!(request.validate().is_err());
}

#[test]
fn download_rejects_non_valve_hosts() {
    let request = DemoDownloadRequest {
        url: Url::parse("https://evil.example/match.dem.bz2").unwrap(),
        destination: PathBuf::from("match.dem.bz2"),
        maximum_bytes: 1024,
    };
    assert!(request.validate().is_err());
}

#[test]
fn download_accepts_valves_http_only_replay_hosts() {
    let request = DemoDownloadRequest {
        url: Url::parse("http://replay131.valve.net/730/1_2.dem.bz2").unwrap(),
        destination: PathBuf::from("match.dem.bz2"),
        maximum_bytes: 1024,
    };
    assert!(request.validate().is_ok());
}

#[tokio::test]
async fn empty_api_key_returns_not_configured() {
    let client = SteamWebClient::new(SecretString::default()).unwrap();
    let error = client
        .history(MatchHistoryRequest {
            steam_id: "76561198000000000".to_owned(),
            authentication_code: SecretString::new("ABCD-EFGHI-JKLM"),
            known_code: "CSGO-ABCDE-ABCDE-ABCDE-ABCDE-ABCDE".to_owned(),
            maximum_results: 1,
        })
        .await
        .unwrap_err();
    assert!(matches!(error, IntegrationError::NotConfigured { .. }));
}

#[test]
fn decompresses_valid_demo_atomically() {
    use bzip2::{Compression, write::BzEncoder};

    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("match.dem.bz2");
    let mut encoder = BzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(b"PBDEMS2\0abcdefgh").unwrap();
    std::fs::write(&archive, encoder.finish().unwrap()).unwrap();
    let output = root.path().join("match.dem");
    decompress_bz2_archive_with_limits(
        &archive,
        &output,
        DemoDecompressionLimits {
            maximum_archive_bytes: 1024,
            maximum_demo_bytes: 16,
        },
    )
    .unwrap();
    assert_eq!(std::fs::read(output).unwrap(), b"PBDEMS2\0abcdefgh");
}

#[test]
fn decompression_rejects_wrong_magic_without_publishing() {
    use bzip2::{Compression, write::BzEncoder};

    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("bad.dem.bz2");
    let mut encoder = BzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(b"NOTADEMOabcdefgh").unwrap();
    std::fs::write(&archive, encoder.finish().unwrap()).unwrap();
    let output = root.path().join("bad.dem");
    assert!(matches!(
        decompress_bz2_archive_with_limits(&archive, &output, DemoDecompressionLimits::default()),
        Err(IntegrationError::InvalidInput(_))
    ));
    assert!(!output.exists());
}

#[test]
fn sharing_code_decoder_preserves_all_three_identifiers() {
    let mut bytes = [0_u8; 18];
    bytes[0..8].copy_from_slice(&12_345_678_901_234_567_u64.to_le_bytes());
    bytes[8..16].copy_from_slice(&98_765_432_109_876_543_u64.to_le_bytes());
    bytes[16..18].copy_from_slice(&42_123_u16.to_le_bytes());
    let mut digits = Vec::with_capacity(25);
    for _ in 0..25 {
        let mut remainder = 0_u16;
        for byte in bytes.iter_mut().rev() {
            let value = (remainder << 8) | u16::from(*byte);
            *byte = u8::try_from(value / 57).unwrap_or_default();
            remainder = value % 57;
        }
        digits.push(MATCH_SHARING_ALPHABET[usize::from(remainder)] as char);
    }
    let compact = digits.into_iter().collect::<String>();
    let code = format!(
        "CSGO-{}-{}-{}-{}-{}",
        &compact[0..5],
        &compact[5..10],
        &compact[10..15],
        &compact[15..20],
        &compact[20..25]
    );

    let decoded = decode_match_sharing_code(&code).expect("decode sharing code");
    assert_eq!(decoded.match_id, 12_345_678_901_234_567);
    assert_eq!(decoded.outcome_id, 98_765_432_109_876_543);
    assert_eq!(decoded.token, 42_123);
    assert_eq!(decoded.sharing_code, code);
}

#[test]
fn cancelled_decompression_never_publishes_output() {
    use bzip2::{Compression, write::BzEncoder};

    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("cancel.dem.bz2");
    let mut encoder = BzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(b"PBDEMS2\0abcdefgh").unwrap();
    std::fs::write(&archive, encoder.finish().unwrap()).unwrap();
    let output = root.path().join("cancel.dem");
    let cancellation = DownloadCancellation::default();
    cancellation.cancel();

    assert!(matches!(
        decompress_bz2_archive_cancellable(
            &archive,
            &output,
            DemoDecompressionLimits::default(),
            &cancellation,
        ),
        Err(IntegrationError::Cancelled)
    ));
    assert!(!output.exists());
}
