//! Player, loadout, and cosmetic snapshot state structs sent from the replay frontend.

use serde::{Deserialize, Serialize};

pub(super) const fn default_true() -> bool {
    true
}

pub(super) const fn default_one() -> f32 {
    1.0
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
    /// Resolves typed [`vibe_cs_source_assets::PaintSpec`] from nested `paint` or flat fields.
    #[must_use]
    pub fn resolved_paint(&self) -> vibe_cs_source_assets::PaintSpec {
        if let Some(p) = &self.paint {
            vibe_cs_source_assets::PaintSpec {
                kit: p.kit,
                seed: p.seed,
                wear: p.wear,
            }
        } else {
            vibe_cs_source_assets::PaintSpec {
                kit: self.paint_kit,
                seed: self.seed,
                wear: self.wear,
            }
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
    pub schema_slot: Option<u32>,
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
    #[serde(default)]
    pub sticker_id: Option<u32>,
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

/// Normalized integer samples from the server's animation graph.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RenderPoseSample {
    pub clip: String,
    pub phase: u16,
    pub weight: u16,
}

/// Packed AimCS parameters from the replay. Keep the original quantization
/// until the two frames either side of the playhead are known.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct RenderAim {
    pub yaw: u16,
    pub pitch: u16,
    pub weapon_drop: u8,
    pub crouch: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct RenderPoseFrame {
    pub samples: Vec<RenderPoseSample>,
    pub velocity: Option<[f32; 3]>,
    pub body_yaw: Option<f32>,
    pub aim: Option<RenderAim>,
    pub upper_body: Vec<RenderPoseSample>,
    pub fire: Option<RenderPoseSample>,
    pub jump: Vec<RenderPoseSample>,
    pub flinch: Vec<RenderPoseSample>,
}

/// Play the source and destination pose at their own phases before blending.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderPose {
    pub from: RenderPoseFrame,
    pub to: Option<RenderPoseFrame>,
    pub alpha: f32,
    pub elapsed: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPlayerState {
    #[serde(default)]
    pub pose: Option<RenderPose>,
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
    /// CT player carries a defuse kit (rendered as a belt mount).
    #[serde(default)]
    pub has_defuser: bool,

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
    pub left_handed: bool,
    #[serde(default)]
    pub viewmodel_fov: Option<f32>,
    #[serde(default)]
    pub viewmodel_offset: Option<[f32; 3]>,
    #[serde(default)]
    pub weapon_switch_tick: Option<f64>,
    #[serde(default)]
    pub weapon_draw_alt: bool,
    #[serde(default)]
    pub weapon_inspect: Option<(f64, u16)>,
    #[serde(default)]
    pub stride_phase: Option<f32>,
    #[serde(default)]
    pub reloading: bool,
    #[serde(default)]
    pub firing: bool,
    /// Rounds left in the active weapon's clip (`m_iClip1`), used to pick `reload_empty`.
    #[serde(default)]
    pub active_weapon_ammo: Option<u32>,
    /// Entity handle of the held weapon (`m_hActiveWeapon`), disambiguating same-item swaps.
    #[serde(default)]
    pub active_weapon_entity: Option<u64>,
    /// Suppressor state (`m_bSilencerOn`) for M4A1-S / USP-S silencer animations.
    #[serde(default)]
    pub silencer_on: Option<bool>,
    /// Grenade throw strength `[0, 1]` (`0` underhand, `0.5` mid, `1` overhand).
    #[serde(default)]
    pub throw_strength: Option<f32>,
    /// Bolt-action cycle pending (`m_bNeedsBoltAction` for AWP / SSG 08).
    #[serde(default)]
    pub needs_bolt_action: bool,
    /// Secondary fire input held (knife heavy stab, R8 fan).
    #[serde(default)]
    pub secondary_fire: bool,
    /// Grenade pin pulled (`m_bPinPulled`): drives the viewmodel `pullpin` -> `throw` sequence.
    #[serde(default)]
    pub pin_pulled: bool,
    /// Last recorded pin pull or release on this grenade.
    #[serde(skip)]
    pub pin_transition_tick: Option<f64>,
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
            has_defuser: false,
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
            left_handed: false,
            viewmodel_fov: None,
            viewmodel_offset: None,
            weapon_switch_tick: None,
            weapon_draw_alt: false,
            weapon_inspect: None,
            stride_phase: None,
            reloading: false,
            active_weapon_ammo: None,
            active_weapon_entity: None,
            silencer_on: None,
            throw_strength: None,
            needs_bolt_action: false,
            secondary_fire: false,
            pin_pulled: false,
            pin_transition_tick: None,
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
            pose: None,
        }
    }
}
