use serde_json::{Value, json};
use vibe_cs_domain::{Project, TimelineClip};

use super::optional_uuid_filter;

pub(crate) fn clip_event_coverage(
    clip: &TimelineClip,
    analysis: &vibe_cs_domain::MatchAnalysis,
) -> Result<Value, String> {
    let capture = clip
        .capture_intent
        .as_ref()
        .ok_or("clip has no Demo Capture Intent")?;
    let to_ticks = |seconds| crate::agent::seconds_to_replay_ticks(seconds, analysis.tick_rate);
    let capture_start = capture
        .start_tick
        .saturating_sub(to_ticks(capture.pre_roll_seconds)?);
    let capture_end = capture
        .end_tick
        .checked_add(to_ticks(capture.post_roll_seconds)?)
        .ok_or("capture end exceeds the Demo tick range")?;
    let used_start = capture_start
        .checked_add(to_ticks(clip.placement.source_in)?)
        .ok_or("source start exceeds the Demo tick range")?;
    let used_end = capture_start
        .checked_add(to_ticks(clip.placement.source_out)?)
        .ok_or("source end exceeds the Demo tick range")?;
    let highlight = analysis.highlights.iter().find(|highlight| {
        capture.highlight_id.as_deref() == Some(highlight.id.as_str())
            && capture.player_id == highlight.player_id
    });
    let expected = highlight.map(|highlight| highlight_key_events(analysis, highlight));
    let event_coverage = if clip.placement.frame_hold_source_time.is_some() {
        json!({"status":"not_evaluated","reason":"frame_hold_does_not_play_the_source_interval"})
    } else if let Some(expected) = expected {
        let (visible, missing): (Vec<_>, Vec<_>) = expected
            .into_iter()
            .partition(|event| event.tick >= used_start && event.tick < used_end);
        json!({
            "status":if visible.is_empty() && missing.is_empty() {"no_key_events"} else if missing.is_empty() {"complete"} else {"partial"},
            "expectedCount":visible.len()+missing.len(), "visibleCount":visible.len(),
            "visibleEvents":visible.iter().take(32).map(|event| key_event_summary(event, &capture.player_id)).collect::<Vec<_>>(),
            "missingEvents":missing.iter().take(32).map(|event| key_event_summary(event, &capture.player_id)).collect::<Vec<_>>(),
            "eventsTruncated":visible.len()>32 || missing.len()>32,
        })
    } else {
        json!({"status":"unknown","reason":"highlight_reference_missing_or_player_mismatched"})
    };
    Ok(json!({
        "clipId":clip.id,"name":clip.name,"demoId":capture.demo_id,"highlightId":capture.highlight_id,
        "enabled":clip.placement.enabled,"tickRate":analysis.tick_rate,
        "sourceInSeconds":clip.placement.source_in,"sourceOutSeconds":clip.placement.source_out,
        "timelineDurationSeconds":clip.placement.duration,
        "captureRange":{"startTick":capture_start,"endTick":capture_end},
        "usedRange":{"startTick":used_start,"endTickExclusive":used_end},
        "sourceWindowWithinCapture":used_start>=capture_start && used_end<=capture_end,
        "eventCoverage":event_coverage,
        "captureValidation":capture_boundary_validation(capture, analysis, capture_start, capture_end),
    }))
}

fn capture_boundary_validation(
    capture: &vibe_cs_domain::CaptureIntent,
    analysis: &vibe_cs_domain::MatchAnalysis,
    capture_start: u64,
    capture_end: u64,
) -> Value {
    let bounds = analysis
        .rounds
        .iter()
        .filter(|round| round.start_tick <= capture.start_tick)
        .max_by_key(|round| round.start_tick)
        .and_then(|round| analysis.round_capture_bounds(round.number, Some(&capture.player_id)));
    let demo_end = analysis
        .verified_total_ticks
        .filter(|ticks| *ticks > 0)
        .map(u64::from);
    let ordinary_pov =
        capture.camera_style == vibe_cs_domain::HlaeCameraStyle::Pov && !capture.victim_pov;
    let death_tick = ordinary_pov
        .then(|| bounds.and_then(|bounds| bounds.player_death_tick))
        .flatten();
    let mut issues = Vec::new();
    let mut unchecked = Vec::new();
    if demo_end.is_some_and(|limit| capture_end > limit) {
        issues.push("after_verified_demo_end");
    } else if demo_end.is_none() {
        unchecked.push("verified_demo_end");
    }
    if let Some(bounds) = bounds {
        if capture_start < bounds.round_start_tick {
            issues.push("before_round_start");
        }
        if bounds
            .recordable_end_tick
            .is_some_and(|limit| capture_end > limit)
        {
            issues.push("after_recordable_round_end");
        } else if bounds.recordable_end_tick.is_none() {
            unchecked.push("recordable_round_end");
        }
    } else {
        unchecked.push("round_bounds");
    }
    if death_tick.is_some_and(|death| capture_end >= death) {
        issues.push("ordinary_pov_reaches_player_death");
    }
    if capture.victim_pov {
        unchecked.push("victim_camera_identity_and_death");
    } else if !ordinary_pov {
        unchecked.push("non_pov_spatial_camera_feasibility");
    }
    json!({
        "status":if !issues.is_empty() {"blocked"} else if !unchecked.is_empty() {"requires_preflight"} else {"within_known_bounds"},
        "scope":"known_recording_bounds_only", "issues":issues, "unchecked":unchecked,
        "limits":{
            "roundStartTick":bounds.map(|bounds| bounds.round_start_tick),
            "recordableEndTick":bounds.and_then(|bounds| bounds.recordable_end_tick),
            "demoEndTick":demo_end,"playerDeathTick":death_tick,
        },
    })
}

fn highlight_key_events<'a>(
    analysis: &'a vibe_cs_domain::MatchAnalysis,
    highlight: &vibe_cs_domain::Highlight,
) -> Vec<&'a vibe_cs_domain::TimelineEvent> {
    let mut events = analysis
        .rounds
        .iter()
        .find(|round| round.number == highlight.round)
        .into_iter()
        .flat_map(|round| &round.events)
        .filter(|event| {
            event.tick >= highlight.start_tick
                && event.tick <= highlight.end_tick
                && matches!(
                    event.kind,
                    vibe_cs_domain::EventKind::Kill
                        | vibe_cs_domain::EventKind::BombPlant
                        | vibe_cs_domain::EventKind::BombDefuse
                )
                && (event.actor.as_deref() == Some(highlight.player_id.as_str())
                    || (event.kind == vibe_cs_domain::EventKind::Kill
                        && event.target.as_deref() == Some(highlight.player_id.as_str())))
        })
        .collect::<Vec<_>>();
    events.sort_by_key(|event| event.tick);
    events
}

fn key_event_summary(event: &vibe_cs_domain::TimelineEvent, player_id: &str) -> Value {
    json!({"tick":event.tick,"kind":event.kind,
        "role":if event.actor.as_deref() == Some(player_id) {"performed"} else {"received"}})
}

pub(crate) async fn timeline_event_coverage(
    storage: &vibe_cs_storage::Storage,
    clips: &[&TimelineClip],
) -> Result<Value, String> {
    let mut analyses = std::collections::HashMap::new();
    let mut rows = Vec::new();
    let demo_clips = clips
        .iter()
        .filter(|clip| clip.capture_intent.is_some())
        .collect::<Vec<_>>();
    for clip in demo_clips.iter().take(64) {
        let capture = clip.capture_intent.as_ref().expect("filtered Demo clip");
        if let std::collections::hash_map::Entry::Vacant(entry) = analyses.entry(capture.demo_id) {
            entry.insert(
                storage
                    .get_analysis(capture.demo_id)
                    .await
                    .map_err(|error| format!("unable to read clip analysis: {error}"))?,
            );
        }
        rows.push(match analyses[&capture.demo_id].as_ref() {
            Some(snapshot) => clip_event_coverage(clip, snapshot)?,
            None => json!({"clipId":clip.id,"name":clip.name,"eventCoverage":{"status":"unknown","reason":"analysis_unavailable"},"captureValidation":{"status":"requires_preflight","unchecked":["analysis_unavailable"]}}),
        });
    }
    Ok(json!({
        "clips":rows,"totalDemoClipCount":demo_clips.len(),"truncated":demo_clips.len()>64,
        "evidenceBoundary":"Authored source-window event inclusion, not visual/audio QA of rendered footage. usedRange is [startTick,endTickExclusive); an event at endTickExclusive is excluded. Intentional B-roll/replay omissions must be explained, not reported as complete highlight coverage. captureValidation separately checks the entire Capture against known limits; within_known_bounds does not replace recording preflight or prove the observer's runtime behavior."
    }))
}

pub(crate) async fn workspace_event_coverage(
    storage: &vibe_cs_storage::Storage,
    project: &Project,
    input: &Value,
) -> Result<Value, String> {
    let track_ids = optional_uuid_filter(input, "trackIds", 16)?;
    let clip_ids = optional_uuid_filter(input, "clipIds", 64)?;
    let clips = project
        .document
        .tracks
        .iter()
        .filter(|track| track_ids.as_ref().is_none_or(|ids| ids.contains(&track.id)))
        .flat_map(|track| &track.clips)
        .filter(|clip| clip_ids.as_ref().is_none_or(|ids| ids.contains(&clip.id)))
        .collect::<Vec<_>>();
    let mut coverage = timeline_event_coverage(storage, &clips).await?;
    coverage["projectId"] = json!(project.id);
    coverage["projectRevision"] = json!(project.revision);
    Ok(coverage)
}

pub(crate) fn demo_evidence_with_capture_bounds(
    analysis: &vibe_cs_domain::MatchAnalysis,
) -> Result<Value, serde_json::Error> {
    let mut evidence = serde_json::to_value(analysis)?;
    let rows = evidence["highlights"]
        .as_array_mut()
        .expect("MatchAnalysis serializes a highlight array");
    for (highlight, row) in analysis.highlights.iter().zip(rows) {
        let bounds = analysis.round_capture_bounds(highlight.round, Some(&highlight.player_id));
        row["captureBounds"] = json!({
            "roundStartTick":bounds.map(|bounds| bounds.round_start_tick),
            "roundEndTick":bounds.map(|bounds| bounds.round_end_tick),
            "recordableEndTick":bounds.and_then(|bounds| bounds.recordable_end_tick),
            "nextRoundStartTick":bounds.and_then(|bounds| bounds.next_round_start_tick),
            "demoEndTick":bounds.and_then(|bounds| bounds.demo_end_tick),
            "playerDeathTick":bounds.and_then(|bounds| bounds.player_death_tick),
        });
        let key_events = highlight_key_events(analysis, highlight);
        row["keyEvents"] = json!(
            key_events
                .iter()
                .take(32)
                .map(|event| key_event_summary(event, &highlight.player_id))
                .collect::<Vec<_>>()
        );
        row["keyEventCount"] = json!(key_events.len());
        row["keyEventsTruncated"] = json!(key_events.len() > 32);
        row["demo_id"] = json!(analysis.demo_id);
        row["tick_rate"] = json!(analysis.tick_rate);
    }
    Ok(evidence)
}
