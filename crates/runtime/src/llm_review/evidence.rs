use std::collections::{BTreeSet, HashSet};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vibe_cs_application::{LlmReviewRequest, ReviewScope};
use vibe_cs_domain::{DomainError, MatchAnalysis};

const MAXIMUM_CONTEXT_BYTES: usize = 128 * 1024;
const MAXIMUM_HIGHLIGHTS: usize = 24;
const MAXIMUM_PLAYERS: usize = 64;
const MAXIMUM_ROUNDS: usize = 128;
const MAXIMUM_MATCHUPS: usize = 128;
const MAXIMUM_EVIDENCE_COMPONENT_BYTES: usize = 110;

#[derive(Debug)]
pub(super) struct PreparedEvidence {
    pub(super) json: String,
    pub(super) sha256: String,
    pub(super) allowed_ids: BTreeSet<String>,
    pub(super) selected_highlight_ids: Vec<String>,
}

pub(super) fn normalized_player_id(request: &LlmReviewRequest) -> Option<String> {
    request
        .player_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(super) fn build_evidence(
    analysis: &MatchAnalysis,
    request: &LlmReviewRequest,
) -> Result<PreparedEvidence, DomainError> {
    validate_request(request)?;
    let player_id = normalized_player_id(request);
    if let Some(player_id) = &player_id
        && !analysis
            .players
            .iter()
            .any(|player| player.steam_id == *player_id)
    {
        return Err(DomainError::InvalidInput(
            "selected player is not present in this analysis".to_owned(),
        ));
    }

    let requested_highlights = request
        .highlight_ids
        .iter()
        .map(|id| id.trim())
        .collect::<HashSet<_>>();
    if let Some(missing) = requested_highlights.iter().find(|id| {
        !analysis
            .highlights
            .iter()
            .any(|highlight| highlight.id.as_str() == **id)
    }) {
        return Err(DomainError::InvalidInput(format!(
            "highlight {missing} is not present in this analysis"
        )));
    }

    let highlights = analysis
        .highlights
        .iter()
        .filter(|highlight| match request.scope {
            ReviewScope::Match => true,
            ReviewScope::Highlights => {
                (requested_highlights.is_empty()
                    || requested_highlights.contains(highlight.id.as_str()))
                    && player_id
                        .as_ref()
                        .is_none_or(|id| highlight.player_id == *id)
            }
            ReviewScope::Player => {
                player_id
                    .as_ref()
                    .is_some_and(|id| highlight.player_id == *id)
                    && (requested_highlights.is_empty()
                        || requested_highlights.contains(highlight.id.as_str()))
            }
        })
        .take(if request.scope == ReviewScope::Match {
            64
        } else {
            MAXIMUM_HIGHLIGHTS
        })
        .collect::<Vec<_>>();
    if request.scope == ReviewScope::Highlights && highlights.is_empty() {
        return Err(DomainError::InvalidInput(
            "the requested highlight selection is empty".to_owned(),
        ));
    }
    if request.scope == ReviewScope::Player
        && !requested_highlights.is_empty()
        && highlights.len() != requested_highlights.len()
    {
        return Err(DomainError::InvalidInput(
            "player review contains a highlight owned by another player".to_owned(),
        ));
    }

    let selected_rounds = if request.scope == ReviewScope::Highlights {
        highlights
            .iter()
            .map(|highlight| highlight.round)
            .collect::<HashSet<_>>()
    } else {
        HashSet::new()
    };
    let rounds = analysis
        .rounds
        .iter()
        .filter(|round| selected_rounds.is_empty() || selected_rounds.contains(&round.number))
        .take(MAXIMUM_ROUNDS)
        .map(|round| {
            json!({
                "evidence_id": format!("round:{}", round.number),
                "number": round.number,
                "winner": round.winner,
                "reason": round.reason,
                "team_a_score": round.team_a_score,
                "team_b_score": round.team_b_score,
            })
        })
        .collect::<Vec<_>>();
    let players = analysis
        .players
        .iter()
        .filter(|player| {
            request.scope != ReviewScope::Player
                || player_id.as_ref().is_some_and(|id| player.steam_id == *id)
        })
        .take(MAXIMUM_PLAYERS)
        .collect::<Vec<_>>();
    let insights = analysis.derived_insights();
    let scoped_insights = match request.scope {
        ReviewScope::Match => json!({
            "availability": { "evidence_id": "insight:availability", "value": insights.availability },
            "round_economy": { "evidence_id": "insight:economy", "value": insights.round_economy.into_iter().take(MAXIMUM_ROUNDS).collect::<Vec<_>>() },
            "player_utility": { "evidence_id": "insight:utility", "value": insights.player_utility.into_iter().take(MAXIMUM_PLAYERS).collect::<Vec<_>>() },
            "matchups": { "evidence_id": "insight:matchups", "value": insights.matchups.into_iter().take(MAXIMUM_MATCHUPS).collect::<Vec<_>>() },
        }),
        ReviewScope::Highlights => json!({
            "availability": { "evidence_id": "insight:availability", "value": insights.availability },
        }),
        ReviewScope::Player => json!({
            "availability": { "evidence_id": "insight:availability", "value": insights.availability },
            "player_utility": { "evidence_id": "insight:utility", "value": insights.player_utility.into_iter()
                .filter(|item| player_id.as_ref().is_some_and(|id| item.player_id == *id))
                .collect::<Vec<_>>() },
            "matchups": { "evidence_id": "insight:matchups", "value": insights.matchups.into_iter()
                .filter(|item| player_id.as_ref().is_some_and(|id| item.player_id == *id || item.opponent_id == *id))
                .take(MAXIMUM_MATCHUPS)
                .collect::<Vec<_>>() },
        }),
    };

    let mut allowed_ids = BTreeSet::from([format!("demo:{}", analysis.demo_id)]);
    allowed_ids.extend(
        analysis
            .teams
            .iter()
            .take(8)
            .map(|team| format!("team:{}", safe_evidence_component(&team.side))),
    );
    allowed_ids.extend(
        players
            .iter()
            .map(|player| format!("player:{}", safe_evidence_component(&player.steam_id))),
    );
    allowed_ids.extend(
        rounds
            .iter()
            .filter_map(|round| round.get("number").and_then(Value::as_u64))
            .map(|number| format!("round:{number}")),
    );
    allowed_ids.extend(
        highlights
            .iter()
            .map(|highlight| format!("highlight:{}", safe_evidence_component(&highlight.id))),
    );
    allowed_ids.insert("insight:availability".to_owned());
    match request.scope {
        ReviewScope::Match => {
            allowed_ids.extend([
                "insight:economy".to_owned(),
                "insight:utility".to_owned(),
                "insight:matchups".to_owned(),
            ]);
        }
        ReviewScope::Player => {
            allowed_ids.extend(["insight:utility".to_owned(), "insight:matchups".to_owned()]);
        }
        ReviewScope::Highlights => {}
    }
    let selected_highlight_ids = if request.scope == ReviewScope::Match {
        Vec::new()
    } else {
        highlights
            .iter()
            .map(|highlight| highlight.id.clone())
            .collect()
    };
    let evidence = json!({
        "scope": request.scope,
        "demo": {
            "evidence_id": format!("demo:{}", analysis.demo_id),
            "id": analysis.demo_id,
            "map_name": analysis.map_name,
            "tick_rate": analysis.tick_rate,
            "duration_seconds": analysis.duration_seconds,
        },
        "teams": analysis.teams.iter().take(8).map(|team| json!({
            "evidence_id": format!("team:{}", safe_evidence_component(&team.side)),
            "name": team.name,
            "side": team.side,
            "score": team.score,
            "players": team.players,
        })).collect::<Vec<_>>(),
        "players": players.iter().map(|player| json!({
            "evidence_id": format!("player:{}", safe_evidence_component(&player.steam_id)),
            "steam_id": player.steam_id,
            "name": player.name,
            "team": player.team,
            "kills": player.kills,
            "deaths": player.deaths,
            "assists": player.assists,
            "headshots": player.headshots,
            "damage": player.damage,
            "adr": player.adr,
            "kill_death_ratio": (player.deaths > 0)
                .then(|| f64::from(player.kills) / f64::from(player.deaths)),
            "score": player.score,
        })).collect::<Vec<_>>(),
        "rounds": rounds,
        "highlights": highlights.iter().map(|highlight| json!({
            "evidence_id": format!("highlight:{}", safe_evidence_component(&highlight.id)),
            "id": highlight.id,
            "player_id": highlight.player_id,
            "round": highlight.round,
            "kind": highlight.kind,
            "title": highlight.title,
            "description": highlight.description,
            "score": highlight.score,
            "tags": highlight.tags,
            "victims": highlight.victims,
        })).collect::<Vec<_>>(),
        "insights": scoped_insights,
        "evidence_catalog": allowed_ids,
    });
    let json = serde_json::to_string(&evidence)
        .map_err(|error| DomainError::Internal(format!("serialize review evidence: {error}")))?;
    if json.len() > MAXIMUM_CONTEXT_BYTES {
        return Err(DomainError::InvalidInput(
            "analysis evidence exceeds the safe review context limit".to_owned(),
        ));
    }
    let sha256 = sha256_hex(json.as_bytes());
    Ok(PreparedEvidence {
        json,
        sha256,
        allowed_ids,
        selected_highlight_ids,
    })
}

fn validate_request(request: &LlmReviewRequest) -> Result<(), DomainError> {
    let player_id = normalized_player_id(request);
    if request
        .player_id
        .as_ref()
        .is_some_and(|id| id.trim().is_empty() || id.len() > 256 || !is_safe_selector(id.trim()))
    {
        return Err(DomainError::InvalidInput("player_id is invalid".to_owned()));
    }
    if request.highlight_ids.len() > MAXIMUM_HIGHLIGHTS {
        return Err(DomainError::InvalidInput(format!(
            "at most {MAXIMUM_HIGHLIGHTS} highlights may be reviewed"
        )));
    }
    let mut unique = HashSet::with_capacity(request.highlight_ids.len());
    for highlight_id in &request.highlight_ids {
        let highlight_id = highlight_id.trim();
        if highlight_id.is_empty()
            || highlight_id.len() > 256
            || !is_safe_selector(highlight_id)
            || !unique.insert(highlight_id)
        {
            return Err(DomainError::InvalidInput(
                "highlight_ids contain an invalid or duplicate identifier".to_owned(),
            ));
        }
    }
    match request.scope {
        ReviewScope::Match if player_id.is_some() || !request.highlight_ids.is_empty() => {
            Err(DomainError::InvalidInput(
                "match review cannot include a player or highlight filter".to_owned(),
            ))
        }
        ReviewScope::Player if player_id.is_none() => Err(DomainError::InvalidInput(
            "player review requires player_id".to_owned(),
        )),
        _ => Ok(()),
    }
}

fn is_safe_selector(value: &str) -> bool {
    !value.chars().any(char::is_control)
}

fn is_safe_evidence_component(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-' | b'.'))
}

fn safe_evidence_component(value: &str) -> String {
    if value.len() <= MAXIMUM_EVIDENCE_COMPONENT_BYTES && is_safe_evidence_component(value) {
        value.to_owned()
    } else {
        format!("sha256-{}", sha256_hex(value.as_bytes()))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
