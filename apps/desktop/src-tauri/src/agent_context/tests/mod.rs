mod coverage;
mod history;
mod workspace;

use chrono::Utc;
use uuid::Uuid;
use vibe_cs_domain::{
    AgentSessionEntry, AgentToolCall, AgentTurnStatus, EditingDocument, EditingDocumentSettings,
    Project, TimelineTrack, TrackKind,
};

pub(super) fn user(content: &str) -> AgentSessionEntry {
    AgentSessionEntry::User {
        id: Uuid::new_v4(),
        at: Utc::now(),
        content: content.to_owned(),
    }
}

pub(super) fn assistant(
    request_id: Uuid,
    status: AgentTurnStatus,
    content: &str,
    tool_calls: Vec<AgentToolCall>,
) -> AgentSessionEntry {
    AgentSessionEntry::Assistant {
        id: Uuid::new_v4(),
        at: Utc::now(),
        content: content.to_owned(),
        tool_calls,
        status: Some(status),
        request_id: Some(request_id),
        retry_of: None,
        error: None,
        metadata: None,
    }
}

pub(super) fn project() -> Project {
    let story_track_id = Uuid::from_u128(10);
    Project {
        id: Uuid::from_u128(1),
        name: "NiKo montage".to_owned(),
        revision: 7,
        document: EditingDocument {
            width: 1920,
            height: 1080,
            fps: 60,
            duration_seconds: 180.0,
            story_track_id,
            tracks: vec![
                TimelineTrack {
                    id: story_track_id,
                    name: "Story".to_owned(),
                    kind: TrackKind::Video,
                    order: 0,
                    muted: false,
                    solo: false,
                    volume: 1.0,
                    pan: 0.0,
                    keyframes: Vec::new(),
                    locked: false,
                    hidden: false,
                    clips: Vec::new(),
                },
                TimelineTrack {
                    id: Uuid::from_u128(11),
                    name: "Music".to_owned(),
                    kind: TrackKind::Audio,
                    order: 1,
                    muted: false,
                    solo: false,
                    volume: 1.0,
                    pan: 0.0,
                    keyframes: Vec::new(),
                    locked: false,
                    hidden: false,
                    clips: Vec::new(),
                },
            ],
            markers: Vec::new(),
            settings: EditingDocumentSettings::default(),
        },
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}
