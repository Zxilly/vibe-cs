//! World entity, utility, combat event, camera sample, and complete frame snapshot types.

use serde::{Deserialize, Serialize};

use crate::camera::CameraMode;

use super::player_types::{
    RenderFlashMode, RenderPaintState, RenderPlayerState, default_one,
};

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
    pub fire_cells: Vec<[f32; 3]>,
    #[serde(default)]
    pub velocity: Option<[f32; 3]>,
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

/// Complete per-frame snapshot sent from the frontend / replay owner to the native renderer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneFrameSnapshot {
    pub tick: f64,
    pub tick_rate: f64,
    pub mode: Option<CameraMode>,
    pub selected_player_id: Option<String>,
    pub show_players: bool,
    pub show_utilities: bool,
    pub show_bomb: bool,
    pub cutaway: bool,
    pub camera_aspect_ratio: Option<f32>,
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
    pub round_decal_revision: Option<u64>,
}
