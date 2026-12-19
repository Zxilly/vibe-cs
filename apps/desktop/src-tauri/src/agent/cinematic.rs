use std::{collections::HashMap, sync::Arc};

use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;
use vibe_cs_domain::{AnalysisRunStatus, HlaeCameraStyle, RoundReplayArtifact};

use crate::bridge::{DesktopBridge, DesktopCall, DesktopMethod};

use super::story::StoryClipInput;

const ROUND_REPLAY_ENVELOPE_BYTES: usize = 12;
const MAXIMUM_CINEMATIC_SAMPLES: usize = 16;

#[derive(Debug, Clone)]
pub(super) struct CinematicHighlight {
    pub(super) id: String,
    pub(super) round: u32,
    pub(super) start_tick: u64,
    pub(super) end_tick: u64,
    pub(super) player_id: String,
    pub(super) engagements: Vec<CinematicEngagement>,
}

#[derive(Debug, Clone)]
pub(super) struct CinematicEngagement {
    tick: u64,
    target_id: String,
    target_position: [f64; 3],
}

#[derive(Debug)]
pub(super) struct CinematicReplayHost {
    storage: vibe_cs_storage::Storage,
    dispatcher: DesktopBridge,
    pub(super) demo_id: Uuid,
    map_name: String,
    highlights: HashMap<String, CinematicHighlight>,
    replay_cache: Mutex<HashMap<u32, Arc<RoundReplayArtifact>>>,
}

impl CinematicReplayHost {
    pub(super) fn new(
        storage: vibe_cs_storage::Storage,
        dispatcher: DesktopBridge,
        demo_id: Uuid,
        analysis: &Value,
        namespace_ids: bool,
    ) -> Self {
        let highlights = analysis
            .get("highlights")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|highlight| {
                let source_id = highlight.get("id")?.as_str()?.to_owned();
                let id = if namespace_ids {
                    format!("{demo_id}:{source_id}")
                } else {
                    source_id
                };
                let round = u32::try_from(highlight.get("round")?.as_u64()?).ok()?;
                let start_tick = highlight.get("start_tick")?.as_u64()?;
                let end_tick = highlight.get("end_tick")?.as_u64()?;
                let player_id = highlight.get("player_id")?.as_str()?.to_owned();
                let engagements = analysis
                    .get("rounds")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .find(|candidate| {
                        candidate.get("number").and_then(Value::as_u64) == Some(u64::from(round))
                    })
                    .and_then(|value| value.get("events"))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|event| {
                        let tick = event.get("tick")?.as_u64()?;
                        (event.get("kind").and_then(Value::as_str) == Some("kill")
                            && event.get("actor").and_then(Value::as_str)
                                == Some(player_id.as_str())
                            && tick >= start_tick
                            && tick <= end_tick)
                            .then_some(())?;
                        Some(CinematicEngagement {
                            tick,
                            target_id: event.get("target")?.as_str()?.to_owned(),
                            target_position: json_position(event.get("position")?)?,
                        })
                    })
                    .collect();
                let descriptor = CinematicHighlight {
                    id,
                    round,
                    start_tick,
                    end_tick,
                    player_id,
                    engagements,
                };
                Some((descriptor.id.clone(), descriptor))
            })
            .collect();
        Self {
            storage,
            dispatcher,
            demo_id,
            map_name: analysis
                .get("map_name")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            highlights,
            replay_cache: Mutex::new(HashMap::new()),
        }
    }

    async fn round_replay(&self, round: u32) -> Result<Arc<RoundReplayArtifact>, String> {
        if let Some(cached) = self.replay_cache.lock().await.get(&round).cloned() {
            return Ok(cached);
        }
        let runs = self
            .storage
            .list_analysis_runs(self.demo_id)
            .await
            .map_err(|error| format!("unable to list analysis runs: {error}"))?;
        let run = runs
            .into_iter()
            .filter(|run| run.status == AnalysisRunStatus::Completed)
            .max_by_key(|run| run.created_at)
            .ok_or_else(|| {
                "no completed analysis run is available for replay evidence".to_owned()
            })?;
        let path = format!("/analysis-runs/{}/replay/rounds/{round}/replay.bin", run.id);
        let bytes = self
            .dispatcher
            .dispatch_binary(&path)
            .await
            .map_err(|error| format!("unable to read selected-round replay: {error:?}"))?;
        let artifact = decode_round_replay_envelope(&bytes)?;
        if artifact.metadata.producer_run_id != run.id
            || artifact.metadata.demo_id != self.demo_id
            || artifact.metadata.round != round
        {
            return Err("selected-round replay identity does not match the request".to_owned());
        }
        let artifact = Arc::new(artifact);
        self.replay_cache
            .lock()
            .await
            .insert(round, artifact.clone());
        Ok(artifact)
    }

    pub(super) async fn validate_story_camera(
        &self,
        clip: &StoryClipInput,
    ) -> Result<vibe_cs_application::CameraPreview, String> {
        let highlight_id = clip.highlight_id.as_deref().ok_or_else(|| {
            format!(
                "clip '{}' requires highlightId before using a non-POV camera",
                clip.name
            )
        })?;
        let namespaced = format!("{}:{highlight_id}", self.demo_id);
        let highlight = self
            .highlights
            .get(highlight_id)
            .or_else(|| self.highlights.get(&namespaced))
            .ok_or_else(|| {
                format!(
                    "clip '{}' references highlightId that is not in the current Demo evidence",
                    clip.name
                )
            })?;
        if clip.player_id != highlight.player_id {
            return Err(format!(
                "clip '{}' playerId does not match the verified highlight player",
                clip.name
            ));
        }
        let capture = clip
            .capture_intent()
            .into_recording_request(Uuid::nil(), &clip.name);
        let response = self
            .dispatcher
            .dispatch(DesktopCall {
                method: DesktopMethod::Post,
                path: "/camera-preview".to_owned(),
                body: Some(json!({"capture": capture})),
            })
            .await
            .map_err(|error| {
                format!(
                    "unable to inspect camera for clip '{}': {error:?}",
                    clip.name
                )
            })?;
        serde_json::from_value(response).map_err(|error| format!("invalid camera preview: {error}"))
    }

    pub(super) async fn read_cinematic_context(
        &self,
        highlight_ids: &[String],
    ) -> Result<Value, String> {
        let mut scenes = Vec::new();
        for id in highlight_ids {
            let Some(highlight) = self.highlights.get(id) else {
                continue;
            };
            match self.round_replay(highlight.round).await {
                Ok(artifact) => {
                    let mut scene = cinematic_scene_from_replay(highlight, &artifact);
                    if let Some(object) = scene.as_object_mut() {
                        object.insert("demoId".to_owned(), json!(self.demo_id));
                        object.insert("mapName".to_owned(), json!(self.map_name));
                    }
                    scenes.push(scene);
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        highlight_id = %highlight.id,
                        round = highlight.round,
                        "selected-round replay unavailable; Agent will fall back to persisted event evidence or player POV"
                    );
                }
            }
        }
        Ok(json!({ "scenes": scenes }))
    }

    pub(super) async fn read_round_spatial(
        &self,
        round: u32,
        player_id: Option<&str>,
        start_tick: Option<u64>,
        end_tick: Option<u64>,
    ) -> Result<Value, String> {
        let artifact = self.round_replay(round).await?;
        let start = start_tick.unwrap_or(artifact.metadata.start_tick);
        let end = end_tick.unwrap_or(artifact.metadata.end_tick);
        let resolved_player = player_id
            .map(ToOwned::to_owned)
            .or_else(|| {
                artifact
                    .frames
                    .first()
                    .and_then(|frame| frame.players.first())
                    .map(|player| player.steam_id.clone())
            })
            .unwrap_or_default();
        let synthetic = CinematicHighlight {
            id: format!("{}:round:{round}", self.demo_id),
            round,
            start_tick: start,
            end_tick: end,
            player_id: resolved_player,
            engagements: Vec::new(),
        };
        let mut scene = cinematic_scene_from_replay(&synthetic, &artifact);
        if let Some(object) = scene.as_object_mut() {
            object.insert("demoId".to_owned(), json!(self.demo_id));
            object.insert("mapName".to_owned(), json!(self.map_name));
            object.insert("round".to_owned(), json!(round));
        }
        Ok(scene)
    }
}

fn decode_round_replay_envelope(bytes: &[u8]) -> Result<RoundReplayArtifact, String> {
    if bytes.len() < ROUND_REPLAY_ENVELOPE_BYTES || &bytes[..4] != b"RRPL" {
        return Err("selected-round replay has an invalid envelope".to_owned());
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
    let payload_length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if version != vibe_cs_domain::ROUND_REPLAY_WIRE_VERSION
        || flags != 0
        || payload_length != bytes.len() - ROUND_REPLAY_ENVELOPE_BYTES
    {
        return Err("selected-round replay has an unsupported envelope".to_owned());
    }
    let artifact: RoundReplayArtifact =
        rmp_serde::from_slice(&bytes[ROUND_REPLAY_ENVELOPE_BYTES..])
            .map_err(|error| format!("invalid selected-round replay payload: {error}"))?;
    let start = artifact.frames.first().map_or(0, |frame| frame.tick);
    let end = artifact.frames.last().map_or(0, |frame| frame.tick);
    if !vibe_cs_domain::valid_replay_dynamic_props(&artifact.dynamic_props, start, end) {
        return Err("selected-round replay contains invalid map prop tracks".to_owned());
    }
    Ok(artifact)
}

pub(super) fn cinematic_scene_from_replay(
    highlight: &CinematicHighlight,
    artifact: &RoundReplayArtifact,
) -> Value {
    let start_tick = highlight.start_tick.max(artifact.metadata.start_tick);
    let end_tick = highlight.end_tick.min(artifact.metadata.end_tick);
    let eligible = artifact
        .frames
        .iter()
        .filter(|frame| frame.tick >= start_tick && frame.tick <= end_tick)
        .filter(|frame| {
            frame
                .players
                .iter()
                .any(|player| player.steam_id == highlight.player_id)
        })
        .collect::<Vec<_>>();
    let spatial_frame_count = eligible.len();
    let recommended_style = if spatial_frame_count >= 4 {
        HlaeCameraStyle::Tracking
    } else {
        HlaeCameraStyle::Pov
    };
    let selected_indices = evenly_spaced_indices(spatial_frame_count, MAXIMUM_CINEMATIC_SAMPLES);
    let positioned = selected_indices
        .into_iter()
        .filter_map(|index| {
            let frame = eligible.get(index)?;
            let player = frame
                .players
                .iter()
                .find(|player| player.steam_id == highlight.player_id)?;
            let opponent = frame
                .players
                .iter()
                .filter(|candidate| {
                    candidate.alive
                        && candidate.steam_id != player.steam_id
                        && candidate.team != player.team
                })
                .min_by(|left, right| {
                    horizontal_distance(player.position, left.position)
                        .total_cmp(&horizontal_distance(player.position, right.position))
                });
            Some(json!({
                "tick": frame.tick,
                "kind": "player_sample",
                "actor": player.steam_id,
                "position": player.position,
                "yaw": player.yaw,
                "alive": player.alive,
                "nearestOpponentPosition": opponent.map(|value| value.position),
                "nearestOpponentId": opponent.map(|value| value.steam_id.as_str()),
                "nearestOpponentDistanceUnits": opponent.map(|value| horizontal_distance(player.position, value.position)),
            }))
        })
        .collect::<Vec<_>>();
    let verified_engagements = highlight
        .engagements
        .iter()
        .filter_map(|engagement| {
            let frame = artifact
                .frames
                .iter()
                .min_by_key(|frame| frame.tick.abs_diff(engagement.tick))?;
            let player = frame
                .players
                .iter()
                .find(|player| player.steam_id == highlight.player_id)?;
            let axis = [
                engagement.target_position[0] - player.position[0],
                engagement.target_position[1] - player.position[1],
                engagement.target_position[2] - player.position[2],
            ];
            Some(json!({
                "tick": engagement.tick,
                "target": engagement.target_id,
                "playerPosition": player.position,
                "targetPosition": engagement.target_position,
                "axis": axis,
                "distanceUnits": horizontal_distance(player.position, engagement.target_position),
            }))
        })
        .collect::<Vec<_>>();
    json!({
        "highlightId": highlight.id,
        "positionedAction": positioned,
        "verifiedEngagements": verified_engagements,
        "cameraFeasibility": {
            "highlightSpatialFrameCount": spatial_frame_count,
            "minimumSpatialSamples": 4,
            "nonPovSupportedWithoutWiderHandles": spatial_frame_count >= 4,
            "recommendedCameraStyle": recommended_style,
            "roundStartTick": artifact.metadata.start_tick,
            "roundEndTick": artifact.metadata.end_tick,
        },
        "fidelity": {
            "source": "selected_round_replay",
            "round": artifact.metadata.round,
            "artifactStartTick": artifact.metadata.start_tick,
            "artifactEndTick": artifact.metadata.end_tick,
            "requestedStartTick": highlight.start_tick,
            "requestedEndTick": highlight.end_tick,
            "effectiveStartTick": start_tick,
            "effectiveEndTick": end_tick,
            "sampleIntervalTicks": artifact.metadata.sample_interval_ticks,
            "acceptedTickCount": artifact.metadata.accepted_tick_count,
            "targetFrameCount": eligible.len(),
            "returnedSampleCount": positioned.len(),
            "clampedToArtifactEnd": highlight.end_tick > artifact.metadata.end_tick,
        }
    })
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
pub(crate) fn seconds_to_replay_ticks(seconds: f64, tick_rate: f64) -> Result<u64, String> {
    let ticks = seconds * tick_rate;
    if !ticks.is_finite() || ticks < 0.0 || ticks > u64::MAX as f64 {
        return Err("capture handles are outside the supported tick range".to_owned());
    }
    Ok(ticks.ceil() as u64)
}

pub(super) fn canonical_highlight_id(demo_id: Uuid, highlight_id: &str) -> String {
    highlight_id
        .strip_prefix(&format!("{demo_id}:"))
        .unwrap_or(highlight_id)
        .to_owned()
}

fn json_position(value: &Value) -> Option<[f64; 3]> {
    let values = value.as_array()?;
    Some([
        values.first()?.as_f64()?,
        values.get(1)?.as_f64()?,
        values.get(2)?.as_f64()?,
    ])
}

fn evenly_spaced_indices(length: usize, maximum: usize) -> Vec<usize> {
    if length <= maximum {
        return (0..length).collect();
    }
    (0..maximum)
        .map(|index| index * (length - 1) / (maximum - 1))
        .collect()
}

fn horizontal_distance(left: [f64; 3], right: [f64; 3]) -> f64 {
    (right[0] - left[0]).hypot(right[1] - left[1])
}
