//! Strongly typed cosmetic requests, cache keys, and sticker finish descriptors.
//!
//! Replaces positional `[u32; 7]` sticker arrays, `[f32; 8]` sticker finish rows, and
//! same-typed `(kit, seed, wear)` / `(item, kit, seed, wear)` tuples across the
//! `vibe-cs-renderer` ↔ `vibe-cs-source-assets` boundary.

use serde::{Deserialize, Serialize};

/// Paint finish parameters (`paint_kit`, `paint_seed`, `paint_wear`) for a weapon or glove.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaintSpec {
    pub kit: u32,
    pub seed: u32,
    pub wear: f32,
}

impl PaintSpec {
    /// Canonical quantized cache key (0.01 wear precision, matching CS2 bake quantization).
    #[must_use]
    pub fn quantized_key(self) -> PaintCacheKey {
        let wear = if self.wear.is_finite() {
            (self.wear.clamp(0.0, 1.0) * 100.0).round() / 100.0
        } else {
            0.0
        };
        PaintCacheKey {
            kit: self.kit,
            seed: self.seed,
            wear_bits: wear.to_bits(),
        }
    }
}

/// Hashable, bit-exact paint cache key produced by [`PaintSpec::quantized_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PaintCacheKey {
    pub kit: u32,
    pub seed: u32,
    pub wear_bits: u32,
}

impl PaintCacheKey {
    #[must_use]
    pub const fn to_spec(self) -> PaintSpec {
        PaintSpec {
            kit: self.kit,
            seed: self.seed,
            wear: f32::from_bits(self.wear_bits),
        }
    }
}

/// Custom glove request (`item_def` plus paint kit/seed/wear).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GloveSpec {
    pub item_def: u16,
    pub paint: PaintSpec,
}

impl GloveSpec {
    #[must_use]
    pub fn quantized_key(self) -> GloveCacheKey {
        GloveCacheKey {
            item_def: self.item_def,
            paint: self.paint.quantized_key(),
        }
    }
}

/// Hashable glove cache key produced by [`GloveSpec::quantized_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GloveCacheKey {
    pub item_def: u16,
    pub paint: PaintCacheKey,
}

impl GloveCacheKey {
    #[must_use]
    pub const fn to_spec(self) -> GloveSpec {
        GloveSpec {
            item_def: self.item_def,
            paint: self.paint.to_spec(),
        }
    }
}

/// Weapon sticker slot placement and wear specification (replaces positional `[u32; 7]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StickerSlotSpec {
    pub id: u32,
    pub schema_slot: u32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub scale: f32,
    pub rotation: f32,
    pub wear: f32,
}

impl StickerSlotSpec {
    /// Canonical bit-exact cache key for this sticker slot.
    #[must_use]
    pub const fn to_key(self) -> StickerSlotKey {
        StickerSlotKey {
            id: self.id,
            schema_slot: self.schema_slot,
            offset_x_bits: self.offset_x.to_bits(),
            offset_y_bits: self.offset_y.to_bits(),
            scale_bits: self.scale.to_bits(),
            rotation_bits: self.rotation.to_bits(),
            wear_bits: self.wear.to_bits(),
        }
    }

    /// Reconstructs a `StickerSlotSpec` from raw economy `u32` bit fields (used in tests/fixtures).
    #[must_use]
    pub const fn from_raw_bits(
        id: u32,
        schema_slot: u32,
        offset_bits: [u32; 2],
        scale_bits: u32,
        rotation_bits: u32,
        wear_bits: u32,
    ) -> Self {
        Self {
            id,
            schema_slot,
            offset_x: f32::from_bits(offset_bits[0]),
            offset_y: f32::from_bits(offset_bits[1]),
            scale: f32::from_bits(scale_bits),
            rotation: f32::from_bits(rotation_bits),
            wear: f32::from_bits(wear_bits),
        }
    }
}

/// Hashable, bit-exact cache key for a [`StickerSlotSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StickerSlotKey {
    pub id: u32,
    pub schema_slot: u32,
    pub offset_x_bits: u32,
    pub offset_y_bits: u32,
    pub scale_bits: u32,
    pub rotation_bits: u32,
    pub wear_bits: u32,
}

impl StickerSlotKey {
    #[must_use]
    pub const fn to_spec(self) -> StickerSlotSpec {
        StickerSlotSpec::from_raw_bits(
            self.id,
            self.schema_slot,
            [self.offset_x_bits, self.offset_y_bits],
            self.scale_bits,
            self.rotation_bits,
            self.wear_bits,
        )
    }
}

/// Keychain / charm attachment specification (preserves `seed` through cache keys and loaders).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharmSpec {
    pub id: u32,
    /// Economy attribute 321, the sticker inside the display case.
    pub sticker_id: Option<u32>,
    pub seed: u32,
    pub anchor: Option<[f32; 3]>,
}

impl CharmSpec {
    #[must_use]
    pub fn to_key(self) -> CharmCacheKey {
        CharmCacheKey {
            id: self.id,
            sticker_id: self.sticker_id,
            seed: self.seed,
            anchor_bits: self.anchor.map(|a| a.map(f32::to_bits)),
        }
    }
}

/// Hashable cache key for a [`CharmSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CharmCacheKey {
    pub id: u32,
    pub sticker_id: Option<u32>,
    pub seed: u32,
    pub anchor_bits: Option<[u32; 3]>,
}

impl CharmCacheKey {
    #[must_use]
    pub fn to_spec(self) -> CharmSpec {
        CharmSpec {
            id: self.id,
            sticker_id: self.sticker_id,
            seed: self.seed,
            anchor: self.anchor_bits.map(|a| a.map(f32::from_bits)),
        }
    }
}

/// Spherical anisotropy pole and rotation angle for `csgo_character` / `csgo_weapon`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeSphericalAnisotropy {
    pub pole: [f32; 3],
    pub angle: f32,
}

/// Typed live sticker finish (holo spectrum or glitter flake) replacing `[f32; 8]` rows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeStickerFinish {
    /// Index into `NativeSkinnedModel.textures` for the projected RGBA coverage/UV map.
    pub projection_texture: usize,
    pub sfx_boost: f32,
    pub kind: NativeStickerFinishKind,
}

/// Variant-specific textures and shader parameters for a [`NativeStickerFinish`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum NativeStickerFinishKind {
    Holo {
        spectrum_texture: usize,
        levels: [f32; 3],
        boost_factor: f32,
        clamp_spectrum: bool,
    },
    Glitter {
        flake_normal_texture: usize,
        color_texture: usize,
        albedo_levels: [f32; 3],
        glitter_scale: f32,
        automatic_pbr: bool,
    },
}
