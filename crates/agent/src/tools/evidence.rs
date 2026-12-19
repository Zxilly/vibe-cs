use serde_json::{Value, json};

fn optional_string(input: &Value, key: &str, maximum: usize) -> Result<Option<String>, String> {
    let Some(value) = input.get(key) else {
        return Ok(None);
    };
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= maximum)
        .map(|value| Some(value.to_owned()))
        .ok_or_else(|| format!("invalid {key} value"))
}

fn optional_string_array(
    input: &Value,
    key: &str,
    maximum: usize,
) -> Result<Option<Vec<String>>, String> {
    let Some(values) = input.get(key).and_then(Value::as_array) else {
        return if input.get(key).is_none() {
            Ok(None)
        } else {
            Err(format!("{key} must be an array"))
        };
    };
    if values.is_empty() || values.len() > maximum {
        return Err(format!("{key} must contain 1 to {maximum} values"));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= 200)
                .map(ToOwned::to_owned)
                .ok_or_else(|| format!("invalid {key} value"))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Filter one authoritative Demo or series analysis through the public Agent evidence vocabulary.
///
/// # Errors
///
/// Returns an error when the analysis is unavailable, a query field is malformed,
/// or no player satisfies the supplied selectors in the current series.
pub fn query_demo_evidence(analysis: &Value, input: &Value) -> Result<Value, String> {
    let source = analysis
        .as_object()
        .ok_or_else(|| "Demo analysis is unavailable".to_owned())?;
    let player_id = optional_string(input, "playerId", 64)?;
    let player_name = optional_string(input, "playerName", 128)?;
    let requested_demo_ids = optional_string_array(input, "demoIds", 16)?
        .map(|values| values.into_iter().collect::<std::collections::HashSet<_>>());
    let requested_kinds = optional_string_array(input, "kinds", 32)?.map(|values| {
        values
            .into_iter()
            .map(|value| value.to_ascii_lowercase())
            .collect::<std::collections::HashSet<_>>()
    });
    let maximum = input
        .get("maximumHighlights")
        .map_or(Ok(64_usize), |value| {
            value
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .filter(|value| (1..=128).contains(value))
                .ok_or_else(|| "maximumHighlights must be between 1 and 128".to_owned())
        })?;

    let players = source
        .get("players")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let matched_player_ids = if player_id.is_some() || player_name.is_some() {
        players
            .iter()
            .filter(|player| {
                player_id.as_ref().is_none_or(|id| {
                    player.get("steam_id").and_then(Value::as_str) == Some(id.as_str())
                }) && player_name.as_ref().is_none_or(|name| {
                    player
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
                })
            })
            .filter_map(|player| {
                player
                    .get("steam_id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if (player_id.is_some() || player_name.is_some()) && matched_player_ids.is_empty() {
        return Err("requested player is not present in this Demo series".to_owned());
    }
    let matched_player_ids = matched_player_ids
        .into_iter()
        .collect::<std::collections::HashSet<_>>();

    let mut highlights = source
        .get("highlights")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|highlight| {
            (matched_player_ids.is_empty()
                || highlight
                    .get("player_id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| matched_player_ids.contains(id)))
                && requested_demo_ids.as_ref().is_none_or(|ids| {
                    highlight
                        .get("demo_id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| ids.contains(id))
                })
                && requested_kinds.as_ref().is_none_or(|kinds| {
                    highlight
                        .get("kind")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| kinds.contains(&kind.to_ascii_lowercase()))
                })
        })
        .cloned()
        .collect::<Vec<_>>();
    highlights.sort_by(|left, right| {
        right
            .get("score")
            .and_then(Value::as_f64)
            .unwrap_or_default()
            .total_cmp(
                &left
                    .get("score")
                    .and_then(Value::as_f64)
                    .unwrap_or_default(),
            )
            .then_with(|| {
                left.get("demo_id")
                    .and_then(Value::as_str)
                    .cmp(&right.get("demo_id").and_then(Value::as_str))
            })
            .then_with(|| {
                left.get("start_tick")
                    .and_then(Value::as_u64)
                    .cmp(&right.get("start_tick").and_then(Value::as_u64))
            })
    });
    let matched_highlight_count = highlights.len();
    highlights.truncate(maximum);
    let selected_players = if matched_player_ids.is_empty() {
        players
    } else {
        players
            .into_iter()
            .filter(|player| {
                player
                    .get("steam_id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| matched_player_ids.contains(id))
            })
            .collect()
    };
    let section = optional_string(input, "section", 32)?;
    let round_filter = input
        .get("round")
        .map(|value| {
            value
                .as_u64()
                .ok_or_else(|| "round must be a positive integer".to_owned())
        })
        .transpose()?;
    let mut result = source.clone();
    result.insert("players".to_owned(), Value::Array(selected_players));
    match section.as_deref() {
        None | Some("highlights") => {
            result.insert("highlights".to_owned(), Value::Array(highlights));
            result.insert("rounds".to_owned(), Value::Array(Vec::new()));
            result.insert("insights".to_owned(), Value::Null);
        }
        Some("overview_and_rounds") => {
            let mut rounds = source
                .get("rounds")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(round_number) = round_filter {
                rounds.retain(|round| {
                    round
                        .get("number")
                        .or_else(|| round.get("round"))
                        .and_then(Value::as_u64)
                        == Some(round_number)
                });
            } else {
                for round in &mut rounds {
                    if let Some(obj) = round.as_object_mut() {
                        let event_count = obj
                            .get("events")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len);
                        obj.remove("events");
                        obj.insert("event_count".to_owned(), json!(event_count));
                    }
                }
            }
            result.insert("rounds".to_owned(), Value::Array(rounds));
            result.insert("highlights".to_owned(), Value::Array(Vec::new()));
            result.insert("insights".to_owned(), Value::Null);
        }
        Some("economy_and_utility") => {
            result.insert("rounds".to_owned(), Value::Array(Vec::new()));
            result.insert("highlights".to_owned(), Value::Array(Vec::new()));
            let economy = source
                .get("insights")
                .and_then(|ins| ins.get("round_economy"))
                .or_else(|| source.get("round_economy"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            let utility = source
                .get("insights")
                .and_then(|ins| ins.get("player_utility"))
                .or_else(|| source.get("player_utility"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            result.insert(
                "insights".to_owned(),
                json!({
                    "round_economy": economy,
                    "player_utility": utility,
                }),
            );
        }
        Some("duels_and_events") => {
            let mut rounds = source
                .get("rounds")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(round_number) = round_filter {
                rounds.retain(|round| {
                    round
                        .get("number")
                        .or_else(|| round.get("round"))
                        .and_then(Value::as_u64)
                        == Some(round_number)
                });
            }
            rounds.truncate(12);
            let matchups = source
                .get("insights")
                .and_then(|ins| ins.get("matchups"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            result.insert("rounds".to_owned(), Value::Array(rounds));
            result.insert("highlights".to_owned(), Value::Array(Vec::new()));
            result.insert("insights".to_owned(), json!({ "matchups": matchups }));
        }
        Some(other) => {
            return Err(format!(
                "unsupported evidence section '{other}'; expected 'highlights', 'overview_and_rounds', 'economy_and_utility', or 'duels_and_events'"
            ));
        }
    }
    result.insert(
        "evidence_query".to_owned(),
        json!({
            "section": section.as_deref().unwrap_or("highlights"),
            "round": round_filter,
            "player_id": player_id,
            "player_name": player_name,
            "demo_ids": requested_demo_ids,
            "kinds": requested_kinds,
            "matched_highlight_count": matched_highlight_count,
            "returned_highlight_count": result.get("highlights").and_then(Value::as_array).map_or(0, Vec::len),
            "truncated": matched_highlight_count > maximum,
        }),
    );
    Ok(Value::Object(result))
}
