mod cinematic;
mod lifecycle;
mod story;

use uuid::Uuid;
use vibe_cs_domain::HlaeCameraStyle;

use super::story::{StoryCameraIntent, StoryClipInput};

pub(super) fn story_input() -> StoryClipInput {
    StoryClipInput {
        name: "NiKo R7".to_owned(),
        demo_id: Uuid::from_u128(10),
        highlight_id: Some("7:niko:multi".to_owned()),
        player_id: "76561198041683378".to_owned(),
        start_tick: 1_000,
        end_tick: 1_400,
        pre_roll_seconds: 2.0,
        post_roll_seconds: 2.0,
        duration_seconds: 12.0,
        source_in_seconds: 0.0,
        camera_style: HlaeCameraStyle::Pov,
        camera_intent: StoryCameraIntent::PlayerPov,
        rationale: "keep the verified action".to_owned(),
        presentation: None,
    }
}
