use serde::Deserialize;

use crate::{
    RenderCharmState, RenderGloveState, RenderInventoryWeapon, RenderPaintState, RenderPlayerState,
    RenderStickerState,
};

use super::{
    Result,
    wire::{Reader, require},
};

const DEFUSE_KIT: u16 = 55;

/// One appearance from the replay's look palette, ready for renderer asset prewarming.
#[derive(Debug)]
pub struct ReplayLookCosmetics {
    pub side: &'static str,
    pub character_def: Option<u32>,
    pub mesh_group_mask: Option<u64>,
    pub glove: Option<RenderGloveState>,
    pub weapon_item_def: Option<u32>,
    pub weapon_paint: Option<RenderPaintState>,
    pub inventory: Vec<RenderInventoryWeapon>,
    has_defuser: bool,
    active_stickers: Vec<RenderStickerState>,
    active_stattrak: Option<u32>,
    active_nametag: Option<String>,
    active_charm: Option<RenderCharmState>,
}

impl ReplayLookCosmetics {
    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self> {
        let side = match reader.u8()? {
            0 => "",
            1 => "T",
            2 => "CT",
            _ => return Err(super::ReplayStoreError::Invalid("look side")),
        };
        let character = reader.u16()?;
        let weapon = reader.u16()?;
        let character_def = (character != u16::MAX).then_some(u32::from(character));
        let weapon_item_def = (weapon != u16::MAX).then_some(u32::from(weapon));
        let has_paint = reader.flag()?;
        let weapon_paint = reader.optional(has_paint, |r| {
            let kit = r.u32()?;
            let seed = r.u32()?;
            let wear = r.f32()?;
            require(kit != 0 && (0.0..=1.0).contains(&wear), "look paint")?;
            Ok(RenderPaintState { kit, seed, wear })
        })?;
        let mut look = Self {
            side,
            character_def,
            mesh_group_mask: None,
            glove: None,
            weapon_item_def,
            weapon_paint,
            inventory: Vec::new(),
            has_defuser: false,
            active_stickers: Vec::new(),
            active_stattrak: None,
            active_nametag: None,
            active_charm: None,
        };
        if let Some(inventory) = reader.json::<Option<Inventory>>()? {
            look.apply_inventory(inventory, weapon)?;
        }
        Ok(look)
    }

    fn apply_inventory(&mut self, inventory: Inventory, weapon: u16) -> Result<()> {
        let kit = inventory.weapons.iter().any(|item| item.item == DEFUSE_KIT);
        require(
            inventory.weapons.len() <= 24 + usize::from(kit)
                && inventory
                    .weapons
                    .iter()
                    .chain(&inventory.glove)
                    .all(Item::valid),
            "inventory items",
        )?;
        if let Some(mask) = inventory.mesh_group_mask {
            require(
                (1..=16).contains(&mask.len())
                    && mask
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
                "inventory mesh mask",
            )?;
            self.mesh_group_mask = u64::from_str_radix(&mask, 16).ok();
        }
        self.has_defuser = kit && self.side == "CT";
        self.glove = inventory.glove.map(|item| {
            let item = item.decode();
            let paint = item.paint.clone().unwrap_or_default();
            RenderGloveState {
                item_def: item.item_def,
                paint_kit: paint.kit,
                seed: paint.seed,
                wear: paint.wear,
                paint: item.paint,
            }
        });
        for item in inventory
            .weapons
            .into_iter()
            .filter(|item| item.item != DEFUSE_KIT)
        {
            let active = item.active || item.item == weapon;
            let item = item.decode();
            if active {
                self.weapon_paint = self.weapon_paint.take().or_else(|| item.paint.clone());
                if self.active_stickers.is_empty() {
                    self.active_stickers.clone_from(&item.stickers);
                }
                self.active_stattrak = self.active_stattrak.or(item.stattrak);
                self.active_nametag = self.active_nametag.take().or_else(|| item.nametag.clone());
                self.active_charm = self.active_charm.take().or_else(|| item.charm.clone());
            }
            self.inventory.push(item);
        }
        Ok(())
    }

    pub(super) fn apply(&self, player: &mut RenderPlayerState) {
        self.side.clone_into(&mut player.team);
        player.character_def = self.character_def;
        player.mesh_group_mask = self.mesh_group_mask;
        player.glove.clone_from(&self.glove);
        player.weapon_item_def = self.weapon_item_def;
        player.weapon_paint.clone_from(&self.weapon_paint);
        player.inventory.clone_from(&self.inventory);
        player.has_defuser = self.has_defuser;
        player.weapon_stickers.clone_from(&self.active_stickers);
        player.weapon_stattrak = self.active_stattrak;
        player.weapon_nametag.clone_from(&self.active_nametag);
        player.weapon_charm.clone_from(&self.active_charm);
    }
}

#[derive(Deserialize)]
struct Inventory {
    weapons: Vec<Item>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    glove: Option<Item>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    mesh_group_mask: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    item: u16,
    active: bool,
    attributes: Vec<[u32; 2]>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    name: Option<String>,
}

fn finite_float(raw: u32) -> f32 {
    let value = f32::from_bits(raw);
    if value.is_finite() { value } else { 0.0 }
}

impl Item {
    fn valid(&self) -> bool {
        (1..u16::MAX).contains(&self.item)
            && self.attributes.len() <= 64
            && self
                .name
                .as_ref()
                .is_none_or(|name| name.encode_utf16().count() <= 128)
    }

    fn decode(self) -> RenderInventoryWeapon {
        let mut paint = RenderPaintState::default();
        let mut charm = RenderCharmState::default();
        let mut anchor = [None; 3];
        let mut stickers: [RenderStickerState; 5] =
            std::array::from_fn(|slot| RenderStickerState {
                slot: slot as u8,
                scale: 1.0,
                schema_slot: Some(slot as u32),
                ..Default::default()
            });
        let mut stattrak = None;
        for [definition, raw] in self.attributes {
            let float = f32::from_bits(raw);
            match definition {
                6 => {
                    paint.kit = if float > 0.0 && float < 100_000.0 {
                        float.round() as u32
                    } else {
                        raw
                    }
                }
                7 => {
                    // The econ seed is a float. ReplayPaint uses its integer part.
                    paint.seed = if (0.0..=10_000.0).contains(&float) {
                        float as u32
                    } else {
                        raw
                    }
                }
                8 => paint.wear = finite_float(raw).clamp(0.0, 1.0),
                80 => stattrak = Some(raw),
                113..=132 => {
                    let sticker = &mut stickers[((definition - 113) / 4) as usize];
                    match (definition - 113) % 4 {
                        0 => sticker.sticker_id = raw,
                        1 => sticker.wear = finite_float(raw),
                        2 => {
                            sticker.scale = if float.is_finite() && float > 0.0 {
                                float
                            } else {
                                1.0
                            }
                        }
                        _ => sticker.rotation = finite_float(raw),
                    }
                }
                278..=287 => {
                    let sticker = &mut stickers[((definition - 278) / 2) as usize];
                    if definition % 2 == 0 {
                        sticker.offset_x = finite_float(raw);
                    } else {
                        sticker.offset_y = finite_float(raw);
                    }
                }
                290..=294 => stickers[(definition - 290) as usize].schema_slot = Some(raw),
                299 => charm.id = raw,
                300..=302 => anchor[(definition - 300) as usize] = Some(finite_float(raw)),
                306 => charm.seed = raw,
                321 => charm.sticker_id = (raw != 0).then_some(raw),
                _ => {}
            }
        }
        if let [Some(x), Some(y), Some(z)] = anchor {
            charm.anchor = Some([x, y, z]);
        }
        RenderInventoryWeapon {
            item_def: u32::from(self.item),
            active: self.active,
            name: None,
            paint: (paint.kit != 0).then_some(paint),
            stattrak,
            nametag: self.name,
            stickers: stickers
                .into_iter()
                .filter(|sticker| sticker.sticker_id != 0)
                .collect(),
            charm: (charm.id != 0).then_some(charm),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_glove_seed_uses_the_integer_part() {
        let item = Item {
            item: 5030,
            active: false,
            attributes: vec![
                [6, 1410.0_f32.to_bits()],
                [7, 742.957_46_f32.to_bits()],
                [8, 0.125_f32.to_bits()],
            ],
            name: None,
        }
        .decode();
        assert_eq!(item.paint.unwrap().seed, 742);
    }

    #[test]
    fn recorded_slots_and_charm_sticker_are_independent() {
        let item = Item {
            item: 7,
            active: true,
            attributes: vec![
                [113, 60],
                [117, 60],
                [121, 60],
                [125, 60],
                [290, 3],
                [291, 2],
                [292, 0],
                [293, 1],
                [299, 37],
                [321, 1771],
            ],
            name: None,
        }
        .decode();
        assert_eq!(
            item.stickers
                .iter()
                .map(|s| s.schema_slot)
                .collect::<Vec<_>>(),
            [3, 2, 0, 1].map(Some)
        );
        let charm = item.charm.unwrap();
        assert_eq!(charm.id, 37);
        assert_eq!(charm.sticker_id, Some(1771));
    }
}
