use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{Project, TimelineClip, TimelineClipMaterial};

use super::{bounded_chars, optional_uuid_filter, reference::editing_reference};

const MAXIMUM_SUMMARY_TRACKS: usize = 32;
const MAXIMUM_SUMMARY_CLIPS: usize = 128;
pub(super) const MAXIMUM_SUMMARY_CLIPS_PER_TRACK: usize = 32;
const MAXIMUM_SUMMARY_MARKERS: usize = 32;

/// Returns the smallest useful live Project context, expanding the canonical Editing Document
/// only when the model explicitly requests timeline detail.
pub(crate) fn turn_context(workspace: &Value, project: &Project) -> vibe_cs_agent::AgentContext {
    vibe_cs_agent::AgentContext {
        workspace: workspace.clone(),
        project: project_summary(project, workspace),
    }
}

pub(crate) fn app_turn_context(workspace: &Value, overview: Value) -> vibe_cs_agent::AgentContext {
    let mut enriched = workspace.clone();
    if let Some(object) = enriched.as_object_mut() {
        object.insert("appOverview".to_owned(), overview);
    }
    vibe_cs_agent::AgentContext {
        workspace: enriched,
        project: Value::Null,
    }
}

pub(crate) async fn app_overview_context(
    storage: &vibe_cs_storage::Storage,
) -> Result<Value, String> {
    let demos = storage
        .list_demos(vibe_cs_domain::DemoQuery::default())
        .await
        .map_err(|error| format!("unable to list catalogued Demos: {error}"))?;
    let projects = storage
        .list_projects()
        .await
        .map_err(|error| format!("unable to list Projects: {error}"))?;
    let recent_demos = demos
        .items
        .iter()
        .take(8)
        .map(|demo| {
            json!({
                "id": demo.id,
                "displayName": demo.display_name,
                "filename": demo.file_name,
                "mapName": demo.map_name,
                "status": demo.status,
                "teamA": demo.team_a_name,
                "teamB": demo.team_b_name,
                "scoreTeamA": demo.team_a_score,
                "scoreTeamB": demo.team_b_score,
                "matchDate": demo.match_date,
            })
        })
        .collect::<Vec<_>>();
    let recent_projects = projects
        .iter()
        .take(8)
        .map(|project| {
            json!({
                "id": project.id,
                "name": project.name,
                "revision": project.revision,
                "durationSeconds": project.document.duration_seconds,
                "trackCount": project.document.tracks.len(),
                "sourceDemoIds": project.document.settings.source_demo_ids,
                "updatedAt": project.updated_at,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "demoCount": demos.total,
        "recentDemos": recent_demos,
        "projectCount": projects.len(),
        "recentProjects": recent_projects,
    }))
}

pub(crate) fn workspace_context(
    workspace: &Value,
    project: &Project,
    input: &Value,
) -> Result<Value, String> {
    let detail = input
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or("summary");
    match detail {
        "summary" => Ok(json!({
            "workspace":workspace,
            "project":project_summary(project, workspace),
            "context":{
                "detail":"summary",
                "next":"Read detail='assets' to discover imported library media, including unused music. Read detail='timeline' with trackIds or clipIds for existing editable fields. Before creating text or caption clips, read detail='editing_reference' with topic='text' or 'caption' for a valid current-type example."
            }
        })),
        "markers" => {
            let offset = input.get("offset").map_or(Ok(0), |value| value.as_u64().ok_or("marker offset must be a non-negative integer"))?;
            let maximum = input.get("maximumMarkers").map_or(Ok(32), |value| value.as_u64().ok_or("maximumMarkers must be an integer"))?;
            if !(1..=64).contains(&maximum) { return Err("maximumMarkers must be between 1 and 64".to_owned()); }
            let offset = usize::try_from(offset).map_err(|_| "marker offset is too large")?;
            let maximum = usize::try_from(maximum).map_err(|_| "marker count is too large")?;
            let markers = project.document.markers.iter().skip(offset).take(maximum).collect::<Vec<_>>();
            let next = offset.saturating_add(markers.len());
            let context = json!({
                "project": {"id":project.id,"revision":project.revision,"markers":markers},
                "context":{"detail":"markers"}, "markerCount":project.document.markers.len(),
                "nextOffset":(next < project.document.markers.len()).then_some(next),
            });
            if serde_json::to_vec(&context).map_err(|error| error.to_string())?.len() > 64 * 1024 {
                return Err("marker page exceeds 64 KiB; reduce maximumMarkers".to_owned());
            }
            Ok(context)
        }
        "timeline" => {
            let track_ids = optional_uuid_filter(input, "trackIds", 16)?;
            let clip_ids = optional_uuid_filter(input, "clipIds", 64)?;
            let mut project = project.clone();
            if let Some(track_ids) = &track_ids {
                project
                    .document
                    .tracks
                    .retain(|track| track_ids.contains(&track.id));
            }
            if let Some(clip_ids) = &clip_ids {
                for track in &mut project.document.tracks {
                    track.clips.retain(|clip| clip_ids.contains(&clip.id));
                }
                project
                    .document
                    .tracks
                    .retain(|track| !track.clips.is_empty());
            }
            Ok(json!({
                "workspace":workspace,
                "project":project,
                "context":{
                    "detail":"timeline",
                    "filtered":track_ids.is_some() || clip_ids.is_some(),
                    "trackIds":track_ids,
                    "clipIds":clip_ids,
                }
            }))
        }
        "editing_reference" => editing_reference(project, input),
        _ => Err(
            "read_workspace detail must be 'summary', 'markers', 'timeline', or 'editing_reference'"
                .to_owned(),
        ),
    }
}

pub(crate) async fn workspace_assets(
    storage: &vibe_cs_storage::Storage,
    project: &Project,
    input: &Value,
) -> Result<Value, String> {
    let query: AssetContextQuery = serde_json::from_value(input.clone())
        .map_err(|error| format!("invalid asset query: {error}"))?;
    let maximum = query.maximum_assets.unwrap_or(32);
    if !(1..=64).contains(&maximum)
        || query
            .asset_ids
            .as_ref()
            .is_some_and(|ids| ids.is_empty() || ids.len() > 64)
    {
        return Err("maximumAssets and assetIds must contain 1 to 64 entries".to_owned());
    }
    let mut assets = if let Some(ids) = query.asset_ids {
        let mut assets = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(asset) = storage
                .get_asset(id)
                .await
                .map_err(|error| format!("unable to read media asset: {error}"))?
                .filter(|asset| asset.project_id.is_none_or(|owner| owner == project.id))
            {
                assets.push(asset);
            }
        }
        assets
    } else {
        let mut owned = storage
            .list_assets(Some(project.id))
            .await
            .map_err(|error| format!("unable to read Project media library: {error}"))?;
        let all = storage
            .list_assets(None)
            .await
            .map_err(|error| format!("unable to read global media library: {error}"))?;
        for asset in all {
            if asset.project_id.is_none() && !owned.iter().any(|item| item.id == asset.id) {
                owned.push(asset);
            }
        }
        owned
    };
    let name = query.name.as_deref().map(|name| name.trim().to_lowercase());
    assets.retain(|asset| {
        name.as_ref()
            .is_none_or(|name| asset.name.to_lowercase().contains(name))
            && query
                .kind
                .as_ref()
                .is_none_or(|kind| asset.kind.eq_ignore_ascii_case(kind.trim()))
    });
    assets.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    let matched_count = assets.len();
    let offset = query.offset.unwrap_or(0);
    let items = assets
        .into_iter()
        .skip(offset)
        .take(maximum)
        .map(|asset| {
            json!({
                "id":asset.id, "name":asset.name, "kind":asset.kind,
                "durationSeconds":asset.duration_seconds, "createdAt":asset.created_at,
                "status":match asset.metadata_status {
                    vibe_cs_domain::MediaMetadataStatus::Pending => "pending",
                    vibe_cs_domain::MediaMetadataStatus::Ready => "ready",
                    vibe_cs_domain::MediaMetadataStatus::Unavailable { .. } => "unavailable",
                },
            })
        })
        .collect::<Vec<_>>();
    let next_offset = offset.saturating_add(items.len());
    Ok(json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{
            "detail":"assets", "statusMeaning":"stored import/metadata state, not a delivery or file-existence guarantee",
            "next":"Use name/kind or assetIds to narrow results; use nextOffset for the next page. Results are newest first and include assets not placed on the timeline. Read timeline fields before placing media."
        },
        "assets":items, "matchedCount":matched_count,
        "nextOffset":(next_offset < matched_count).then_some(next_offset),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AssetContextQuery {
    #[serde(rename = "detail")]
    _detail: String,
    name: Option<String>,
    kind: Option<String>,
    asset_ids: Option<Vec<Uuid>>,
    maximum_assets: Option<usize>,
    offset: Option<usize>,
}

fn project_summary(project: &Project, workspace: &Value) -> Value {
    let focused = workspace.get("selectedClipId").and_then(Value::as_str);
    let selected = workspace.get("selectedClipIds").and_then(Value::as_array);
    let targets = workspace.get("targetTrackIds").and_then(Value::as_array);
    let clip_priority = |clip: &TimelineClip| {
        let id = clip.id.to_string();
        if focused == Some(id.as_str()) {
            0
        } else if selected
            .is_some_and(|ids| ids.iter().any(|value| value.as_str() == Some(id.as_str())))
        {
            1
        } else {
            2
        }
    };
    let mut ordered_tracks = project.document.tracks.iter().collect::<Vec<_>>();
    ordered_tracks.sort_by_key(|track| {
        let selection = track.clips.iter().map(clip_priority).min().unwrap_or(2);
        if selection < 2 {
            selection
        } else if targets.is_some_and(|ids| {
            ids.iter()
                .any(|value| value.as_str() == Some(track.id.to_string().as_str()))
        }) {
            2
        } else if track.id == project.document.story_track_id {
            3
        } else {
            4
        }
    });
    let (planned, takes, assets, sequences) = project
        .document
        .tracks
        .iter()
        .flat_map(|track| &track.clips)
        .fold((0_usize, 0_usize, 0_usize, 0_usize), |mut counts, clip| {
            match clip.material {
                TimelineClipMaterial::Planned => counts.0 += 1,
                TimelineClipMaterial::Take { .. } => counts.1 += 1,
                TimelineClipMaterial::Asset { .. } => counts.2 += 1,
                TimelineClipMaterial::Sequence { .. } => counts.3 += 1,
            }
            counts
        });
    let mut remaining_clips = MAXIMUM_SUMMARY_CLIPS;
    let tracks = ordered_tracks
        .into_iter()
        .take(MAXIMUM_SUMMARY_TRACKS)
        .map(|track| {
            let clip_limit = remaining_clips.min(MAXIMUM_SUMMARY_CLIPS_PER_TRACK);
            let mut ordered_clips = track.clips.iter().collect::<Vec<_>>();
            ordered_clips.sort_by_key(|clip| clip_priority(clip));
            let clips = ordered_clips
                .into_iter()
                .take(clip_limit)
                .map(|clip| {
                    let material = match clip.material {
                        TimelineClipMaterial::Planned => "planned",
                        TimelineClipMaterial::Take { .. } => "take",
                        TimelineClipMaterial::Asset { .. } => "asset",
                        TimelineClipMaterial::Sequence { .. } => "sequence",
                    };
                    json!({
                        "id":clip.id,
                        "name":bounded_chars(&clip.name, 256),
                        "material":material,
                        "enabled":clip.placement.enabled,
                        "start":clip.placement.start,
                        "duration":clip.placement.duration,
                    })
                })
                .collect::<Vec<_>>();
            remaining_clips = remaining_clips.saturating_sub(clips.len());
            json!({
                "id":track.id,
                "name":bounded_chars(&track.name, 256),
                "kind":track.kind,
                "order":track.order,
                "muted":track.muted,
                "locked":track.locked,
                "hidden":track.hidden,
                "clips":clips,
                "clipCount":track.clips.len(),
                "clipsTruncated":clips.len() < track.clips.len(),
            })
        })
        .collect::<Vec<_>>();
    let markers = project
        .document
        .markers
        .iter()
        .take(MAXIMUM_SUMMARY_MARKERS)
        .take_while(|marker| serde_json::to_vec(marker).is_ok_and(|json| json.len() <= 2048))
        .collect::<Vec<_>>();
    json!({
        "id":project.id,
        "name":bounded_chars(&project.name, 256),
        "revision":project.revision,
        "timeline":{
            "width":project.document.width,
            "height":project.document.height,
            "fps":project.document.fps,
            "durationSeconds":project.document.duration_seconds,
            "storyTrackId":project.document.story_track_id,
            "trackCount":project.document.tracks.len(),
            "tracksTruncated":tracks.len() < project.document.tracks.len(),
            "tracks":tracks,
            "markerCount":project.document.markers.len(),
            "markersTruncated":markers.len() < project.document.markers.len(),
            "markers":markers,
        },
        "material":{
            "planned":planned,
            "takes":takes,
            "assets":assets,
            "sequences":sequences,
        },
        "sourceDemoIds":project.document.settings.source_demo_ids,
    })
}
