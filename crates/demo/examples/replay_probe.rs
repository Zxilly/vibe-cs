//! Read-only real Demo validation for dense replay production extraction.
//! Prints extraction counts and timing, then the player-model evidence: side
//! and character per half, active (weapon item, paint kit) pairs, one sampled
//! duck transition and one inferno's flame count over its frames.
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::PathBuf,
    time::Instant,
};

use vibe_cs_demo::{
    DemoEngine, DemoEngineConfig, DemoParserBackend, ParseCancellation, ValidationLimits,
    extract_replay, validate_demo,
};
use vibe_cs_domain::{
    AnalysisInputFingerprint, MatchAnalysis, ReplayArtifact, ReplayProjectilePhase, ReplayRequest,
    ReplaySide,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments.len() != 3 {
        return Err(
            "usage: replay_probe DEMO ANALYSIS.json OUTPUT.json (ANALYSIS.json is created \
                    when absent, with the parser backend named by VIBE_PROBE_BACKEND, default fast)"
                .into(),
        );
    }
    let path = PathBuf::from(&arguments[0]);
    let analysis_path = PathBuf::from(&arguments[1]);
    if !analysis_path.exists() {
        let mut analysis = DemoEngine::new(DemoEngineConfig {
            backend: DemoParserBackend::from_environment_value(
                std::env::var("VIBE_PROBE_BACKEND").ok().as_deref(),
            ),
            ..DemoEngineConfig::default()
        })
        .analyze_new(&path, ParseCancellation::default())
        .await?;
        assert!(
            analysis.normalize_team_continuity(),
            "stable Team A/B roster"
        );
        fs::write(&analysis_path, serde_json::to_vec(&analysis)?)?;
    }
    let analysis: MatchAnalysis = serde_json::from_slice(&fs::read(&analysis_path)?)?;
    let halves = analysis
        .rounds
        .iter()
        .map(|round| (round.start_tick, round.number))
        .collect::<Vec<_>>();
    let cancellation = ParseCancellation::default();
    let validated = validate_demo(&path, ValidationLimits::default(), &cancellation)?;
    let start = Instant::now();
    let request = ReplayRequest::from_analysis(
        AnalysisInputFingerprint {
            sha256: validated.sha256,
            size: validated.size,
        },
        &analysis,
    )?;
    let replay =
        tokio::task::spawn_blocking(move || extract_replay(&path, &request, &cancellation))
            .await??;
    println!(
        "frames={} players={} flying={} effects={} nonzero_pitch={} elapsed_ms={}",
        replay.frames.len(),
        replay
            .frames
            .iter()
            .map(|frame| frame.players.len())
            .sum::<usize>(),
        replay
            .frames
            .iter()
            .map(|frame| frame
                .projectiles
                .iter()
                .filter(|projectile| projectile.phase == ReplayProjectilePhase::Flying)
                .count())
            .sum::<usize>(),
        replay
            .frames
            .iter()
            .map(|frame| frame
                .projectiles
                .iter()
                .filter(|projectile| projectile.phase == ReplayProjectilePhase::Effect)
                .count())
            .sum::<usize>(),
        replay
            .frames
            .iter()
            .flat_map(|frame| &frame.players)
            .filter(|player| player.pitch.abs() > 0.01)
            .count(),
        start.elapsed().as_millis()
    );
    fs::write(&arguments[2], serde_json::to_vec(&replay)?)?;
    report(&replay, &halves);
    Ok(())
}

fn report(replay: &ReplayArtifact, rounds: &[(u64, u32)]) {
    let half = |tick: u64| {
        let round = rounds
            .iter()
            .rev()
            .find(|(start, _)| *start <= tick)
            .map_or(0, |(_, number)| *number);
        match round {
            0..=12 => "H1",
            13..=24 => "H2",
            _ => "OT",
        }
    };
    let mut sides = BTreeMap::<(String, &str), BTreeMap<String, usize>>::new();
    let mut pairs = BTreeMap::<(u16, u32), usize>::new();
    let mut items = BTreeSet::new();
    for frame in &replay.frames {
        for player in &frame.players {
            let key = format!(
                "{}/{}",
                player.side.map_or("-", ReplaySide::as_str),
                player
                    .character
                    .map_or_else(|| "null".to_owned(), |value| value.to_string())
            );
            *sides
                .entry((player.name.clone(), half(frame.tick)))
                .or_default()
                .entry(key)
                .or_default() += 1;
            if let Some(item) = player.weapon_item {
                items.insert(item);
                if let Some(paint) = player.weapon_paint {
                    *pairs.entry((item, paint.kit)).or_default() += 1;
                }
            }
        }
    }
    println!("== side/character per player and half (frame counts)");
    for ((name, half), counts) in &sides {
        println!("  {name:10} {half} {counts:?}");
    }
    println!(
        "== active weapons: {} distinct items, {} distinct (item, kit) pairs",
        items.len(),
        pairs.len()
    );
    let mut ranked = pairs.iter().collect::<Vec<_>>();
    ranked.sort_by(|left, right| right.1.cmp(left.1));
    println!("  top: {:?}", &ranked[..ranked.len().min(12)]);

    let mut by_player = BTreeMap::<&str, Vec<(u64, f32)>>::new();
    for frame in &replay.frames {
        for player in &frame.players {
            by_player
                .entry(player.name.as_str())
                .or_default()
                .push((frame.tick, player.duck));
        }
    }
    'duck: for (name, samples) in &by_player {
        for (index, window) in samples.windows(3).enumerate() {
            if window[0].1 <= 0.0 && window[1].1 > 0.0 && window[1].1 < 1.0 && window[2].1 >= 1.0 {
                let around = &samples[index.saturating_sub(1)..(index + 4).min(samples.len())];
                println!("== duck transition {name}: {around:?}");
                break 'duck;
            }
        }
    }

    let mut fires = BTreeMap::<&str, Vec<(u64, usize)>>::new();
    let (mut records, mut empty) = (0, 0);
    for frame in &replay.frames {
        for effect in &frame.projectiles {
            if matches!(effect.kind.as_str(), "inferno" | "molotov" | "incendiary")
                && effect.phase == ReplayProjectilePhase::Effect
            {
                records += 1;
                empty += usize::from(effect.flames.is_empty());
                fires
                    .entry(effect.id.as_str())
                    .or_default()
                    .push((frame.tick, effect.flames.len()));
            }
        }
    }
    println!(
        "== inferno effect records {records}, without flames {empty}, distinct infernos {}",
        fires.len()
    );
    if let Some((id, counts)) = fires
        .iter()
        .find(|(_, counts)| counts.iter().any(|c| c.1 > 0))
    {
        println!("  {id}: {counts:?}");
    }
}
