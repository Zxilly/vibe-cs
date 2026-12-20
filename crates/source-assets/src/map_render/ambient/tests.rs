use super::{
    effect::{Effect, ParticleStyle},
    media::unpack_snapshot,
    placement::{control_points, extract, named_entities},
    vpcf::{particle_style, scalar_range},
    *,
};
use crate::Kv3Value;

mod cable;
mod real_install;

fn entity(class: &str, fields: &[(&str, &str)]) -> Entity {
    let properties = [("classname", class)]
        .into_iter()
        .chain(fields.iter().copied())
        .map(|(key, value)| (key.to_owned(), Kv3Value::String(value.to_owned())))
        .collect();
    Entity::new(&properties)
}

#[test]
fn places_packed_rope_nodes_and_loop_with_authored_style() {
    let rope = entity(
        "path_particle_rope_clientside",
        &[
            ("origin", "10 20 30"),
            ("angles", "0 90 0"),
            ("scales", "2 1 1"),
            (
                "pathNodes",
                "[[0,0,0,0,0,0,0,0,0,],[40,0,0,0,0,0,0,0,0,],[40,30,0,0,0,0,0,0,0,],]",
            ),
            ("radius", "0.5"),
            ("particle_spacing", "10"),
            ("Slack", "0.75"),
            ("closed_loop", "1"),
            ("color_tint", "255 0 0"),
            ("RopeMaterial", "materials\\cable\\rope2.vmat"),
            ("pathNodeRadiusScales", "[1, 2, 3]"),
            ("pathNodeRadiusHeightScales", "[1, 4, 5]"),
            ("pathNodeColors", "[[1,1,1], [0.5,1,0.75], [0.25,1,1]]"),
        ],
    );
    let bundle = extract(
        &[rope],
        &BTreeMap::new(),
        &BTreeSet::from(["materials/cable/rope2.vmat".into()]),
    );
    let [first, second, third] = bundle.ropes.as_slice() else {
        panic!("expected three spans")
    };
    assert_eq!(first.particles[0], [10.0, 20.0, 30.0]);
    let end = first.particles.last().unwrap();
    assert!((end[0] - 10.0).abs() < 0.001 && (end[1] - 100.0).abs() < 0.001);
    assert_eq!(first.particles.last(), second.particles.first());
    assert_eq!(second.particles.last(), third.particles.first());
    assert_eq!(third.particles.last(), first.particles.first());
    assert_eq!(first.particles.len(), 9);
    assert_eq!(first.color, [1.0, 0.0, 0.0]);
    assert_eq!(first.node_colors, [[1.0; 3], [0.5, 1.0, 0.75]]);
    assert_eq!(third.node_colors[1], [1.0; 3]);
    assert_eq!(first.radius_scales, [[1.0, 1.0], [2.0, 4.0]]);
    assert_eq!(third.radius_scales[1], [1.0, 1.0]);
    assert_eq!(first.width, 1.0);
    assert_eq!(
        first.material.as_deref(),
        Some("materials/cable/rope2.vmat")
    );
}

#[test]
fn follows_named_endpoints_without_guessing_for_duplicate_names_or_cycles() {
    let entities = [
        entity(
            "path_particle_rope_clientside",
            &[("origin", "0 0 0"), ("nextkey", "A")],
        ),
        entity(
            "path_node_particle_rope",
            &[("origin", "10 0 0"), ("targetname", "a"), ("target", "b")],
        ),
        entity(
            "path_node_particle_rope",
            &[("origin", "20 0 0"), ("targetname", "b"), ("nextkey", "a")],
        ),
        entity(
            "path_particle_rope_clientside",
            &[("origin", "0 0 0"), ("target", "duplicate")],
        ),
        entity(
            "path_node_particle_rope",
            &[("origin", "10 10 0"), ("targetname", "duplicate")],
        ),
        entity(
            "path_node_particle_rope",
            &[("origin", "10 20 0"), ("targetname", "Duplicate")],
        ),
        entity(
            "path_particle_rope_clientside",
            &[("origin", "0 0 0"), ("pathNodes", "[[1,2,3]]")],
        ),
    ];
    let bundle = extract(&entities, &BTreeMap::new(), &BTreeSet::new());
    assert_eq!(bundle.ropes.len(), 2);
    assert_eq!(bundle.ropes[0].particles.last(), Some(&[10.0, 0.0, 0.0]));
    assert_eq!(bundle.ropes[1].particles.last(), Some(&[20.0, 0.0, 0.0]));
}

#[test]
fn retains_spawn_state_transform_and_authored_wind() {
    let effect = "particles/maps/de_dust/dust_devil_paper.vpcf";
    let data = BTreeMap::from([(
        effect.to_owned(),
        Effect {
            bounds: Some([[-3.0; 3], [3.0; 3]]),
            ..Default::default()
        },
    )]);
    let entities = [
        entity(
            "info_particle_system",
            &[
                ("effect_name", effect),
                ("origin", "1 2 3"),
                ("angles", "4 5 6"),
                ("start_active", "0"),
                ("scales", "2 3 4"),
                ("tint_cp_color", "255 0 255"),
            ],
        ),
        entity(
            "env_wind",
            &[
                ("angles", "0 90 0"),
                ("minwind", "15"),
                ("maxwind", "20"),
                ("mingustdelay", "5"),
                ("maxgustdelay", "12"),
            ],
        ),
    ];
    let bundle = extract(&entities, &data, &BTreeSet::new());
    let emitter = &bundle.emitters[0];
    assert_eq!(emitter.kind, MapParticleKind::PaperDevil);
    assert_eq!(emitter.position, [1.0, 2.0, 3.0]);
    assert_eq!(emitter.angles, [4.0, 5.0, 6.0]);
    assert_eq!(emitter.scale, [2.0, 3.0, 4.0]);
    assert_eq!(emitter.bounds, Some([[-3.0; 3], [3.0; 3]]));
    assert_eq!(emitter.tint, [1.0; 3]);
    assert!(!emitter.start_active);
    let wind = bundle.wind.unwrap();
    assert!(wind.direction[0].abs() < 0.001 && wind.direction[1] > 0.999);
    assert_eq!([wind.min_speed, wind.max_speed], [15.0, 20.0]);
    assert_eq!(wind.gust_interval, [5.0, 12.0]);
}

#[test]
fn resolves_named_and_literal_particle_control_points() {
    let entities = [
        entity(
            "info_particle_system",
            &[
                ("origin", "1 2 3"),
                ("cpoint0", "!self"),
                ("cpoint2", "Anchor"),
                ("cpoint2_parent", "0"),
                ("data_cp", "4"),
                ("data_cp_value", "2 3 4"),
                ("tint_cp", "5"),
                ("tint_cp_color", "255 64 128"),
                ("cpoint63_value", "7 8 9"),
            ],
        ),
        entity(
            "info_particle_target",
            &[
                ("targetname", "anchor"),
                ("origin", "12 30 20"),
                ("angles", "0 90 0"),
            ],
        ),
    ];
    let points = control_points(&entities[0], &named_entities(&entities));
    assert_eq!(points[&0].value, [1.0, 2.0, 3.0]);
    assert_eq!(points[&2].value, [12.0, 30.0, 20.0]);
    assert_eq!(points[&2].angles, Some([0.0, 90.0, 0.0]));
    assert_eq!(points[&2].parent, Some(0));
    assert_eq!(points[&4].value, [2.0, 3.0, 4.0]);
    assert_eq!(points[&5].value, [255.0, 64.0, 128.0]);
    assert_eq!(points[&63].value, [7.0, 8.0, 9.0]);
}

#[test]
fn ambient_literal_ranges_and_snapshot_block() {
    let fields = |pairs: &[(&str, f64)]| {
        Kv3Value::Object(
            pairs
                .iter()
                .map(|(key, value)| (key.to_string(), Kv3Value::Float(*value)))
                .collect(),
        )
    };
    let value = fields(&[("radius_min", 2.0), ("radius_max", 6.0)]);
    assert_eq!(
        scalar_range(&value, "radius_min", "radius_max"),
        Some([2.0, 6.0])
    );
    assert_eq!(
        particle_style("particles/jungle_moths.vpcf", ""),
        ParticleStyle::Insect
    );
    assert_eq!(
        particle_style("particles/chimney_smoke.vpcf", ""),
        ParticleStyle::Smoke
    );
    assert_eq!(
        particle_style("particles/embers.vpcf", ""),
        ParticleStyle::Spark
    );
    assert_eq!(
        particle_style("particles/falling_leaves.vpcf", ""),
        ParticleStyle::Leaf
    );
    let compressed = [8, 0, 0, 0, 0b100, 0, b'a', b'b', 0x13, 0];
    assert_eq!(
        unpack_snapshot(&compressed).as_deref(),
        Some(b"abababab".as_slice())
    );
    assert!(unpack_snapshot(&compressed[..9]).is_none());
}
