use std::{io, time::Instant};

use vibe_cs_demo::{
    ParseCancellation, ValidationLimits, extract_replay, validate_demo,
    worker_protocol::{RESPONSE_BYTES, WorkerResponse, write_message},
};
use vibe_cs_domain::{AnalysisInputFingerprint, MatchAnalysis, ReplayRequest};

use super::*;

#[test]
fn consecutive_frames_preserve_the_exact_death_tick_and_full_ragdoll_on_the_wire() {
    use std::io::Read;

    let mut replay = fixture();
    replay.frames[0].tick = 9;
    replay.frames[1].tick = 10;
    replay.frames[2].tick = 11;
    replay.fidelity.start_tick = 9;
    replay.fidelity.end_tick = 11;
    replay.fidelity.dynamic_props = None;
    // The shared fixture tracks dropped weapons through tick 22, beyond this three-tick clip.
    replay.death_events[0].dropped_weapons.clear();
    replay.bullet_traces.clear();
    replay.he_detonations.clear();
    replay.frames[1].weapon_fires.pop();
    for frame in &mut replay.frames {
        frame.projectiles.clear();
    }
    let mut inflated = Vec::new();
    let wire = encode_binary_replay(&replay).unwrap();
    flate2::read::ZlibDecoder::new(&wire[16..])
        .read_to_end(&mut inflated)
        .unwrap();

    // One death at tick 10, victim 1, attacker 0, weapon 7, hitgroup 1,
    // two penetrations, headshot + through smoke + ragdoll, all nine fields present.
    let mut death = vec![1, 0, 0, 0, 10, 0, 0, 0, 1, 0, 7, 0, 1, 2, 13, 255, 1];
    for vector in [
        [42.03125_f32, -12.015_625, 64.125],
        [40.25, -10.5, 64.],
        [42.125, -12., 63.],
        [120., 3., -36.],
        [24., -20., 71.5],
        [41.75, -12., 128.125],
    ] {
        for axis in vector {
            death.extend(axis.to_le_bytes());
        }
    }
    death.extend(6_i16.to_le_bytes());
    death.extend((-97.25_f32).to_le_bytes());
    death.extend(15_i16.to_le_bytes());
    death.extend(3_i16.to_le_bytes());
    assert_eq!(
        inflated
            .windows(death.len())
            .filter(|&bytes| bytes == death)
            .count(),
        1
    );
}

#[derive(Default)]
struct ByteCount(u64);

impl io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn measure(replay: ReplayArtifact) {
    let frames = replay.frames.len();
    let players: usize = replay.frames.iter().map(|frame| frame.players.len()).sum();
    let mut gaps = std::collections::BTreeMap::new();
    for pair in replay.frames.windows(2) {
        *gaps.entry(pair[1].tick - pair[0].tick).or_insert(0) += 1;
    }
    let mut worker = ByteCount::default();
    let outcome = write_message(&mut worker, u64::MAX, &WorkerResponse::Success(&replay));
    outcome.unwrap();
    let start = Instant::now();
    let wire = encode_binary_replay(&payload(replay)).unwrap();
    let inflated = u32::from_le_bytes(wire[8..12].try_into().unwrap());
    eprintln!(
        "frames={frames} players={players} worker={} ARPL={} inflated={inflated} encode_ms={}",
        worker.0,
        wire.len(),
        start.elapsed().as_millis()
    );
    eprintln!("Frame delta counts: {gaps:?}");
    assert!(worker.0 <= RESPONSE_BYTES);
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR and VIBE_CS_REAL_ANALYSIS_JSON for Cologne Mirage"]
fn measure_real_replay_cadence() {
    if let Some(path) = std::env::var_os("VIBE_BASELINE_REPLAY_JSON") {
        eprintln!("Baseline:");
        measure(
            serde_json::from_reader(io::BufReader::new(std::fs::File::open(path).unwrap()))
                .unwrap(),
        );
    }
    let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let path = root.join("furia-vs-falcons-m1-mirage.dem");
    let analysis: MatchAnalysis = serde_json::from_slice(
        &std::fs::read(std::env::var_os("VIBE_CS_REAL_ANALYSIS_JSON").unwrap()).unwrap(),
    )
    .unwrap();
    let cancellation = ParseCancellation::default();
    let source = validate_demo(&path, ValidationLimits::default(), &cancellation).unwrap();
    let mut request = ReplayRequest::from_analysis(
        AnalysisInputFingerprint {
            sha256: source.sha256,
            size: source.size,
        },
        &analysis,
    )
    .unwrap();
    let start = Instant::now();
    let replay = extract_replay(&path, &request, &cancellation).unwrap();
    eprintln!("Full match extract_ms={}", start.elapsed().as_millis());
    assert_eq!(replay.death_events.len(), 134);
    let fires = replay.frames.iter().flat_map(|frame| &frame.weapon_fires);
    assert_eq!(fires.clone().count(), 1990);
    let takeoffs = [1290, 1332, 1358, 1463];
    for tick in replay
        .death_events
        .iter()
        .map(|death| death.tick)
        .chain(fires.map(|fire| fire.tick))
        .chain(takeoffs)
    {
        assert!(
            replay
                .frames
                .binary_search_by_key(&tick, |frame| frame.tick)
                .is_ok(),
            "tick {tick}"
        );
    }
    measure(replay);

    let round = request.rounds[7];
    let [first, last] = round;
    request.rounds = vec![round];
    request.highlights.clear();
    request
        .event_ticks
        .retain(|tick| (first..=last).contains(tick));
    request
        .utility_events
        .retain(|event| (first..=last).contains(&event.tick));
    let start = Instant::now();
    let replay = extract_replay(&path, &request, &cancellation).unwrap();
    eprintln!("Single round extract_ms={}", start.elapsed().as_millis());
    let ticks: Vec<_> = replay.frames.iter().map(|frame| frame.tick).collect();
    assert!(
        ticks
            .into_iter()
            .eq((first..=last).filter(|&tick| tick != 49_017))
    );
    measure(replay);
}
