use super::*;

#[test]
fn keeps_the_numbered_inspection_takes_in_the_butterfly_graph() {
    for action in ["lookat01", "lookat02", "lookat03", "draw", "draw2"] {
        let path = format!("{VIEW_CLIPS}knife/knife_butterfly/{action}_butterfly.vnmclip");
        assert_eq!(viewmodel_action(&path), Some(action));
    }
}

fn item(name: &str, model: &str, extension: &str) -> SchemaItem {
    SchemaItem {
        name: name.to_owned(),
        model_player: Some(model.to_owned()),
        animation_extension: Some(extension.to_owned()),
    }
}

#[test]
fn finds_deltas_and_their_classes() {
    let paths = [
        "rifle/_default_rifle/idle_rifle",
        "rifle/_default_rifle/idle_crouch_rifle",
        "rifle/rifle_ak/idle_ak",
        "rifle/rifle_ak/idle_crouch_ak",
        "rifle/rifle_ak/idle_ak.vnmclip+non_additive",
        "rifle/rifle_ak/idle_crouch_ak.vnmclip+non_additive",
        "pistol/pistol_hkp2000/idle_hkp",
        "pistol/pistol_hkp2000/idle_crouch_hkp",
        "grenade/_default_grenade/idle_grenade",
        "grenade/_default_grenade/idle_crouch_grenade",
        "equipment/c4/idle_c4",
        "equipment/c4/idle_crouch_c4",
        "knife/knife_m9/idle_m9",
        "knife/knife_m9/idle_crouch_m9",
        "knife/knife_lonely/idle_lonely",
    ]
    .map(|path| format!("{WORLD}{path}{CLIP}"));
    let deltas = delta_clips(paths.iter().map(String::as_str));
    let classes = deltas
        .iter()
        .map(|(name, clips)| (name.as_str(), clips.class))
        .collect::<Vec<_>>();
    assert_eq!(
        classes,
        [
            ("ak", NativePoseClass::Rifle),
            ("c4", NativePoseClass::Pistol),
            ("grenade", NativePoseClass::Knife),
            ("hkp", NativePoseClass::Pistol),
            ("m9", NativePoseClass::Knife),
        ]
    );
    assert_eq!(
        deltas["ak"].twins()[1],
        format!("{WORLD}rifle/rifle_ak/idle_crouch_ak.vnmclip+non_additive.vnmclip")
    );

    let mut schema = ItemSchema::default();
    for (id, entry) in [
        (
            7,
            item(
                "weapon_ak47",
                "weapons/models/ak47/weapon_rif_ak47.vmdl",
                "ak",
            ),
        ),
        (
            32,
            item(
                "weapon_hkp2000",
                "weapons/models/hkp2000/weapon_pist_hkp2000.vmdl",
                "pistol",
            ),
        ),
        (
            44,
            item(
                "weapon_hegrenade",
                "weapons/models/grenade/hegrenade/weapon_hegrenade.vmdl",
                "gren",
            ),
        ),
        (
            49,
            item("weapon_c4", "weapons/models/c4/weapon_c4.vmdl", "c4"),
        ),
        (
            508,
            item(
                "weapon_knife_m9_bayonet",
                "weapons/models/knife/knife_m9/weapon_knife_m9.vmdl",
                "knife",
            ),
        ),
        (
            55,
            item("item_defuser", "weapons/models/defuser/defuser.vmdl", ""),
        ),
        (
            5036,
            item(
                "customplayer_t_map_based",
                "agents/models/tm_phoenix/tm_phoenix.vmdl",
                "",
            ),
        ),
    ] {
        schema.items.insert(id, entry);
    }
    let table = weapon_table(&schema, &deltas)
        .into_iter()
        .map(|weapon| (weapon.item, weapon.delta.expect("delta"), weapon.pose_class))
        .collect::<Vec<_>>();
    assert_eq!(
        table,
        [
            (7, "ak".to_owned(), NativePoseClass::Rifle),
            (32, "hkp".to_owned(), NativePoseClass::Pistol),
            (44, "grenade".to_owned(), NativePoseClass::Knife),
            (49, "c4".to_owned(), NativePoseClass::Pistol),
            (508, "m9".to_owned(), NativePoseClass::Knife),
        ]
    );
}
