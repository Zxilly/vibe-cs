//! Holstered / back-mounted equipment selection for third-person CS2 operators.

use crate::animation_rig::SecondaryMountSlot;

/// Default-weapon table name of the CT defuse kit (its world model path comes from the item schema).
pub(super) const DEFUSER_ITEM_NAME: &str = "item_defuser";

/// What a selected body mount draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum MountedItem {
    /// Index into the player's inventory list.
    Inventory(usize),
    /// Carried C4 that is not listed in the inventory.
    Bomb,
    /// CT defuse kit (`m_bHasDefuser`).
    Defuser,
}

/// Selects every item drawn on the body: one primary, one pistol, the knife, C4, up to three
/// grenades and the CT defuse kit. Items in hand (`active`, or matching `active_item`) are skipped.
pub(super) fn select_secondary_mounts(
    inventory: &[(u32, bool)],
    active_item: Option<u16>,
    has_c4: bool,
    has_defuser: bool,
    is_ct: bool,
) -> Vec<(SecondaryMountSlot, MountedItem)> {
    const GRENADES: [SecondaryMountSlot; 3] = [
        SecondaryMountSlot::GrenadeLeft,
        SecondaryMountSlot::GrenadeCenter,
        SecondaryMountSlot::GrenadeRight,
    ];
    let mut mounts = Vec::new();
    let mut used = Vec::new();
    let mut grenades = 0usize;
    for (index, &(item_def, active)) in inventory.iter().enumerate() {
        if active || u16::try_from(item_def).ok() == active_item {
            continue;
        }
        let slot = match item_def {
            7 | 8 | 9 | 10 | 11 | 13 | 14 | 16 | 17 | 19 | 23..=29 | 33..=35 | 38..=40 | 60 => {
                SecondaryMountSlot::Primary
            }
            1..=4 | 30 | 32 | 36 | 61 | 63 | 64 => SecondaryMountSlot::Pistol,
            42 | 59 | 500..=599 => SecondaryMountSlot::Knife,
            49 => SecondaryMountSlot::Bomb,
            43..=48 if grenades < GRENADES.len() => {
                grenades += 1;
                GRENADES[grenades - 1]
            }
            _ => continue,
        };
        if !used.contains(&slot) {
            used.push(slot);
            mounts.push((slot, MountedItem::Inventory(index)));
        }
    }
    if has_c4 && active_item != Some(49) && !used.contains(&SecondaryMountSlot::Bomb) {
        mounts.push((SecondaryMountSlot::Bomb, MountedItem::Bomb));
    }
    if has_defuser && is_ct {
        mounts.push((SecondaryMountSlot::Defuser, MountedItem::Defuser));
    }
    mounts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holstered_knife_mounts_only_when_not_in_hand() {
        let inventory = [(7, true), (61, false), (515, false)];
        let mounts = select_secondary_mounts(&inventory, Some(7), false, false, true);
        assert!(mounts.contains(&(SecondaryMountSlot::Knife, MountedItem::Inventory(2))));
        assert!(mounts.contains(&(SecondaryMountSlot::Pistol, MountedItem::Inventory(1))));
        assert!(
            !mounts
                .iter()
                .any(|(s, _)| *s == SecondaryMountSlot::Primary)
        );

        let held = [(7, false), (42, true)];
        let mounts = select_secondary_mounts(&held, Some(42), false, false, false);
        assert_eq!(
            mounts,
            vec![(SecondaryMountSlot::Primary, MountedItem::Inventory(0))]
        );
        for knife in [42, 59, 500, 599] {
            let mounts = select_secondary_mounts(&[(knife, false)], None, false, false, false);
            assert_eq!(
                mounts,
                vec![(SecondaryMountSlot::Knife, MountedItem::Inventory(0))]
            );
        }
    }

    #[test]
    fn defuser_mounts_on_ct_with_kit_only() {
        let ct = select_secondary_mounts(&[], None, false, true, true);
        assert_eq!(
            ct,
            vec![(SecondaryMountSlot::Defuser, MountedItem::Defuser)]
        );
        assert_eq!(
            select_secondary_mounts(&[], None, false, true, false).len(),
            0
        );
        assert_eq!(
            select_secondary_mounts(&[], None, false, false, true).len(),
            0
        );
    }

    #[test]
    fn c4_and_grenades_fill_distinct_slots() {
        let inventory = [
            (43, false),
            (44, false),
            (45, false),
            (46, false),
            (49, false),
        ];
        let mounts = select_secondary_mounts(&inventory, None, true, false, false);
        let slots: Vec<_> = mounts.iter().map(|(s, _)| *s).collect();
        assert_eq!(
            slots,
            vec![
                SecondaryMountSlot::GrenadeLeft,
                SecondaryMountSlot::GrenadeCenter,
                SecondaryMountSlot::GrenadeRight,
                SecondaryMountSlot::Bomb,
            ]
        );
        let carried = select_secondary_mounts(&[], None, true, false, false);
        assert_eq!(carried, vec![(SecondaryMountSlot::Bomb, MountedItem::Bomb)]);
        assert_eq!(
            select_secondary_mounts(&[], Some(49), true, false, false).len(),
            0
        );
    }
}
