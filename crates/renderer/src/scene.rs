//! Dynamic replay scene state (players, cosmetics, weapons, grenades, volumetric smoke, ground
//! fire, combat events, C4, camera) and lightweight overlay primitive generation for the native
//! `wgpu` renderer.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{
    camera::{
        CameraMode, CameraRig, EyeOverride, source_angles_to_forward,
        source_horizontal_to_vertical_fov_deg, source_quat_to_forward_up, source_to_world,
    },
    pipelines::PrimVertex,
    viewmodel_gpu::{
        POV_UNZOOMED_FOV, pov_zoom_fov, solve_pov_camera_angles, solve_pov_eye_height,
    },
};

const fn default_true() -> bool {
    true
}

fn deserialize_opt_u64_or_hex<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum MaskValue {
        Int(u64),
        Str(String),
    }

    match Option::<MaskValue>::deserialize(deserializer)? {
        None => Ok(None),
        Some(MaskValue::Int(v)) => Ok(Some(v)),
        Some(MaskValue::Str(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16)
                    .map(Some)
                    .map_err(serde::de::Error::custom)
            } else {
                u64::from_str_radix(trimmed, 16)
                    .or_else(|_| trimmed.parse::<u64>())
                    .map(Some)
                    .map_err(serde::de::Error::custom)
            }
        }
    }
}

const fn default_one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RenderGloveStateWire")]
pub struct RenderGloveState {
    pub item_def: u32,
    #[serde(default)]
    pub paint_kit: u32,
    #[serde(default)]
    pub seed: u32,
    #[serde(default)]
    pub wear: f32,
    #[serde(default)]
    pub paint: Option<RenderPaintState>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderGloveStateWire {
    pub item_def: u32,
    #[serde(default)]
    pub paint_kit: u32,
    #[serde(default)]
    pub seed: u32,
    #[serde(default)]
    pub wear: f32,
    #[serde(default)]
    pub paint: Option<RenderPaintState>,
}

impl From<RenderGloveStateWire> for RenderGloveState {
    fn from(wire: RenderGloveStateWire) -> Self {
        let (paint_kit, seed, wear) = if let Some(p) = &wire.paint {
            (p.kit, p.seed, p.wear)
        } else {
            (wire.paint_kit, wire.seed, wire.wear)
        };
        Self {
            item_def: wire.item_def,
            paint_kit,
            seed,
            wear,
            paint: wire.paint,
        }
    }
}

impl RenderGloveState {
    /// Resolves `(paint_kit, seed, wear)` from nested `paint` (`NativeGloveState`) or flat fields.
    #[must_use]
    pub fn resolved_paint(&self) -> (u32, u32, f32) {
        if let Some(p) = &self.paint {
            (p.kit, p.seed, p.wear)
        } else {
            (self.paint_kit, self.seed, self.wear)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPaintState {
    pub kit: u32,
    #[serde(default)]
    pub seed: u32,
    #[serde(default)]
    pub wear: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderStickerState {
    pub slot: u8,
    pub sticker_id: u32,
    #[serde(default)]
    pub wear: f32,
    #[serde(default = "default_one")]
    pub scale: f32,
    #[serde(default)]
    pub rotation: f32,
    #[serde(default)]
    pub offset_x: f32,
    #[serde(default)]
    pub offset_y: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderCharmState {
    #[serde(alias = "charmId")]
    pub id: u32,
    #[serde(default)]
    pub seed: u32,
    #[serde(default, alias = "offset")]
    pub anchor: Option<[f32; 3]>,
}

/// POV flashbang overlay mode matching CS2 `povOptics.ts` (`observer` default for demo playback).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderFlashMode {
    #[default]
    Observer,
    #[serde(alias = "in-eye")]
    InEye,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderInventoryWeapon {
    pub item_def: u32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub active: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPlayerState {
    pub id: String,
    pub team: String, // "CT" | "T"
    pub alive: bool,
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub duck: f32,
    pub health: i32,
    pub weapon: Option<String>,
    pub has_c4: bool,

    // Extended CS2 replay / cosmetics / POV fields (all optional for full compatibility)
    #[serde(default)]
    pub velocity: [f32; 3],
    #[serde(default = "default_true")]
    pub on_ground: bool,
    #[serde(default)]
    pub on_ladder: bool,
    #[serde(default)]
    pub eye_offset_z: Option<f32>,
    #[serde(default)]
    pub aim_punch: [f32; 2],
    #[serde(default)]
    pub view_punch: [f32; 3],
    #[serde(default)]
    pub zoom_level: u8,
    #[serde(default)]
    pub flash_alpha: f32,
    #[serde(default)]
    pub flash_max_alpha: f32,
    #[serde(default)]
    pub flash_duration: f32,
    #[serde(default)]
    pub flash_remaining: f32,
    #[serde(default)]
    pub flash_onset_tick: Option<f64>,
    #[serde(default)]
    pub flash_capture_onset_tick: Option<f64>,
    #[serde(default)]
    pub left_handed: bool,
    #[serde(default)]
    pub viewmodel_fov: Option<f32>,
    #[serde(default)]
    pub reloading: bool,
    #[serde(default)]
    pub firing: bool,
    /// Rounds left in the active weapon's clip (`m_iClip1`), used to pick `reload_empty`.
    #[serde(default)]
    pub active_weapon_ammo: Option<u32>,
    /// Grenade pin pulled (`m_bPinPulled`): drives the viewmodel `pullpin` -> `throw` sequence.
    #[serde(default)]
    pub pin_pulled: bool,
    #[serde(default)]
    pub planting: bool,
    #[serde(default)]
    pub defusing: bool,
    #[serde(default)]
    pub character_def: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_u64_or_hex")]
    pub mesh_group_mask: Option<u64>,
    #[serde(default)]
    pub glove: Option<RenderGloveState>,
    #[serde(default)]
    pub weapon_item_def: Option<u32>,
    #[serde(default)]
    pub weapon_paint: Option<RenderPaintState>,
    #[serde(default)]
    pub weapon_stickers: Vec<RenderStickerState>,
    #[serde(default)]
    pub weapon_stattrak: Option<u32>,
    #[serde(default)]
    pub weapon_nametag: Option<String>,
    #[serde(default)]
    pub weapon_charm: Option<RenderCharmState>,
    #[serde(default)]
    pub inventory: Vec<RenderInventoryWeapon>,
}

impl Default for RenderPlayerState {
    fn default() -> Self {
        Self {
            id: String::new(),
            team: "CT".to_owned(),
            alive: true,
            position: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            duck: 0.0,
            health: 100,
            weapon: None,
            has_c4: false,
            velocity: [0.0; 3],
            on_ground: true,
            on_ladder: false,
            eye_offset_z: None,
            aim_punch: [0.0; 2],
            view_punch: [0.0; 3],
            zoom_level: 0,
            flash_alpha: 0.0,
            flash_max_alpha: 0.0,
            flash_duration: 0.0,
            flash_remaining: 0.0,
            flash_onset_tick: None,
            flash_capture_onset_tick: None,
            left_handed: false,
            viewmodel_fov: None,
            reloading: false,
            active_weapon_ammo: None,
            pin_pulled: false,
            firing: false,
            planting: false,
            defusing: false,
            character_def: None,
            mesh_group_mask: None,
            glove: None,
            weapon_item_def: None,
            weapon_paint: None,
            weapon_stickers: Vec::new(),
            weapon_stattrak: None,
            weapon_nametag: None,
            weapon_charm: None,
            inventory: Vec::new(),
        }
    }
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

/// Returns `true` when the active viewport is in first-person player POV mode
/// (`CameraMode::Pov`, or `CameraMode::Camera` with no authored camera pose).
#[must_use]
pub fn is_pov_mode(mode: CameraMode, snap: &SceneFrameSnapshot) -> bool {
    mode == CameraMode::Pov || (mode == CameraMode::Camera && snap.camera_pose.is_none())
}

/// Resolves the active POV player when in POV mode.
#[must_use]
pub fn active_pov_player(mode: CameraMode, snap: &SceneFrameSnapshot) -> Option<&RenderPlayerState> {
    if !is_pov_mode(mode, snap) {
        return None;
    }
    selected_or_first_alive(snap)
}

/// Resolves a [`RenderCameraSample`] into `(eye, forward, up, fov_y_deg)` preserving roll & exact
/// CS2/HLAE 4:3 horizontal-to-vertical FOV conversion.
pub fn resolve_camera_sample(pose: &RenderCameraSample) -> (Vec3, Vec3, Vec3, f32) {
    let eye = source_to_world(pose.position);
    let (fwd, up) = if let Some(q) = pose.quaternion {
        source_quat_to_forward_up(q)
    } else {
        (source_angles_to_forward(pose.yaw, pose.pitch), Vec3::Y)
    };
    let source_fov = if pose.fov > 5.0 { pose.fov } else { POV_UNZOOMED_FOV };
    let fov_y_deg = source_horizontal_to_vertical_fov_deg(source_fov);
    (eye, fwd, up, fov_y_deg)
}

fn build_pov_eye_override(player: &RenderPlayerState) -> EyeOverride {
    let foot = source_to_world(player.position);
    let eye_h = solve_pov_eye_height(player.duck, player.eye_offset_z);
    let eye = foot + Vec3::Y * eye_h;
    let (yaw, pitch) = solve_pov_camera_angles(
        player.yaw,
        player.pitch,
        player.aim_punch[0],
        player.aim_punch[1],
    );
    let fwd = source_angles_to_forward(yaw, pitch);
    let item_def = player
        .weapon_item_def
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def))
        .unwrap_or(0);
    let source_fov = pov_zoom_fov(item_def, player.zoom_level, None);
    let fov_y_deg = source_horizontal_to_vertical_fov_deg(source_fov);
    EyeOverride {
        eye,
        target: eye + fwd * 256.0,
        up: Vec3::Y,
        fov_y_deg,
    }
}

/// Resolves the camera rig's effective pose from the active mode, selected player, or authored camera pose.
pub fn apply_camera_for_snapshot(rig: &mut CameraRig, snap: &SceneFrameSnapshot) {
    let prev_mode = rig.mode;
    if let Some(mode) = snap.mode {
        rig.mode = mode;
    }
    if rig.mode != CameraMode::Follow {
        rig.followed_player_id = None;
        rig.last_follow_pos = None;
    }
    if matches!(prev_mode, CameraMode::Camera | CameraMode::Pov)
        && !matches!(rig.mode, CameraMode::Camera | CameraMode::Pov)
    {
        rig.eye_override = None;
    }
    rig.eye_override = None;

    match rig.mode {
        CameraMode::Free => {}
        CameraMode::Follow => {
            if let Some(player) = selected_or_first_alive(snap) {
                let foot = source_to_world(player.position);
                let follow_pos = foot + Vec3::Y * 48.0;
                if rig.followed_player_id.as_deref() != Some(player.id.as_str()) {
                    // First entry into Follow (or switched player): position camera behind & above target.
                    let fwd = source_angles_to_forward(player.yaw, 0.0);
                    let back = -fwd;
                    let behind_yaw = back.x.atan2(back.z);
                    rig.set_orbit_target(follow_pos, behind_yaw, 0.48, 280.0, rig.has_framed);
                    rig.followed_player_id = Some(player.id.clone());
                    rig.last_follow_pos = Some(follow_pos);
                } else if let Some(prev_pos) = rig.last_follow_pos {
                    // Track player displacement cleanly while preserving user's interactive orbit/zoom.
                    let delta = follow_pos - prev_pos;
                    if delta.length_squared() > 0.0 {
                        rig.target += delta;
                        rig.desired_target += delta;
                    }
                    rig.last_follow_pos = Some(follow_pos);
                } else {
                    rig.last_follow_pos = Some(follow_pos);
                }
            }
        }
        CameraMode::Camera => {
            if let Some(pose) = &snap.camera_pose {
                let (eye, fwd, up, fov_y_deg) = resolve_camera_sample(pose);
                rig.eye_override = Some(EyeOverride {
                    eye,
                    target: eye + fwd * 256.0,
                    up,
                    fov_y_deg,
                });
            } else if let Some(player) = selected_or_first_alive(snap) {
                rig.eye_override = Some(build_pov_eye_override(player));
            }
        }
        CameraMode::Pov => {
            if let Some(player) = selected_or_first_alive(snap) {
                rig.eye_override = Some(build_pov_eye_override(player));
            }
        }
    }
}

/// Maps common CS2 weapon names to their canonical econ item definition IDs.
#[must_use]
pub fn weapon_name_to_item_def(name: &str) -> Option<u16> {
    let lower = name.to_ascii_lowercase();
    let trimmed = lower.strip_prefix("weapon_").unwrap_or(&lower);
    match trimmed {
        "deagle" => Some(1),
        "elite" => Some(2),
        "fiveseven" => Some(3),
        "glock" => Some(4),
        "ak47" => Some(7),
        "aug" => Some(8),
        "awp" => Some(9),
        "famas" => Some(10),
        "g3sg1" => Some(11),
        "galilar" => Some(13),
        "m249" => Some(14),
        "m4a1" => Some(16),
        "mac10" => Some(17),
        "p90" => Some(19),
        "mp5sd" => Some(23),
        "ump45" => Some(24),
        "xm1014" => Some(25),
        "bizon" => Some(26),
        "mag7" => Some(27),
        "negev" => Some(28),
        "sawedoff" => Some(29),
        "tec9" => Some(30),
        "taser" | "zeus" => Some(31),
        "hkp2000" => Some(32),
        "mp7" => Some(33),
        "mp9" => Some(34),
        "nova" => Some(35),
        "p250" => Some(36),
        "scar20" => Some(38),
        "sg556" | "sg553" => Some(39),
        "ssg08" => Some(40),
        "knife" | "knife_ct" => Some(42),
        "flashbang" => Some(43),
        "hegrenade" => Some(44),
        "smokegrenade" => Some(45),
        "molotov" => Some(46),
        "decoy" => Some(47),
        "incgrenade" | "incendiary" => Some(48),
        "c4" => Some(49),
        "knife_t" => Some(59),
        "m4a1_silencer" => Some(60),
        "usp_silencer" => Some(61),
        "cz75a" => Some(63),
        "revolver" => Some(64),
        _ => None,
    }
}

/// Resets the camera rig using priority: `selectedPlayer -> cameraSamples[0] -> map bounds`.
pub fn reset_camera_for_snapshot(
    rig: &mut CameraRig,
    snap: &SceneFrameSnapshot,
    map_bounds: Option<(Vec3, Vec3)>,
) {
    if let Some(player) = selected_player_alive(snap) {
        let target = source_to_world(player.position) + Vec3::Y * 32.0;
        rig.reset_to_point(target, true);
    } else if let Some(first) = snap.camera_path.first().or(snap.camera_pose.as_ref()) {
        let target = source_to_world(first.position);
        rig.reset_to_point(target, true);
    } else if let Some((min, max)) = map_bounds {
        rig.frame_bounds(min, max);
    } else {
        rig.reset_to_point(Vec3::ZERO, true);
    }
}

/// Computes the cutaway clip plane `[nx, ny, nz, d]` in renderer Y-up space.
/// NEVER enables cutaway in [`CameraMode::Camera`] or [`CameraMode::Pov`].
pub fn cutaway_clip_plane(snap: &SceneFrameSnapshot, mode: CameraMode) -> [f32; 4] {
    if !snap.cutaway || matches!(mode, CameraMode::Camera | CameraMode::Pov) {
        return [0.0, -1.0, 0.0, 1e9];
    }
    if let Some(player) = selected_or_first_alive(snap) {
        let head_height = 72.0 - 18.0 * player.duck;
        let cut_y = player.position[2] + head_height + 8.0;
        return [0.0, -1.0, 0.0, cut_y];
    }
    [0.0, -1.0, 0.0, 1e9]
}

fn selected_player_alive(snap: &SceneFrameSnapshot) -> Option<&RenderPlayerState> {
    let id = snap.selected_player_id.as_deref()?;
    snap.players.iter().find(|p| p.id == id && p.alive)
}

fn selected_or_first_alive(snap: &SceneFrameSnapshot) -> Option<&RenderPlayerState> {
    selected_player_alive(snap).or_else(|| snap.players.iter().find(|p| p.alive))
}

/// Ray-cylinder hit-test against living players so clicking in the native viewport selects a player.
pub fn pick_player(snap: &SceneFrameSnapshot, ray_origin: Vec3, ray_dir: Vec3) -> Option<String> {
    if !snap.show_players {
        return None;
    }
    let mut best: Option<(f32, &str)> = None;
    for player in &snap.players {
        if !player.alive {
            continue;
        }
        let foot = source_to_world(player.position);
        let h = 72.0 - 18.0 * player.duck;
        let center = foot + Vec3::Y * (h * 0.5);
        let radius = 22.0;
        let oc = center - ray_origin;
        let t = oc.dot(ray_dir);
        if t <= 0.0 {
            continue;
        }
        let closest = ray_origin + ray_dir * t;
        let dx = closest.x - center.x;
        let dz = closest.z - center.z;
        let dy = (closest.y - center.y).abs();
        if dx * dx + dz * dz <= radius * radius
            && dy <= h * 0.55
            && best.is_none_or(|(best_t, _)| t < best_t)
        {
            best = Some((t, player.id.as_str()));
        }
    }
    best.map(|(_, id)| id.to_owned())
}

/// Generates opaque and alpha-blended dynamic overlay primitives (player ground selection rings,
/// camera diagnostic path/frustum wireframe, and fallback player silhouettes when CS2 models are
/// not yet loaded). Volumetric smoke, ground fire, combat FX, and 3D grenades are rendered by
/// their dedicated native GPU subsystems.
pub fn build_dynamic_primitives(
    snap: &SceneFrameSnapshot,
    camera_mode: CameraMode,
    has_actor_models: bool,
) -> (Vec<PrimVertex>, Vec<PrimVertex>) {
    let mut opaque = Vec::with_capacity(2048);
    let mut alpha = Vec::with_capacity(2048);

    let in_cinematic_or_pov = matches!(camera_mode, CameraMode::Camera | CameraMode::Pov);
    let pov_player_id = active_pov_player(camera_mode, snap).map(|p| p.id.as_str());

    if snap.show_players {
        for player in &snap.players {
            if !player.alive || pov_player_id == Some(player.id.as_str()) {
                continue;
            }
            let foot = source_to_world(player.position);
            let fwd = source_angles_to_forward(player.yaw, 0.0);
            let right = fwd.cross(Vec3::Y).normalize_or_zero();
            let h = 72.0 - 18.0 * player.duck;
            let is_ct = player.team.eq_ignore_ascii_case("ct");
            let body_col = if is_ct {
                [0.24, 0.52, 0.88, 1.0]
            } else {
                [0.92, 0.62, 0.18, 1.0]
            };
            let accent_col = if is_ct {
                [0.14, 0.25, 0.42, 1.0]
            } else {
                [0.42, 0.28, 0.14, 1.0]
            };
            let selected = snap.selected_player_id.as_deref() == Some(player.id.as_str());

            if !has_actor_models {
                // Fallback placeholder silhouette only when CS2 agent models are unavailable.
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.22) - right * 5.0,
                    Vec3::new(6.0, h * 0.44, 6.0),
                    fwd,
                    right,
                    accent_col,
                    0.0,
                );
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.22) + right * 5.0,
                    Vec3::new(6.0, h * 0.44, 6.0),
                    fwd,
                    right,
                    accent_col,
                    0.0,
                );
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.62),
                    Vec3::new(18.0, h * 0.36, 11.0),
                    fwd,
                    right,
                    body_col,
                    0.0,
                );
                push_sphere(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.89),
                    7.2,
                    10,
                    6,
                    [0.82, 0.72, 0.64, 1.0],
                    [0.0, 0.0],
                );
                let aim = source_angles_to_forward(player.yaw, player.pitch);
                let aim_right = aim.cross(Vec3::Y).normalize_or_zero();
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.68) + aim_right * 7.0 + aim * 16.0,
                    Vec3::new(3.2, 3.8, 28.0),
                    aim,
                    aim_right,
                    [0.18, 0.19, 0.22, 1.0],
                    0.0,
                );
            }

            // Ground selection ring & heading arrow (outside camera/POV mode).
            if !in_cinematic_or_pov {
                let ring_col = if selected {
                    [1.0, 0.92, 0.42, 0.85]
                } else {
                    [body_col[0], body_col[1], body_col[2], 0.52]
                };
                let inner = if selected { 19.0 } else { 17.0 };
                let outer = if selected { 21.5 } else { 18.6 };
                push_ring(&mut alpha, foot + Vec3::Y * 0.4, inner, outer, 24, ring_col);
                let tip = foot + Vec3::Y * 0.45 + fwd * (outer + 7.5);
                let l = foot + Vec3::Y * 0.45 + fwd * outer - right * 3.8;
                let r = foot + Vec3::Y * 0.45 + fwd * outer + right * 3.8;
                push_tri(&mut alpha, l, r, tip, Vec3::Y, ring_col, [1.0, 0.0]);
            }
        }
    }

    // Camera diagnostic path & 3D frustum wireframe (only outside Camera/POV mode).
    if !in_cinematic_or_pov {
        const PATH_OK_COLOR: [f32; 4] = [0.35, 0.86, 1.0, 0.92];
        const PATH_ISSUE_COLOR: [f32; 4] = [1.0, 0.26, 0.24, 0.96];

        if snap.camera_path.len() >= 2 {
            for pair in snap.camera_path.windows(2) {
                let a = source_to_world(pair[0].position);
                let b = source_to_world(pair[1].position);
                let color = if pair[0].has_issue || pair[1].has_issue {
                    PATH_ISSUE_COLOR
                } else {
                    PATH_OK_COLOR
                };
                push_beam(&mut alpha, a, b, 1.6, color);
            }
        }

        if let Some(pose) = snap.camera_pose.as_ref().or_else(|| snap.camera_path.first()) {
            let (eye, fwd, up, fov_y_deg) = resolve_camera_sample(pose);
            let aspect = snap.camera_aspect_ratio.filter(|a| *a > 0.1).unwrap_or(16.0 / 9.0);
            let frustum_color = if pose.has_issue {
                PATH_ISSUE_COLOR
            } else {
                PATH_OK_COLOR
            };
            push_camera_frustum(&mut alpha, eye, fwd, up, fov_y_deg, aspect, frustum_color);
        }
    }

    // Bullet tracer beams (lightweight emissive ribbons complementing CombatFxSystem impacts).
    if snap.show_utilities {
        for tracer in &snap.tracers {
            let a = source_to_world(tracer.start);
            let b = source_to_world(tracer.end);
            push_beam(
                &mut alpha,
                a,
                b,
                1.1,
                [2.2, 1.8, 0.85, tracer.alpha.clamp(0.0, 1.0)],
            );
        }
    }

    if snap.show_bomb
        && let Some(bomb) = &snap.bomb
        && bomb.phase != "carried"
    {
        let pos = source_to_world(bomb.position);
        let col = match bomb.phase.as_str() {
            "planted" => [1.0, 0.22, 0.18, 1.0],
            "defused" => [0.22, 0.78, 0.95, 1.0],
            "exploded" => [1.8, 0.65, 0.15, 1.0],
            _ => [0.95, 0.82, 0.25, 1.0],
        };
        if !has_actor_models {
            push_box(
                &mut opaque,
                pos + Vec3::Y * 3.5,
                Vec3::new(11.0, 5.0, 8.0),
                Vec3::Z,
                Vec3::X,
                col,
                0.0,
            );
        }
        if !in_cinematic_or_pov {
            push_ring(
                &mut alpha,
                pos + Vec3::Y * 2.0,
                18.0,
                25.0,
                24,
                [col[0], col[1], col[2], 0.85],
            );
        }
    }

    (opaque, alpha)
}

fn push_camera_frustum(
    out: &mut Vec<PrimVertex>,
    eye: Vec3,
    fwd: Vec3,
    up: Vec3,
    fov_y_deg: f32,
    aspect: f32,
    color: [f32; 4],
) {
    let f = fwd.normalize_or_zero();
    let r = f.cross(up).normalize_or_zero();
    let u = r.cross(f).normalize_or_zero();
    if f.length_squared() < 1e-6 || r.length_squared() < 1e-6 {
        return;
    }

    let tan_half_y = (fov_y_deg.clamp(10.0, 140.0) * 0.5).to_radians().tan();
    let near_d = 16.0_f32;
    let far_d = 192.0_f32; // Matches CAMERA_CONFIG.plannedFrustumFar
    let nh = near_d * tan_half_y;
    let nw = nh * aspect;
    let fh = far_d * tan_half_y;
    let fw = fh * aspect;

    let nc = eye + f * near_d;
    let fc = eye + f * far_d;

    let n_tl = nc + u * nh - r * nw;
    let n_tr = nc + u * nh + r * nw;
    let n_br = nc - u * nh + r * nw;
    let n_bl = nc - u * nh - r * nw;

    let f_tl = fc + u * fh - r * fw;
    let f_tr = fc + u * fh + r * fw;
    let f_br = fc - u * fh + r * fw;
    let f_bl = fc - u * fh - r * fw;

    let w = 1.15;
    for corner in [f_tl, f_tr, f_br, f_bl] {
        push_beam(out, eye, corner, w, color);
    }
    push_beam(out, n_tl, n_tr, w, color);
    push_beam(out, n_tr, n_br, w, color);
    push_beam(out, n_br, n_bl, w, color);
    push_beam(out, n_bl, n_tl, w, color);
    push_beam(out, f_tl, f_tr, w, color);
    push_beam(out, f_tr, f_br, w, color);
    push_beam(out, f_br, f_bl, w, color);
    push_beam(out, f_bl, f_tl, w, color);
    let up_tip = fc + u * (fh * 1.38);
    let up_l = fc + u * (fh * 1.05) - r * (fw * 0.35);
    let up_r = fc + u * (fh * 1.05) + r * (fw * 0.35);
    push_beam(out, up_l, up_tip, w, color);
    push_beam(out, up_tip, up_r, w, color);
    push_beam(out, up_l, up_r, w, color);
}

fn push_tri(
    out: &mut Vec<PrimVertex>,
    a: Vec3,
    b: Vec3,
    c: Vec3,
    normal: Vec3,
    color: [f32; 4],
    extra: [f32; 2],
) {
    let n = normal.to_array();
    out.push(PrimVertex {
        pos: a.to_array(),
        normal: n,
        color,
        extra,
    });
    out.push(PrimVertex {
        pos: b.to_array(),
        normal: n,
        color,
        extra,
    });
    out.push(PrimVertex {
        pos: c.to_array(),
        normal: n,
        color,
        extra,
    });
}

fn push_box(
    out: &mut Vec<PrimVertex>,
    center: Vec3,
    size: Vec3,
    fwd: Vec3,
    right: Vec3,
    color: [f32; 4],
    mode: f32,
) {
    let up = right.cross(fwd).normalize_or_zero();
    let hx = right * (size.x * 0.5);
    let hy = up * (size.y * 0.5);
    let hz = fwd * (size.z * 0.5);

    let faces = [
        (hz, hx, hy, fwd),
        (-hz, -hx, hy, -fwd),
        (hx, -hz, hy, right),
        (-hx, hz, hy, -right),
        (hy, hx, -hz, up),
        (-hy, hx, hz, -up),
    ];
    for (n_off, u_off, v_off, normal) in faces {
        let p00 = center + n_off - u_off - v_off;
        let p10 = center + n_off + u_off - v_off;
        let p11 = center + n_off + u_off + v_off;
        let p01 = center + n_off - u_off + v_off;
        push_tri(out, p00, p10, p11, normal, color, [mode, 0.0]);
        push_tri(out, p00, p11, p01, normal, color, [mode, 0.0]);
    }
}

fn push_sphere(
    out: &mut Vec<PrimVertex>,
    center: Vec3,
    radius: f32,
    segs: u32,
    rings: u32,
    color: [f32; 4],
    extra: [f32; 2],
) {
    let pt = |ri: u32, si: u32| -> (Vec3, Vec3) {
        let phi = std::f32::consts::PI * (ri as f32 / rings as f32);
        let theta = std::f32::consts::TAU * (si as f32 / segs as f32);
        let n = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
        (center + n * radius, n)
    };
    for r in 0..rings {
        for s in 0..segs {
            let (p00, n00) = pt(r, s);
            let (p10, n10) = pt(r + 1, s);
            let (p11, n11) = pt(r + 1, s + 1);
            let (p01, n01) = pt(r, s + 1);
            out.push(PrimVertex {
                pos: p00.to_array(),
                normal: n00.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p10.to_array(),
                normal: n10.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p11.to_array(),
                normal: n11.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p00.to_array(),
                normal: n00.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p11.to_array(),
                normal: n11.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p01.to_array(),
                normal: n01.to_array(),
                color,
                extra,
            });
        }
    }
}

fn push_ring(
    out: &mut Vec<PrimVertex>,
    center: Vec3,
    inner: f32,
    outer: f32,
    segs: u32,
    color: [f32; 4],
) {
    for i in 0..segs {
        let a0 = std::f32::consts::TAU * (i as f32 / segs as f32);
        let a1 = std::f32::consts::TAU * ((i + 1) as f32 / segs as f32);
        let d0 = Vec3::new(a0.cos(), 0.0, a0.sin());
        let d1 = Vec3::new(a1.cos(), 0.0, a1.sin());
        let i0 = center + d0 * inner;
        let o0 = center + d0 * outer;
        let o1 = center + d1 * outer;
        let i1 = center + d1 * inner;
        push_tri(out, i0, o0, o1, Vec3::Y, color, [1.0, 0.0]);
        push_tri(out, i0, o1, i1, Vec3::Y, color, [1.0, 0.0]);
    }
}

fn push_beam(out: &mut Vec<PrimVertex>, start: Vec3, end: Vec3, radius: f32, color: [f32; 4]) {
    let dir = (end - start).normalize_or_zero();
    if dir.length_squared() < 1e-6 {
        return;
    }
    let up = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let side = dir.cross(up).normalize_or_zero() * radius;
    let ortho = side.cross(dir).normalize_or_zero() * radius;
    for off in [side, ortho] {
        let p0 = start - off;
        let p1 = start + off;
        let p2 = end + off;
        let p3 = end - off;
        push_tri(out, p0, p1, p2, Vec3::Y, color, [1.0, 0.0]);
        push_tri(out, p0, p2, p3, Vec3::Y, color, [1.0, 0.0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_ts_native_scene_frame_snapshot_with_charm_glove_drops_events_flash_and_decals() {
        let json = r#"{
            "tick": 1280,
            "tickRate": 64,
            "roundNumber": 3,
            "flashMode": "observer",
            "mode": "camera",
            "selectedPlayerId": "p1",
            "showPlayers": true,
            "showUtilities": true,
            "showBomb": true,
            "cutaway": false,
            "cameraAspectRatio": 1.7777778,
            "cameraPose": null,
            "cameraPath": [],
            "players": [
                {
                    "id": "p1",
                    "team": "CT",
                    "alive": true,
                    "position": [100.0, 200.0, 16.0],
                    "yaw": 45.0,
                    "pitch": -5.0,
                    "duck": 0.0,
                    "health": 100,
                    "weapon": "weapon_ak47",
                    "hasC4": false,
                    "flashAlpha": 255.0,
                    "flashMaxAlpha": 255.0,
                    "flashDuration": 4.2,
                    "flashRemaining": 2.8,
                    "flashOnsetTick": 1190.0,
                    "flashCaptureOnsetTick": 1296.0,
                    "glove": {
                        "itemDef": 5030,
                        "paint": { "kit": 10037, "seed": 42, "wear": 0.12 }
                    },
                    "weaponItemDef": 7,
                    "weaponCharm": {
                        "charmId": 24,
                        "seed": 777,
                        "offset": [4.0, 0.5, 1.5]
                    },
                    "inventory": [
                        {
                            "itemDef": 7,
                            "active": true,
                            "charm": {
                                "charmId": 24,
                                "seed": 777,
                                "offset": [4.0, 0.5, 1.5]
                            }
                        }
                    ]
                }
            ],
            "utilities": [],
            "tracers": [],
            "bomb": {
                "position": [500.0, -100.0, 64.0],
                "phase": "planted",
                "plantedAtTick": 900.0,
                "explodeAtTick": 3460.0,
                "holderId": null
            },
            "dynamicProps": [],
            "droppedWeapons": [
                {
                    "id": "drop:1200:p2:7",
                    "itemDef": 7,
                    "weapon": "weapon_ak47",
                    "position": [120.0, 210.0, 17.25],
                    "angles": [0.0, 135.0, 0.0],
                    "paint": { "kit": 180, "seed": 99, "wear": 0.08 }
                }
            ],
            "events": [
                {
                    "kind": "breakable",
                    "tick": 1278.0,
                    "entityIndex": 42,
                    "position": [250.0, 50.0, 96.0],
                    "halfExtents": [16.0, 4.0, 32.0]
                },
                {
                    "kind": "bomb",
                    "tick": 1280.0,
                    "event": "exploded",
                    "position": [500.0, -100.0, 64.0]
                }
            ],
            "roundDecalEvents": [
                {
                    "kind": "impact",
                    "tick": 800.0,
                    "start": [0.0, 0.0, 64.0],
                    "end": [200.0, 0.0, 64.0]
                },
                {
                    "kind": "hurt",
                    "tick": 820.0,
                    "victimId": "p2",
                    "attackerId": "p1",
                    "damage": 27.0,
                    "hitgroup": 2,
                    "headshot": false,
                    "armorDamage": 4.0
                },
                {
                    "kind": "kill",
                    "tick": 830.0,
                    "victimId": "p2",
                    "attackerId": "p1",
                    "headshot": true,
                    "hitgroup": 1
                },
                {
                    "kind": "grenadeDetonate",
                    "tick": 1100.0,
                    "grenade": "hegrenade",
                    "position": [300.0, 150.0, 16.0]
                }
            ],
            "roundDecalRevision": 4
        }"#;

        let snap: SceneFrameSnapshot =
            serde_json::from_str(json).expect("TS NativeSceneFrameSnapshot JSON must deserialize");
        assert_eq!(snap.round_number, Some(3));
        assert_eq!(snap.flash_mode, Some(RenderFlashMode::Observer));
        assert_eq!(snap.round_decal_revision, Some(4));
        assert_eq!(snap.round_decal_events.len(), 4);
        assert_eq!(snap.dropped_weapons.len(), 1);
        assert_eq!(snap.dropped_weapons[0].item_def, Some(7));
        assert_eq!(snap.dropped_weapons[0].angles, [0.0, 135.0, 0.0]);
        assert_eq!(snap.dropped_weapons[0].paint.as_ref().map(|p| p.kit), Some(180));

        let p = &snap.players[0];
        assert_eq!(p.flash_max_alpha, 255.0);
        assert_eq!(p.flash_remaining, 2.8);
        assert_eq!(p.flash_onset_tick, Some(1190.0));
        assert_eq!(p.flash_capture_onset_tick, Some(1296.0));

        let charm = p.weapon_charm.as_ref().expect("weapon charm deserialized via charmId/offset");
        assert_eq!(charm.id, 24);
        assert_eq!(charm.seed, 777);
        assert_eq!(charm.anchor, Some([4.0, 0.5, 1.5]));

        let inv_charm = p.inventory[0].charm.as_ref().expect("inventory charm deserialized");
        assert_eq!(inv_charm.id, 24);
        assert_eq!(inv_charm.seed, 777);

        let glove = p.glove.as_ref().expect("glove deserialized");
        assert_eq!(glove.item_def, 5030);
        assert_eq!(glove.resolved_paint(), (10037, 42, 0.12));
        assert_eq!(glove.paint_kit, 10037);
        assert_eq!(glove.seed, 42);
        assert!((glove.wear - 0.12).abs() < 1e-6);

        assert_eq!(snap.events.len(), 2);
        assert!(matches!(
            &snap.events[0],
            RenderCombatEvent::Breakable {
                entity_index: 42,
                half_extents: Some([16.0, 4.0, 32.0]),
                ..
            }
        ));
        assert!(matches!(
            &snap.events[1],
            RenderCombatEvent::Bomb { event, .. } if event == "exploded"
        ));

        // Verify direct `id` / `anchor` and flat glove fields also deserialize cleanly.
        let flat_charm: RenderCharmState =
            serde_json::from_str(r#"{"id": 9, "anchor": [1.0, 2.0, 3.0]}"#).expect("direct id");
        assert_eq!(flat_charm.id, 9);
        assert_eq!(flat_charm.seed, 0);
        assert_eq!(flat_charm.anchor, Some([1.0, 2.0, 3.0]));

        let flat_glove: RenderGloveState =
            serde_json::from_str(r#"{"itemDef": 5031, "paintKit": 10040, "seed": 5, "wear": 0.25}"#)
                .expect("flat glove");
        assert_eq!(flat_glove.resolved_paint(), (10040, 5, 0.25));

        let in_eye: RenderFlashMode = serde_json::from_str(r#""inEye""#).expect("inEye");
        assert_eq!(in_eye, RenderFlashMode::InEye);
        let in_eye_kebab: RenderFlashMode = serde_json::from_str(r#""in-eye""#).expect("in-eye");
        assert_eq!(in_eye_kebab, RenderFlashMode::InEye);
    }
}
