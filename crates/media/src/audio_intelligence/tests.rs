use std::{f32::consts::PI, path::Path};

use vibe_cs_domain::{
    AudioAnalysisOptions, AudioBeat, BeatAlignmentClip, BeatAlignmentOptions, BeatAlignmentRequest,
};

use super::*;

fn write_click_track(path: &Path, bpm: f64, duration_seconds: u32) {
    const RATE: u32 = 44_100;
    let sample_count = RATE * duration_seconds;
    let beat_samples = (60.0 * f64::from(RATE) / bpm).round() as u32;
    let click_samples = RATE / 80;
    let mut pcm = Vec::with_capacity(sample_count as usize * 2);
    for index in 0..sample_count {
        let beat_offset = index % beat_samples;
        let sample = if beat_offset < click_samples {
            let envelope = 1.0 - beat_offset as f32 / click_samples as f32;
            let phase = 2.0 * PI * 1_500.0 * index as f32 / RATE as f32;
            (phase.sin() * envelope * 0.9 * f32::from(i16::MAX)) as i16
        } else {
            0
        };
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    let data_size = u32::try_from(pcm.len()).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36 + data_size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    wav.extend_from_slice(&pcm);
    std::fs::write(path, wav).unwrap();
}

fn beat(index: usize, time_seconds: f64, strength: f32) -> AudioBeat {
    AudioBeat {
        index,
        time_seconds,
        strength,
        phrase_position: u8::try_from(index % 4 + 1).unwrap(),
    }
}

#[test]
fn alignment_is_deterministic_advisory_and_bounded() {
    let request = BeatAlignmentRequest {
        beats: (0..20)
            .map(|index| {
                beat(
                    index,
                    index as f64 * 0.5,
                    if index % 4 == 0 { 1.0 } else { 0.4 },
                )
            })
            .collect(),
        clips: vec![
            BeatAlignmentClip {
                clip_id: "opening".to_owned(),
                source_duration_seconds: 2.1,
                minimum_duration_seconds: None,
                maximum_duration_seconds: None,
                preferred_beats: Some(4),
            },
            BeatAlignmentClip {
                clip_id: "action".to_owned(),
                source_duration_seconds: 1.1,
                minimum_duration_seconds: Some(0.9),
                maximum_duration_seconds: Some(1.6),
                preferred_beats: Some(2),
            },
        ],
        options: BeatAlignmentOptions::default(),
    };
    let first = plan_clip_alignment(&request).unwrap();
    let second = plan_clip_alignment(&request).unwrap();
    assert_eq!(first, second);
    assert!(first.advisory_only);
    assert_eq!(first.clips.len(), 2);
    assert!((first.clips[0].planned_duration_seconds - 2.0).abs() < f64::EPSILON);
    assert!((first.clips[1].planned_duration_seconds - 1.0).abs() < f64::EPSILON);
    assert_eq!(first.unplaced_clip_ids.len(), 0);
}

#[test]
fn malformed_grids_are_rejected() {
    let request = BeatAlignmentRequest {
        beats: vec![beat(0, 1.0, 1.0), beat(1, 0.5, 1.0)],
        clips: vec![BeatAlignmentClip {
            clip_id: "clip".to_owned(),
            source_duration_seconds: 1.0,
            minimum_duration_seconds: None,
            maximum_duration_seconds: None,
            preferred_beats: None,
        }],
        options: BeatAlignmentOptions::default(),
    };
    assert!(matches!(
        plan_clip_alignment(&request),
        Err(MediaError::InvalidInput(_))
    ));
}

#[test]
fn duplicate_ids_and_unbounded_timing_are_rejected() {
    let clip = BeatAlignmentClip {
        clip_id: "duplicate".to_owned(),
        source_duration_seconds: 1.0,
        minimum_duration_seconds: None,
        maximum_duration_seconds: None,
        preferred_beats: None,
    };
    let mut request = BeatAlignmentRequest {
        beats: vec![beat(0, 0.0, 1.0), beat(1, 0.5, 1.0)],
        clips: vec![clip.clone(), clip],
        options: BeatAlignmentOptions::default(),
    };
    assert!(matches!(
        plan_clip_alignment(&request),
        Err(MediaError::InvalidInput(_))
    ));

    request.clips.truncate(1);
    request.clips[0].source_duration_seconds = f64::INFINITY;
    assert!(matches!(
        plan_clip_alignment(&request),
        Err(MediaError::InvalidInput(_))
    ));

    request.clips[0].source_duration_seconds = MAXIMUM_TIMELINE_SECONDS + 1.0;
    assert!(matches!(
        plan_clip_alignment(&request),
        Err(MediaError::InvalidInput(_))
    ));
}

#[test]
fn pre_cancelled_analysis_stops_before_file_access() {
    let cancellation = ProcessCancellation::default();
    cancellation.cancel();
    assert!(matches!(
        analyze_native_audio(
            Path::new("not-accessed.wav"),
            AudioAnalysisOptions::default(),
            &cancellation,
        ),
        Err(MediaError::Cancelled)
    ));
}

#[test]
fn spectral_map_preserves_bounded_frequency_change_evidence() {
    const RATE: u32 = 11_025;
    let samples = (0..RATE * 4)
        .map(|index| {
            let frequency = if index < RATE * 2 { 110.0 } else { 3_000.0 };
            (2.0 * PI * frequency * index as f32 / RATE as f32).sin() * 0.5
        })
        .collect::<Vec<_>>();
    let analysis = analyze_samples(
        &samples,
        RATE,
        AudioAnalysisOptions {
            maximum_duration_seconds: 10.0,
            maximum_beats: 128,
            maximum_onsets: 128,
            energy_points: 32,
            maximum_sections: 8,
            ..AudioAnalysisOptions::default()
        },
        &ProcessCancellation::default(),
    )
    .unwrap();

    assert_eq!(analysis.spectral_map.points.len(), SPECTRAL_MAP_POINTS);
    assert!(analysis.spectral_map.bands.len() <= 6);
    let bass = analysis
        .spectral_map
        .bands
        .iter()
        .position(|band| band.label == "bass")
        .unwrap();
    let presence = analysis
        .spectral_map
        .bands
        .iter()
        .position(|band| band.label == "presence")
        .unwrap();
    let first = analysis.spectral_map.points.first().unwrap();
    let last = analysis.spectral_map.points.last().unwrap();
    assert!(first.band_levels_db[bass] > first.band_levels_db[presence] + 20.0);
    assert!(last.band_levels_db[presence] > last.band_levels_db[bass] + 20.0);
    assert!(analysis.rhythm_diagnostics.recommended_cut_points.len() <= MAXIMUM_CUT_POINTS);
}

#[test]
fn native_decoder_analyzes_a_real_pcm_click_track() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("click-track.wav");
    write_click_track(&path, 120.0, 12);
    let analysis = analyze_native_audio(
        &path,
        AudioAnalysisOptions {
            maximum_duration_seconds: 60.0,
            maximum_beats: 128,
            maximum_onsets: 128,
            energy_points: 64,
            maximum_sections: 8,
            ..AudioAnalysisOptions::default()
        },
        &ProcessCancellation::default(),
    )
    .unwrap();
    let bpm = analysis.bpm.expect("click track has a stable tempo");
    assert!((bpm - 120.0).abs() < 5.0, "detected {bpm:.2} BPM");
    assert!(analysis.tempo_confidence > 0.1);
    assert!(analysis.beats.len() >= 20);
    assert!(analysis.onsets.len() >= 20);
    assert_eq!(analysis.energy.len(), 64);
    assert_ne!(analysis.sections.len(), 0);
    assert_ne!(analysis.spectral_map.points.len(), 0);
    assert!(analysis.spectral_map.points.len() <= SPECTRAL_MAP_POINTS);
    assert!(analysis.rhythm_diagnostics.onset_rate_per_second > 1.0);
    assert_eq!(analysis.analysis_sample_rate, 11_025);
}
