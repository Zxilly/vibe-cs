use std::fs;

use source2_demo::proto::{CDemoFileInfo, EDemoCommands, Message};
use source2_demo::writer::write_demo_message;
use tempfile::TempDir;
use vibe_cs_cosmetics::{
    CosmeticPatch, CosmeticTarget, CosmeticValues, LimitKind, RewriteError, RewriteLimits,
    RewriteRequest, StablePlayerIdentity, rewrite_demo,
};

const STEAM_ID_BASE: u64 = 76_561_197_960_265_728;

fn request() -> RewriteRequest {
    let account_id = 777;
    RewriteRequest {
        patches: vec![CosmeticPatch {
            target: CosmeticTarget {
                owner: StablePlayerIdentity::new(STEAM_ID_BASE + u64::from(account_id), account_id)
                    .unwrap(),
                item_definition_index: Some(7),
            },
            values: CosmeticValues {
                paint_kit: Some(711),
                ..CosmeticValues::default()
            },
        }],
    }
}

fn synthetic_demo(extra_messages: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"PBDEMS2\0");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&[0_u8; 4]);
    let playback_ticks = i32::try_from(extra_messages).unwrap();
    let file_info = CDemoFileInfo {
        playback_ticks: Some(playback_ticks),
        ..CDemoFileInfo::default()
    };
    write_demo_message(
        &mut bytes,
        EDemoCommands::DemFileInfo,
        0,
        &file_info.encode_to_vec(),
    )
    .unwrap();
    for tick in 0..extra_messages {
        write_demo_message(
            &mut bytes,
            EDemoCommands::DemSyncTick,
            u32::try_from(tick).unwrap(),
            &[],
        )
        .unwrap();
    }
    write_demo_message(
        &mut bytes,
        EDemoCommands::DemStop,
        u32::try_from(extra_messages).unwrap(),
        &[],
    )
    .unwrap();
    bytes
}

fn fixture_paths(temp: &TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    (
        temp.path().join("input.dem"),
        temp.path().join("output.dem"),
    )
}

fn staging_files(temp: &TempDir) -> Vec<String> {
    fs::read_dir(temp.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            name.starts_with(".vibe-cs-cosmetics-")
                && std::path::Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
        })
        .collect()
}

#[test]
fn input_output_and_message_limits_are_enforced() {
    let temp = TempDir::new().unwrap();
    let (input, output) = fixture_paths(&temp);
    let source = synthetic_demo(20);
    fs::write(&input, &source).unwrap();

    let input_limits = RewriteLimits {
        max_input_bytes: u64::try_from(source.len()).unwrap() - 1,
        ..RewriteLimits::default()
    };
    let input_error = rewrite_demo(&input, &output, &request(), &input_limits).unwrap_err();
    assert!(matches!(
        input_error,
        RewriteError::LimitExceeded {
            kind: LimitKind::InputBytes,
            ..
        }
    ));

    let message_limits = RewriteLimits {
        max_demo_messages: 2,
        ..RewriteLimits::default()
    };
    let message_error = rewrite_demo(&input, &output, &request(), &message_limits).unwrap_err();
    assert!(matches!(
        message_error,
        RewriteError::LimitExceeded {
            kind: LimitKind::DemoMessages,
            ..
        }
    ));

    let output_limits = RewriteLimits {
        max_output_bytes: 32,
        ..RewriteLimits::default()
    };
    let output_error = rewrite_demo(&input, &output, &request(), &output_limits).unwrap_err();
    assert!(matches!(
        output_error,
        RewriteError::LimitExceeded {
            kind: LimitKind::OutputBytes,
            ..
        }
    ));
    assert!(!output.exists());
    assert_eq!(staging_files(&temp), [] as [std::string::String; 0]);
}

#[test]
fn malformed_magic_and_envelope_are_rejected_before_staging() {
    let temp = TempDir::new().unwrap();
    let (input, output) = fixture_paths(&temp);
    fs::write(&input, b"NOTDEMO!12345678").unwrap();
    let magic_error =
        rewrite_demo(&input, &output, &request(), &RewriteLimits::default()).unwrap_err();
    assert!(matches!(magic_error, RewriteError::InvalidMagic { .. }));

    let mut truncated = synthetic_demo(0);
    truncated.push(0x80);
    fs::write(&input, truncated).unwrap();
    let envelope_error =
        rewrite_demo(&input, &output, &request(), &RewriteLimits::default()).unwrap_err();
    assert!(matches!(
        envelope_error,
        RewriteError::MalformedEnvelope { .. }
    ));
    assert_eq!(staging_files(&temp), [] as [std::string::String; 0]);
}

#[test]
fn existing_output_is_never_overwritten() {
    let temp = TempDir::new().unwrap();
    let (input, output) = fixture_paths(&temp);
    fs::write(&input, synthetic_demo(0)).unwrap();
    fs::write(&output, b"keep me").unwrap();

    let error = rewrite_demo(&input, &output, &request(), &RewriteLimits::default()).unwrap_err();

    assert!(matches!(error, RewriteError::OutputAlreadyExists { .. }));
    assert_eq!(fs::read(&output).unwrap(), b"keep me");
}

#[test]
fn production_writer_returns_no_match_instead_of_claiming_success() {
    let temp = TempDir::new().unwrap();
    let (input, output) = fixture_paths(&temp);
    fs::write(&input, synthetic_demo(0)).unwrap();

    let error = rewrite_demo(&input, &output, &request(), &RewriteLimits::default()).unwrap_err();

    assert!(matches!(error, RewriteError::NoMatchingFields));
    assert!(!output.exists());
    assert_eq!(staging_files(&temp), [] as [std::string::String; 0]);
}
