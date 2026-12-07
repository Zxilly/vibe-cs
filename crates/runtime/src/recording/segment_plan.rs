use std::path::PathBuf;

use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::{
    DemoRecord, DomainError, Highlight, HighlightKind, MatchAnalysis, RecordingRequest,
};
use vibe_cs_recording::SegmentPlan;

pub(crate) fn authoritative_tick_rate(
    analysis: Option<&MatchAnalysis>,
) -> Result<f64, DomainError> {
    analysis
        .map(|analysis| analysis.tick_rate)
        .filter(|tick_rate| tick_rate.is_finite() && (1.0..=256.0).contains(tick_rate))
        .ok_or_else(|| {
            DomainError::DependencyUnavailable(
                "this Demo must be reanalyzed before its authoritative tick rate can be used for recording"
                    .to_owned(),
            )
        })
}

pub(crate) fn build_segment_plan(
    request: &RecordingRequest,
    demo: &DemoRecord,
    analysis: Option<&MatchAnalysis>,
    demo_path: PathBuf,
    tick_rate: f64,
    output_id: Uuid,
) -> Result<SegmentPlan, DomainError> {
    request.validate()?;
    if !tick_rate.is_finite() || !(1.0..=256.0).contains(&tick_rate) {
        return Err(DomainError::InvalidInput(
            "recording tick rate must be between 1 and 256".to_owned(),
        ));
    }
    let title = request.title.trim();
    if title.is_empty() || title.len() > 256 || title.chars().any(char::is_control) {
        return Err(DomainError::InvalidInput(
            "recording title must be a bounded printable value".to_owned(),
        ));
    }
    let pre_roll_ticks = seconds_to_ticks(request.pre_roll_seconds, tick_rate)?;
    let post_roll_ticks = seconds_to_ticks(request.post_roll_seconds, tick_rate)?;
    let requested_window_start = request.start_tick.saturating_sub(pre_roll_ticks);
    let requested_window_end = request
        .end_tick
        .checked_add(post_roll_ticks)
        .ok_or_else(|| {
            DomainError::InvalidInput("recording post-roll exceeds the tick range".to_owned())
        })?;
    let highlight = request.highlight_id.as_deref().and_then(|highlight_id| {
        analysis.and_then(|analysis| {
            analysis
                .highlights
                .iter()
                .find(|highlight| highlight.id == highlight_id)
        })
    });
    let camera_player_id = resolve_camera_player(request, analysis, highlight)?;
    let capture_bounds = analysis.and_then(|analysis| {
        let round = analysis
            .rounds
            .iter()
            .filter(|round| round.start_tick <= request.start_tick)
            .max_by_key(|round| round.start_tick)?;
        analysis.round_capture_bounds(round.number, Some(&camera_player_id))
    });
    let verified_total_ticks = analysis
        .and_then(|analysis| analysis.verified_total_ticks)
        .filter(|ticks| *ticks > 0);
    // RoundEnd is a statistical result, often the winning kill itself. The
    // replay remains capturable until the next RoundStart or its verified EOF.
    // These bounds validate Capture Intent; they never shorten it.
    let start_tick = requested_window_start;
    let end_tick = requested_window_end;
    if let Some(demo_end_tick) = verified_total_ticks
        && end_tick > u64::from(demo_end_tick)
    {
        return Err(DomainError::InvalidInput(format!(
            "requested capture ticks {start_tick}..{end_tick} exceed the verified Demo end tick {demo_end_tick}; adjust the Capture Intent before recording"
        )));
    }
    if let Some(bounds) = capture_bounds
        && (start_tick < bounds.round_start_tick
            || bounds
                .recordable_end_tick
                .is_some_and(|last_tick| end_tick > last_tick))
    {
        return Err(DomainError::InvalidInput(format!(
            "requested capture ticks {start_tick}..{end_tick} cross round {} playable bounds {}..{}; adjust the Capture Intent or split the shot before recording",
            bounds.round_number,
            bounds.round_start_tick,
            bounds
                .recordable_end_tick
                .map_or_else(|| "unverified".to_owned(), |tick| tick.to_string())
        )));
    }
    let player_death_tick =
        if request.camera_style == vibe_cs_domain::HlaeCameraStyle::Pov && !request.victim_pov {
            capture_bounds.and_then(|bounds| bounds.player_death_tick)
        } else {
            None
        };
    if let Some(death_tick) = player_death_tick.filter(|tick| *tick <= end_tick) {
        return Err(DomainError::InvalidInput(format!(
            "requested POV capture ticks {start_tick}..{end_tick} extend beyond player death at {death_tick}; choose an earlier end tick or a different camera before recording"
        )));
    }
    if end_tick <= start_tick || end_tick - start_tick > u64::from(u32::MAX) {
        return Err(DomainError::InvalidInput(
            "recording segment tick span exceeds the supported range".to_owned(),
        ));
    }
    let round_end_limit = capture_bounds
        .and_then(|bounds| bounds.recordable_end_tick)
        .or(verified_total_ticks.map(u64::from));
    // A valid requested end can still be only one tick before death. The
    // session's scheduler tolerance must stop before that same POV boundary.
    let recordable_end_tick = match (round_end_limit, player_death_tick) {
        (Some(round_end), Some(death_tick)) => Some(round_end.min(death_tick - 1)),
        (None, Some(death_tick)) => Some(death_tick - 1),
        (round_end, None) => round_end,
    };
    let player_name = analysis
        .and_then(|analysis| {
            analysis
                .players
                .iter()
                .find(|player| player.steam_id == camera_player_id)
        })
        .map_or_else(|| camera_player_id.clone(), |player| player.name.clone());
    let spectator_slot =
        analysis.and_then(|analysis| resolved_spectator_slot(analysis, &camera_player_id));
    let category = highlight.map_or("custom", |highlight| highlight_category(highlight.kind));
    let mut tags = highlight.map_or_else(Vec::new, |highlight| highlight.tags.clone());
    if request.victim_pov && !tags.iter().any(|tag| tag == "victim_pov") {
        tags.push("victim_pov".to_owned());
    }
    let output_file_name = format!("{}-{}.mp4", safe_output_stem(title), output_id.simple());
    Ok(SegmentPlan {
        demo_id: demo.id,
        demo_path,
        title: title.to_owned(),
        player_id: camera_player_id.clone(),
        player_name: Some(player_name.clone()),
        spectator_slot,
        verified_total_ticks,
        recordable_end_tick,
        start_tick,
        end_tick,
        tick_rate,
        output_file_name,
        category: category.to_owned(),
        tags,
        metadata: json!({
            "request_id": request.id,
            "highlight_id": request.highlight_id,
            "requested_start_tick": request.start_tick,
            "requested_end_tick": request.end_tick,
            "effective_start_tick": start_tick,
            "effective_end_tick": end_tick,
            "statistical_round_end_tick": capture_bounds.map(|bounds| bounds.round_end_tick),
            "recordable_end_tick": recordable_end_tick,
            "next_round_start_tick": capture_bounds.and_then(|bounds| bounds.next_round_start_tick),
            "pre_roll_seconds": request.pre_roll_seconds,
            "post_roll_seconds": request.post_roll_seconds,
            "pre_roll_ticks": pre_roll_ticks,
            "post_roll_ticks": post_roll_ticks,
            "tick_rate_source": "persisted_analysis",
            "victim_pov_requested": request.victim_pov,
            "perspective": if request.victim_pov { "victim" } else { "player" },
            "camera_style": request.camera_style,
            "camera_player_id": camera_player_id,
            "camera_player_name": player_name,
            "hud": {
                "title": title,
                "map_name": demo.map_name,
                "category": category,
            },
            "voice_participants": analysis.map_or_else(Vec::new, |analysis| {
                analysis.players.iter().map(|player| player.steam_id.clone()).collect::<Vec<_>>()
            }),
        }),
    })
}

fn resolved_spectator_slot(analysis: &MatchAnalysis, player_id: &str) -> Option<u8> {
    let mut matches = analysis
        .players
        .iter()
        .filter(|player| player.steam_id == player_id);
    let player = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let slot = player
        .spectator_slot
        .filter(|slot| (1..=64).contains(slot))?;
    (analysis
        .players
        .iter()
        .filter(|player| player.spectator_slot == Some(slot))
        .count()
        == 1)
        .then_some(slot)
}

fn resolve_camera_player(
    request: &RecordingRequest,
    analysis: Option<&MatchAnalysis>,
    highlight: Option<&Highlight>,
) -> Result<String, DomainError> {
    if !request.victim_pov {
        return Ok(request.player_id.clone());
    }
    let analysis = analysis.ok_or_else(|| {
        DomainError::DependencyUnavailable(
            "victim POV requires a persisted demo analysis".to_owned(),
        )
    })?;
    let highlight = highlight.ok_or_else(|| {
        DomainError::InvalidInput(
            "victim POV requires a highlight_id that exists in the analysis".to_owned(),
        )
    })?;
    highlight
        .victims
        .iter()
        .find(|victim| {
            analysis
                .players
                .iter()
                .any(|player| player.steam_id == victim.as_str())
        })
        .cloned()
        .ok_or_else(|| {
            DomainError::InvalidInput(
                "the selected highlight has no stable victim identity".to_owned(),
            )
        })
}

const fn highlight_category(kind: HighlightKind) -> &'static str {
    match kind {
        HighlightKind::MultiKill => "multi-kill",
        HighlightKind::Clutch => "clutch",
        HighlightKind::Fail => "failure",
        HighlightKind::Defuse | HighlightKind::Timeline => "utility",
        HighlightKind::OneTap
        | HighlightKind::Wallbang
        | HighlightKind::NoScope
        | HighlightKind::Knife
        | HighlightKind::Taser => "entry",
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
fn seconds_to_ticks(seconds: f64, tick_rate: f64) -> Result<u64, DomainError> {
    let ticks = seconds * tick_rate;
    if !ticks.is_finite() || ticks < 0.0 || ticks > u64::MAX as f64 {
        return Err(DomainError::InvalidInput(
            "recording pre/post-roll is outside the supported tick range".to_owned(),
        ));
    }
    Ok(ticks.ceil() as u64)
}

fn safe_output_stem(title: &str) -> String {
    let mut stem = String::with_capacity(title.len().min(64));
    let mut separator_pending = false;
    for character in title.chars() {
        if stem.len() >= 64 {
            break;
        }
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
            if separator_pending && !stem.is_empty() && !stem.ends_with('-') {
                stem.push('-');
            }
            separator_pending = false;
            stem.push(character.to_ascii_lowercase());
        } else {
            separator_pending = true;
        }
    }
    while stem.ends_with(['-', '_']) {
        stem.pop();
    }
    if stem.is_empty() {
        "recording".to_owned()
    } else {
        stem
    }
}
