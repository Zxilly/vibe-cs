use vibe_cs_domain::{DomainError, RecordedClip, RecordingRequest};

use super::PreparedRecording;

pub(super) async fn validate_clip(
    clip: &RecordedClip,
    item: &PreparedRecording,
) -> Result<(), DomainError> {
    validate_clip_request_identity(clip, &item.request)?;
    if clip.demo_id != Some(item.demo.id) {
        return Err(DomainError::InvalidInput(
            "recording backend returned a clip for another demo".to_owned(),
        ));
    }
    if !clip.duration_seconds.is_finite() || clip.duration_seconds <= 0.0 {
        return Err(DomainError::InvalidInput(
            "recording backend returned an invalid clip duration".to_owned(),
        ));
    }
    crate::hlae_recording::validate_managed_hlae_clip_path(clip)?;
    let metadata = tokio::fs::metadata(&clip.path)
        .await
        .map_err(|error| DomainError::Internal(format!("recorded clip is unavailable: {error}")))?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(DomainError::Internal(
            "recording backend did not produce a non-empty clip file".to_owned(),
        ));
    }
    Ok(())
}

pub(super) async fn validate_recovered_clip(
    clip: &RecordedClip,
    request: &RecordingRequest,
) -> Result<(), DomainError> {
    validate_clip_request_identity(clip, request)?;
    if clip.demo_id != Some(request.demo_id) {
        return Err(DomainError::InvalidInput(
            "recovered recording clip belongs to another demo".to_owned(),
        ));
    }
    if !clip.duration_seconds.is_finite() || clip.duration_seconds <= 0.0 {
        return Err(DomainError::InvalidInput(
            "recovered recording clip has an invalid duration".to_owned(),
        ));
    }
    crate::hlae_recording::validate_managed_hlae_clip_path(clip)?;
    let metadata = tokio::fs::metadata(&clip.path).await.map_err(|error| {
        DomainError::Internal(format!("recovered clip is unavailable: {error}"))
    })?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(DomainError::Internal(
            "recovered clip is not a non-empty regular file".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_clip_request_identity(
    clip: &RecordedClip,
    request: &RecordingRequest,
) -> Result<(), DomainError> {
    let request_id = request.id.ok_or_else(|| {
        DomainError::InvalidInput(
            "recording request has no durable identity for clip publication".to_owned(),
        )
    })?;
    if clip
        .metadata
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        != Some(request_id.to_string().as_str())
    {
        return Err(DomainError::InvalidInput(
            "recording backend returned a clip without the exact request identity".to_owned(),
        ));
    }
    Ok(())
}

pub(super) async fn cleanup_unpublished_clip(
    clip: &RecordedClip,
    primary: DomainError,
) -> DomainError {
    if let Some(result) = crate::hlae_recording::remove_managed_hlae_unpublished_clip(clip).await {
        return match result {
            Ok(()) => primary,
            Err(cleanup) => DomainError::CleanupFailed(format!(
                "{primary}; managed recording cleanup also failed: {cleanup}"
            )),
        };
    }
    match tokio::fs::remove_file(&clip.path).await {
        Ok(()) => tracing::info!(clip_id = %clip.id, "removed cancelled unpublished clip"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return primary,
        Err(error) => {
            return DomainError::CleanupFailed(format!(
                "{primary}; unpublished clip cleanup also failed: {error}"
            ));
        }
    }
    primary
}
