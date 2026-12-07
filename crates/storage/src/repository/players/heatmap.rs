use uuid::Uuid;
use vibe_cs_domain::{EventKind, MatchAnalysis, TimelineEvent};

use super::types::{PlayerHeatmapKind, ProjectedPlayerHeatPoint};

pub(super) const MAXIMUM_PLAYER_HEATMAP_POINTS: u64 = 5_000;

pub(super) fn collect_player_heatmap_points(
    analysis: &MatchAnalysis,
    steam_id: &str,
    filter: PlayerHeatmapKind,
    points: &mut Vec<ProjectedPlayerHeatPoint>,
    total: &mut u64,
) {
    let include_kills = matches!(filter, PlayerHeatmapKind::All | PlayerHeatmapKind::Kills);
    let include_deaths = matches!(filter, PlayerHeatmapKind::All | PlayerHeatmapKind::Deaths);
    for round in &analysis.rounds {
        for event in &round.events {
            if event.kind != EventKind::Kill {
                continue;
            }
            if include_kills
                && event.actor.as_deref() == Some(steam_id)
                && let Some(position) = kill_detail_position(event, "attacker")
            {
                *total = total.saturating_add(1);
                if *total <= MAXIMUM_PLAYER_HEATMAP_POINTS {
                    points.push(make_player_heat_point(
                        analysis.demo_id,
                        round.number,
                        event,
                        PlayerHeatmapKind::Kills,
                        position,
                    ));
                }
            }
            if include_deaths
                && event.target.as_deref() == Some(steam_id)
                && let Some(position) = kill_victim_position(event)
            {
                *total = total.saturating_add(1);
                if *total <= MAXIMUM_PLAYER_HEATMAP_POINTS {
                    points.push(make_player_heat_point(
                        analysis.demo_id,
                        round.number,
                        event,
                        PlayerHeatmapKind::Deaths,
                        position,
                    ));
                }
            }
        }
    }
}

fn make_player_heat_point(
    demo_id: Uuid,
    round: u32,
    event: &TimelineEvent,
    kind: PlayerHeatmapKind,
    position: [f64; 3],
) -> ProjectedPlayerHeatPoint {
    #[allow(clippy::cast_possible_truncation)]
    let floor = (position[2] / 256.0)
        .floor()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    ProjectedPlayerHeatPoint {
        demo_id,
        evidence_id: format!("demo:{demo_id}/event:{}", event.id),
        round,
        tick: event.tick,
        kind,
        x: position[0],
        y: position[1],
        floor,
    }
}

fn kill_victim_position(event: &TimelineEvent) -> Option<[f64; 3]> {
    kill_detail_position(event, "user").or_else(|| {
        let has_attacker_position = ["attacker_X", "attacker_Y", "attacker_Z"]
            .into_iter()
            .any(|key| event.detail.get(key).is_some());
        (!has_attacker_position)
            .then_some(event.position)
            .flatten()
            .filter(|position| position.iter().all(|coordinate| coordinate.is_finite()))
    })
}

fn kill_detail_position(event: &TimelineEvent, role: &str) -> Option<[f64; 3]> {
    let coordinate = |axis: char| {
        event
            .detail
            .get(format!("{role}_{axis}"))
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
    };
    Some([coordinate('X')?, coordinate('Y')?, coordinate('Z')?])
}
