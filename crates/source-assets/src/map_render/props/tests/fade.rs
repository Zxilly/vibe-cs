//! Authored entity fade distances reach the batches the entity places.
use super::*;

#[test]
fn keeps_authored_entity_fade_distances() {
    // de_ancient authors `fademaxdist` 512..1300 on prop_physics_multiplayer;
    // the other active-duty maps leave it at 0 with `fademindist` -1.
    for (keys, expected) in [
        (vec![("fademaxdist", int(1200))], Some([1200.0, 1200.0])),
        (
            vec![("fademindist", int(500)), ("fademaxdist", int(1300))],
            Some([500.0, 1300.0]),
        ),
        (
            vec![("fademindist", int(-1)), ("fademaxdist", int(0))],
            None,
        ),
    ] {
        let mut assets = assets(vec![prop("prop_static", &keys)]);
        assets
            .models
            .insert("m.vmdl".to_owned(), model(vec![draw_call("a.vmat")]));
        let render = assets.assemble();
        assert_eq!(render.batches.len(), 1, "{keys:?}");
        let fade = render.batches[0]
            .distance_fade
            .map(|fade| [fade[3], fade[4]]);
        assert_eq!(fade, expected, "{keys:?}");
    }
}
