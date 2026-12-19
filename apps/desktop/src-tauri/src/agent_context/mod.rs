mod coverage;
mod history;
mod reference;
mod workspace;

#[cfg(test)]
mod tests;

use serde_json::Value;
use uuid::Uuid;

#[cfg(test)]
pub(crate) use coverage::clip_event_coverage;
pub(crate) use coverage::{
    demo_evidence_with_capture_bounds, timeline_event_coverage, workspace_event_coverage,
};
pub(crate) use history::model_history;
pub(crate) use workspace::{
    app_overview_context, app_turn_context, turn_context, workspace_assets, workspace_context,
};

pub(super) fn optional_uuid_filter(
    input: &Value,
    key: &str,
    maximum: usize,
) -> Result<Option<Vec<Uuid>>, String> {
    let Some(values) = input.get(key) else {
        return Ok(None);
    };
    let values = values
        .as_array()
        .ok_or_else(|| format!("read_workspace {key} must be an array"))?;
    if values.is_empty() || values.len() > maximum {
        return Err(format!(
            "read_workspace {key} must contain 1 to {maximum} identifiers"
        ));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(|| format!("read_workspace {key} contains an invalid identifier"))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

pub(super) fn bounded_chars(value: &str, maximum: usize) -> String {
    let mut characters = value.chars();
    let bounded = characters.by_ref().take(maximum).collect::<String>();
    if characters.next().is_some() {
        format!("{bounded}…")
    } else {
        bounded
    }
}
