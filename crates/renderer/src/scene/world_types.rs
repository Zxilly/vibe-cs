//! World entity, utility, combat event, camera sample, and complete frame snapshot types.

use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use crate::camera::{CameraMode, EyeOverride};

use super::player_types::{
    RenderCharmState, RenderFlashMode, RenderPaintState, RenderPlayerState, RenderStickerState,
    default_one,
};

/// A live inferno cell and when it first appeared relative to ignition.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderFireCell {
    pub position: [f32; 3],
    pub birth_sec: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderUtilityState {
    pub kind: String, // "smoke" | "molotov" | "incendiary" | "hegrenade" | "flashbang" | "decoy"
    pub position: [f32; 3],
    pub radius: f32,
    pub alpha: f32,
    pub flying: bool,

    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub team: Option<String>,
    #[serde(default)]
    pub age_sec: f32,
    #[serde(default)]
    pub duration_sec: Option<f32>,
    #[serde(default)]
    pub smoke_field: Option<Vec<u8>>,
    #[serde(default)]
    pub prev_smoke_field: Option<Vec<u8>>,
    #[serde(default = "default_one")]
    pub smoke_field_mix: f32,
    #[serde(default)]
    pub smoke_clock_sec: Option<f32>,
    #[serde(default)]
    pub smoke_color: Option<[f32; 3]>,
    #[serde(default)]
    pub fire_cells: Vec<RenderFireCell>,
    #[serde(default)]
    pub velocity: Option<[f32; 3]>,
    /// Sampled flight orientation in Source pitch, yaw and roll degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angles: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderTracerState {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub alpha: f32,
    #[serde(default)]
    pub age_sec: Option<f32>,
    #[serde(default)]
    pub player_id: Option<String>,
    #[serde(default)]
    pub weapon_item_def: Option<u32>,
    #[serde(default)]
    pub silenced: bool,
    #[serde(default)]
    pub shot_index: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderBombState {
    pub position: [f32; 3],
    pub phase: String, // "carried" | "dropped" | "planted" | "defused" | "exploded"
    #[serde(default)]
    pub planted_at_tick: Option<f64>,
    #[serde(default)]
    pub explode_at_tick: Option<f64>,
    #[serde(default)]
    pub holder_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderDroppedWeapon {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub item_def: Option<u32>,
    #[serde(default)]
    pub weapon: Option<String>,
    pub position: [f32; 3],
    #[serde(default)]
    pub angles: [f32; 3],
    #[serde(default)]
    pub paint: Option<RenderPaintState>,
    #[serde(default)]
    pub stickers: Vec<RenderStickerState>,
    #[serde(default)]
    pub stattrak: Option<u32>,
    #[serde(default)]
    pub nametag: Option<String>,
    #[serde(default)]
    pub charm: Option<RenderCharmState>,
}

/// Server packet coordinates for a hurt. Replaying a round must never
/// project an earlier hit from the players' current, interpolated poses.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderHitPose {
    pub victim_position: [f32; 3],
    pub victim_duck: f32,
    pub victim_yaw: f32,
    pub attacker_position: Option<[f32; 3]>,
    pub attacker_duck: f32,
    pub attacker_eye_z: Option<f32>,
    /// Same-tick effect dispatch retained after the short-lived tracer has expired.
    #[serde(skip)]
    pub blood_trace: Option<[[f32; 3]; 2]>,
    /// Selected once in hurt order so a seek retains the original burst cooldown.
    #[serde(skip)]
    pub(crate) screen_hit: Option<ScreenHitStyle>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ScreenHitStyle {
    Front,
    Rear { above: bool },
    Directional { edge: [f32; 2], facing: f32 },
    Simple,
}

/// Source origin and flight angles in degrees after recorded spread.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RenderFireRay {
    pub origin: [f32; 3],
    pub pitch: f32,
    pub yaw: f32,
    /// Zero-based burst index derived from all shots before sampling a viewport.
    #[serde(skip)]
    pub shot_index: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RenderCombatEvent {
    #[serde(rename_all = "camelCase")]
    Fire {
        tick: f64,
        player_id: String,
        #[serde(default)]
        weapon: Option<String>,
        #[serde(default)]
        weapon_item_def: Option<u32>,
        #[serde(default)]
        silenced: bool,
        ray: Option<RenderFireRay>,
    },
    #[serde(rename_all = "camelCase")]
    Impact {
        tick: f64,
        start: [f32; 3],
        end: [f32; 3],
    },
    #[serde(rename_all = "camelCase")]
    Hurt {
        tick: f64,
        victim_id: String,
        #[serde(default)]
        attacker_id: Option<String>,
        #[serde(default)]
        damage: f32,
        #[serde(default)]
        hitgroup: u32,
        #[serde(default)]
        headshot: bool,
        #[serde(default)]
        armor_damage: f32,
        hit_pose: Option<RenderHitPose>,
    },
    #[serde(rename_all = "camelCase")]
    Kill {
        tick: f64,
        victim_id: String,
        #[serde(default)]
        attacker_id: Option<String>,
        #[serde(default)]
        headshot: bool,
        #[serde(default)]
        hitgroup: Option<u32>,
        #[serde(default)]
        weapon: Option<String>,
        #[serde(default)]
        victim_position: Option<[f32; 3]>,
        #[serde(default)]
        attacker_position: Option<[f32; 3]>,
        #[serde(default)]
        ragdoll_velocity: Option<[f32; 3]>,
        #[serde(default)]
        ragdoll_force: Option<[f32; 3]>,
        #[serde(default)]
        force_is_direction: bool,
        #[serde(default)]
        death_yaw: Option<f32>,
        #[serde(default)]
        force_bone: Option<i32>,
        #[serde(default)]
        ragdoll_origin: Option<[f32; 3]>,
        #[serde(default)]
        impact_position: Option<[f32; 3]>,
    },
    #[serde(rename_all = "camelCase")]
    GrenadeDetonate {
        tick: f64,
        grenade: String,
        position: [f32; 3],
        #[serde(default)]
        team: Option<String>,
        #[serde(default)]
        extinguished_tick: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Breakable {
        tick: f64,
        entity_index: usize,
        position: [f32; 3],
        #[serde(default)]
        half_extents: Option<[f32; 3]>,
    },
    #[serde(rename_all = "camelCase")]
    Bomb {
        tick: f64,
        event: String, // "planted" | "exploded" | "defused"
        position: [f32; 3],
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderCameraSample {
    pub tick: f64,
    pub position: [f32; 3],
    #[serde(default)]
    pub quaternion: Option<[f32; 4]>,
    #[serde(default)]
    pub yaw: f32,
    #[serde(default)]
    pub pitch: f32,
    pub fov: f32,
    #[serde(default)]
    pub has_issue: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPropState {
    pub entity_index: usize,
    #[serde(default)]
    pub kind: String, // "breakable" | "rotating_door"
    #[serde(default)]
    pub spawn_origin: Option<[f32; 3]>,
    #[serde(default)]
    pub name: Option<String>,
    pub visible: bool,
    pub angles: [f32; 3],
}

/// Shot-local presentation applied by the recorder for in-eye captures.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPovPresentation {
    pub camera_fov: f32,
    pub viewmodel_fov: f32,
    pub flash_alpha: u8,
}

/// Complete per-frame snapshot sent from the frontend / replay owner to the native renderer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneFrameSnapshot {
    pub tick: f64,
    pub tick_rate: f64,
    /// Continuous map clock when the replay records a network tick anchor.
    pub server_time_sec: Option<f32>,
    pub mode: Option<CameraMode>,
    pub selected_player_id: Option<String>,
    pub show_players: bool,
    pub show_utilities: bool,
    pub show_bomb: bool,
    pub cutaway: bool,
    pub camera_aspect_ratio: Option<f32>,
    /// One take clock for the lens, movement, action ages and delayed lights.
    pub shot: Option<crate::ReplayShot>,
    pub camera_pose: Option<RenderCameraSample>,
    #[serde(default)]
    pub camera_path: Vec<RenderCameraSample>,
    pub players: Vec<RenderPlayerState>,
    pub utilities: Vec<RenderUtilityState>,
    pub tracers: Vec<RenderTracerState>,
    pub bomb: Option<RenderBombState>,
    #[serde(default)]
    pub dynamic_props: Vec<RenderPropState>,

    #[serde(default)]
    pub round_number: Option<u32>,
    #[serde(default)]
    pub flash_mode: Option<RenderFlashMode>,
    #[serde(default)]
    pub dropped_weapons: Vec<RenderDroppedWeapon>,
    #[serde(default)]
    pub events: Vec<RenderCombatEvent>,
    #[serde(default)]
    pub round_decal_events: Vec<RenderCombatEvent>,
    #[serde(default)]
    pub round_decal_append: Option<Vec<RenderCombatEvent>>,
    #[serde(default)]
    pub round_decal_base_count: Option<usize>,
    #[serde(default)]
    pub round_decal_revision: Option<u64>,
    /// Derived once at viewport ingestion, before the camera and actor passes read the frame.
    #[serde(skip)]
    pub resolved_deaths: ResolvedDeathFrame,
}

#[derive(Debug, Default)]
pub struct ResolvedDeathFrame(
    pub(super) OnceLock<(Vec<Arc<RenderPlayerState>>, Option<EyeOverride>)>,
);

impl Clone for ResolvedDeathFrame {
    fn clone(&self) -> Self {
        // A new snapshot must resolve deaths on its destination viewport's timeline.
        Self::default()
    }
}

impl SceneFrameSnapshot {
    pub(crate) fn render_players(&self) -> impl Iterator<Item = &RenderPlayerState> {
        let corpses = self
            .resolved_deaths
            .0
            .get()
            .map_or(&[][..], |(corpses, _)| corpses.as_slice());
        self.players
            .iter()
            .filter(move |player| {
                corpses
                    .binary_search_by(|corpse| corpse.id.cmp(&player.id))
                    .is_err()
            })
            .chain(corpses.iter().map(Arc::as_ref))
    }

    pub(crate) fn deathcam(&self) -> Option<EyeOverride> {
        self.resolved_deaths.0.get().and_then(|(_, camera)| *camera)
    }
}
