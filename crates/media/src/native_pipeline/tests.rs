use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use super::job::NativeJob;
use super::*;
use crate::{build_audio_extraction_plan, native_probe_media};

#[test]
fn converts_generated_audio_extraction_to_a_native_job() {
    let command = CommandSpec::default().args([
        "-hide_banner",
        "-nostdin",
        "-y",
        "-i",
        "source.wav",
        "-map",
        "0:a:0",
        "-vn",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-progress",
        "pipe:1",
        "-stats_period",
        "0.25",
        "output.m4a",
    ]);
    let job = NativeJob::from_command(&command, Path::new("output.m4a")).unwrap();
    assert_eq!(job.inputs.len(), 1);
    assert_eq!(job.maps, ["0:a:0"]);
    assert_eq!(job.audio_codec.as_deref(), Some("aac"));
    assert!(job.disable_video);
}

#[test]
fn rejects_options_outside_the_generated_native_contract() {
    let command = CommandSpec::default().args(["-i", "source.mp4", "-shell", "bad", "out.mp4"]);
    assert!(NativeJob::from_command(&command, Path::new("out.mp4")).is_err());
}

#[tokio::test]
async fn extracts_audio_in_process_and_publishes_a_valid_m4a() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.wav");
    let output = directory.path().join("audio.m4a");
    write_test_wav(&source);

    let cancellation = ProcessCancellation::default();
    let plan = build_audio_extraction_plan(&source, &output, 0.5).unwrap();
    execute_native_filter_plan(&plan, &cancellation)
        .await
        .unwrap();

    let probe = native_probe_media(&output, &cancellation).unwrap();
    assert!(probe.streams.iter().any(|stream| stream.kind == "audio"));
    assert!(std::fs::metadata(output).unwrap().len() > 128);
}

#[tokio::test]
async fn failed_primary_codec_retries_the_native_software_plan() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.wav");
    let output = directory.path().join("audio.m4a");
    write_test_wav(&source);
    let mut plan = build_audio_extraction_plan(&source, &output, 0.5).unwrap();
    let fallback = plan.command.clone();
    let codec = plan
        .command
        .args
        .iter()
        .position(|value| value == "aac")
        .unwrap();
    plan.command.args[codec] = "definitely_missing_encoder".into();
    plan.fallback_command = Some(fallback);

    execute_native_filter_plan(&plan, &ProcessCancellation::default())
        .await
        .unwrap();
    assert!(output.is_file());
}

#[tokio::test]
async fn destination_created_during_render_is_never_overwritten() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.wav");
    let output = directory.path().join("audio.m4a");
    write_test_wav(&source);
    let plan = build_audio_extraction_plan(&source, &output, 0.5).unwrap();
    let created = Arc::new(AtomicBool::new(false));
    let output_for_callback = output.clone();
    let created_for_callback = Arc::clone(&created);
    let error = execute_native_filter_plan_with_progress(
        &plan,
        &ProcessCancellation::default(),
        Arc::new(move |_| {
            if !created_for_callback.swap(true, Ordering::SeqCst) {
                std::fs::write(&output_for_callback, b"racing writer").unwrap();
            }
        }),
    )
    .await
    .expect_err("racing destination must win without overwrite");
    assert!(matches!(error, MediaError::OutputExists(_)));
    assert_eq!(std::fs::read(output).unwrap(), b"racing writer");
    assert!(!plan.temporary_output.exists());
}

fn write_test_wav(source: &Path) {
    let sample_count = 4_000_u32;
    let data_size = sample_count * 2;
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36 + data_size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&8_000_u32.to_le_bytes());
    wav.extend_from_slice(&16_000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    for sample in 0..sample_count {
        let value = if sample % 32 < 16 {
            12_000_i16
        } else {
            -12_000_i16
        };
        wav.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(source, wav).unwrap();
}
