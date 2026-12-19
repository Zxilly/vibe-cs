use std::collections::BTreeMap;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_context::demo_evidence_with_capture_bounds;

use super::{
    cinematic::CinematicReplayHost,
    types::{AgentBridge, AgentCommandError},
};

pub(super) struct ProjectEvidenceBundle {
    pub(super) demo_ids: Vec<Uuid>,
    pub(super) evidence: Value,
    pub(super) cinematic: Vec<CinematicReplayHost>,
}

pub(super) async fn load_project_evidence(
    state: &AgentBridge,
    project: &vibe_cs_domain::Project,
) -> Result<ProjectEvidenceBundle, AgentCommandError> {
    let demo_ids = project_demo_ids(project);
    load_demos_evidence(state, &demo_ids)
        .await
        .map_err(AgentCommandError::internal)
}

pub(super) async fn load_demos_evidence(
    state: &AgentBridge,
    demo_ids: &[Uuid],
) -> Result<ProjectEvidenceBundle, String> {
    let mut unique_ids = demo_ids.to_vec();
    unique_ids.sort_unstable();
    unique_ids.dedup();
    unique_ids.truncate(vibe_cs_domain::MAX_PROJECT_SOURCE_DEMOS);
    let mut series = Vec::with_capacity(unique_ids.len());
    for id in unique_ids.iter().copied() {
        let demo = serde_json::to_value(
            state
                .storage
                .get_demo(id)
                .await
                .map_err(|error| format!("unable to read demo evidence: {error}"))?,
        )
        .map_err(|error| error.to_string())?;
        let analysis = state
            .storage
            .get_analysis(id)
            .await
            .map_err(|error| format!("unable to read demo analysis: {error}"))?;
        let analysis = analysis
            .as_ref()
            .map(demo_evidence_with_capture_bounds)
            .transpose()
            .map_err(|error| error.to_string())?
            .unwrap_or(Value::Null);
        series.push((id, demo, analysis));
    }
    let raw_analysis = series.first().map_or(Value::Null, |entry| entry.2.clone());
    let evidence = if series.len() > 1 {
        series_evidence_analysis(&series)
    } else {
        raw_analysis
    };
    let cinematic = series
        .iter()
        .map(|(demo_id, _, analysis)| {
            CinematicReplayHost::new(
                state.storage.clone(),
                state.dispatcher.clone(),
                *demo_id,
                analysis,
                series.len() > 1,
            )
        })
        .collect();
    Ok(ProjectEvidenceBundle {
        demo_ids: unique_ids,
        evidence,
        cinematic,
    })
}

pub(super) fn project_demo_ids(project: &vibe_cs_domain::Project) -> Vec<Uuid> {
    let mut requested = project.document.settings.source_demo_ids.clone();
    requested.extend(
        project
            .document
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .filter_map(|clip| {
                clip.capture_intent
                    .as_ref()
                    .map(|intent| intent.demo_id)
                    .or_else(|| {
                        clip.metadata
                            .get("demo_id")
                            .and_then(Value::as_str)
                            .and_then(|value| Uuid::parse_str(value).ok())
                    })
            }),
    );
    requested.sort_unstable();
    requested.dedup();
    requested.truncate(vibe_cs_domain::MAX_PROJECT_SOURCE_DEMOS);
    requested
}

pub(super) fn series_evidence_analysis(series: &[(Uuid, Value, Value)]) -> Value {
    let mut highlights = Vec::new();
    let mut players = BTreeMap::<String, Value>::new();
    for (demo_id, _demo, analysis) in series {
        let map_name = analysis.get("map_name").cloned().unwrap_or(Value::Null);
        let tick_rate = analysis.get("tick_rate").cloned().unwrap_or(Value::Null);
        for player in analysis
            .get("players")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(32)
        {
            if let Some(id) = player.get("steam_id").and_then(Value::as_str) {
                players
                    .entry(id.to_owned())
                    .or_insert_with(|| player.clone());
            }
        }
        let selected_highlights = analysis
            .get("highlights")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for highlight in &selected_highlights {
            let Some(source_id) = highlight.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut item = highlight.as_object().cloned().unwrap_or_default();
            item.insert("id".to_owned(), json!(format!("{demo_id}:{source_id}")));
            item.insert("source_highlight_id".to_owned(), json!(source_id));
            item.insert("demo_id".to_owned(), json!(demo_id));
            item.insert("map_name".to_owned(), map_name.clone());
            item.insert("tick_rate".to_owned(), tick_rate.clone());
            highlights.push(Value::Object(item));
        }
    }
    json!({
        "demo_id": null,
        "map_name": null,
        "tick_rate": 64.0,
        "duration_seconds": null,
        "teams": [],
        "players": players.into_values().collect::<Vec<_>>(),
        "rounds": [],
        "highlights": highlights,
        "insights": {"round_economy":[],"matchups":[],"availability":null},
        "series_demo_count": series.len(),
    })
}
