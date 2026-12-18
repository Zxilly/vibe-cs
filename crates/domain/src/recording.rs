mod presentation;
#[cfg(test)]
mod tests;

pub use presentation::*;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum JobStatus {
    #[default]
    Queued,
    Preparing,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}

impl JobStatus {
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Queued,
                Self::Preparing | Self::Cancelling | Self::Cancelled | Self::Failed
            ) | (
                Self::Preparing,
                Self::Running | Self::Cancelling | Self::Cancelled | Self::Failed
            ) | (
                Self::Running,
                Self::Cancelling | Self::Completed | Self::Failed
            ) | (Self::Cancelling, Self::Cancelled | Self::Failed)
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RecordingRequest {
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub id: Option<Uuid>,
    pub demo_id: Uuid,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub highlight_id: Option<String>,
    pub player_id: String,
    pub title: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub pre_roll_seconds: f64,
    pub post_roll_seconds: f64,
    pub victim_pov: bool,
    #[serde(default)]
    pub camera_style: crate::HlaeCameraStyle,
    #[serde(default)]
    pub camera_keys: Vec<crate::FreeCameraKey>,
    /// Per-shot capture presentation. `None` means "use the global
    /// [`crate::RecordingDefaults`]" and is the shape of every document written
    /// before this field existed, which is why it is `#[serde(default)]`
    /// despite `deny_unknown_fields` on the rest of the struct.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub presentation: Option<RecordingPresentation>,
}

fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DirectorShotKind {
    Player,
    VictimReaction,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[ts(export)]
pub struct DirectorShot {
    pub demo_id: Uuid,
    pub source_item_ids: Vec<Uuid>,
    pub player_id: String,
    pub kind: DirectorShotKind,
    pub start_tick: u64,
    pub end_tick: u64,
    pub score: f64,
    pub evidence: Vec<String>,
    pub explanation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[ts(export)]
pub struct DirectorPlan {
    pub shots: Vec<DirectorShot>,
    pub warnings: Vec<String>,
    pub source_item_count: usize,
    pub merged_item_count: usize,
    pub victim_reaction_count: usize,
    pub unresolved_victim_requests: usize,
}

impl RecordingRequest {
    /// Validate the transport-independent timing constraints before planning.
    ///
    /// # Errors
    ///
    /// Returns [`crate::DomainError::InvalidInput`] when the player, tick
    /// window or pre/post-roll values are invalid.
    pub fn validate(&self) -> Result<(), crate::DomainError> {
        if self.player_id.trim().is_empty() {
            return Err(crate::DomainError::InvalidInput(
                "player_id cannot be empty".to_owned(),
            ));
        }
        if self.end_tick <= self.start_tick {
            return Err(crate::DomainError::InvalidInput(
                "end_tick must be greater than start_tick".to_owned(),
            ));
        }
        if !self.pre_roll_seconds.is_finite()
            || !self.post_roll_seconds.is_finite()
            || self.pre_roll_seconds < 0.0
            || self.post_roll_seconds < 0.0
            || self.pre_roll_seconds > 60.0
            || self.post_roll_seconds > 60.0
        {
            return Err(crate::DomainError::InvalidInput(
                "pre-roll and post-roll must be finite values from 0 to 60 seconds".to_owned(),
            ));
        }
        if self.camera_style == crate::HlaeCameraStyle::Free
            && (!(1..=4093).contains(&self.camera_keys.len())
                || self
                    .camera_keys
                    .windows(2)
                    .any(|pair| pair[0].tick >= pair[1].tick)
                || self.camera_keys.iter().any(|key| {
                    key.tick > i32::MAX as u64
                        || [key.x, key.y, key.z]
                            .iter()
                            .any(|value| value.abs() > 1_000_000.0)
                        || !(10.0..=170.0).contains(&key.fov)
                        || ![key.x, key.y, key.z, key.pitch, key.yaw, key.roll]
                            .into_iter()
                            .all(f64::is_finite)
                }))
        {
            return Err(crate::DomainError::InvalidInput(
                "free camera requires 1..4093 finite keys in increasing tick order with FOV 10..170"
                    .to_owned(),
            ));
        }
        if self.victim_pov && self.camera_style != crate::HlaeCameraStyle::Pov {
            return Err(crate::DomainError::InvalidInput(
                "victim POV cannot be combined with cinematic camera movement".to_owned(),
            ));
        }
        if let Some(presentation) = &self.presentation {
            presentation.validate_for(self.camera_style)?;
        }
        Ok(())
    }

    /// Fingerprints the footage-producing specification of this request.
    /// Request identity and display title are intentionally excluded: changing
    /// either does not make already captured frames incompatible with a shot.
    ///
    /// # Errors
    ///
    /// Returns an internal error only when the closed specification document
    /// cannot be serialized.
    pub fn spec_fingerprint(&self) -> Result<String, crate::DomainError> {
        // Untagged, low-bitrate sources lose detail before the first edit.
        // Only reuse recordings produced with the current intermediate format.
        let mut document = serde_json::json!({
            "recording_format": "native_resolution_h264_bt709_half_bpp",
            "diagnostic_overlays": false,
            "camera_clock": "live_demo_tick_clock",
            "timing": "frame_index_with_pcm_tail_alignment",
            "demo_id": self.demo_id,
            "highlight_id": self.highlight_id,
            "player_id": self.player_id,
            "start_tick": self.start_tick,
            "end_tick": self.end_tick,
            "pre_roll_seconds": self.pre_roll_seconds,
            "post_roll_seconds": self.post_roll_seconds,
            "victim_pov": self.victim_pov,
            "camera_style": self.camera_style,
            "presentation": self.presentation,
        });
        if self.camera_style == crate::HlaeCameraStyle::Free {
            document["camera_keys"] = serde_json::json!(self.camera_keys);
        }
        let bytes = serde_json::to_vec(&document).map_err(|error| {
            crate::DomainError::Internal(format!(
                "recording specification could not be serialized: {error}"
            ))
        })?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RecordingJob {
    pub id: Uuid,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub retry_of: Option<Uuid>,
    pub status: JobStatus,
    pub items: Vec<RecordingRequest>,
    pub current_index: usize,
    pub progress: f64,
    pub message: String,
    pub outputs: Vec<RecordedClip>,
    /// Why a failed job failed, classified. `message` carries the stage the
    /// job was in when it stopped and doubles as the failure text, which is
    /// why there is no separate `error` here — see [`crate::JobFailureCode`].
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub error_code: Option<crate::JobFailureCode>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl RecordingJob {
    /// Returns the exact unpublished suffix that may be retried as a new job.
    ///
    /// Every published prefix clip must prove which request produced it. A
    /// missing or changed request identity makes recovery ambiguous and is
    /// rejected rather than replaying an unknown portion of the job.
    ///
    /// # Errors
    ///
    /// Returns [`crate::DomainError::Conflict`] unless this is a failed or
    /// cancelled job with a valid unpublished suffix and an exact durable
    /// request identity for every already-published clip.
    pub fn retryable_suffix(&self) -> Result<&[RecordingRequest], crate::DomainError> {
        if !matches!(self.status, JobStatus::Failed | JobStatus::Cancelled) {
            return Err(crate::DomainError::Conflict(
                "only failed or cancelled recording jobs can be retried".to_owned(),
            ));
        }
        if self.outputs.len() > self.current_index || self.current_index >= self.items.len() {
            return Err(crate::DomainError::Conflict(
                "recording retry cursor does not identify an unpublished suffix".to_owned(),
            ));
        }
        for (request, clip) in self.items.iter().zip(&self.outputs) {
            let request_id = request.id.ok_or_else(|| {
                crate::DomainError::Conflict(
                    "published recording request has no durable identity".to_owned(),
                )
            })?;
            let expected = request_id.to_string();
            if clip
                .metadata
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                != Some(expected.as_str())
            {
                return Err(crate::DomainError::Conflict(
                    "published recording clip does not match its request identity".to_owned(),
                ));
            }
        }
        Ok(&self.items[self.outputs.len()..])
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RecordedClip {
    pub id: Uuid,
    pub path: String,
    pub title: String,
    pub duration_seconds: f64,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub demo_id: Option<Uuid>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub player_name: Option<String>,
    pub category: String,
    pub tags: Vec<String>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
}
