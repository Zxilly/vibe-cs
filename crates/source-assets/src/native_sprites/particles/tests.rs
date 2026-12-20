use super::*;

fn obj(entries: Vec<(&str, Kv3Value)>) -> Kv3Value {
    Kv3Value::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

fn f(v: f64) -> Kv3Value {
    Kv3Value::Float(v)
}

fn s(v: &str) -> Kv3Value {
    Kv3Value::String(v.to_owned())
}

fn vec3(v: [f64; 3]) -> Kv3Value {
    Kv3Value::Array(v.into_iter().map(Kv3Value::Float).collect())
}

#[test]
fn spritecard_gradient_bakes_byte_colors_before_texture_filtering() {
    let pair = |pos, rgb| obj(vec![("m_flPosition", f(pos)), ("m_Color", vec3(rgb))]);
    let gradient = obj(vec![(
        "m_Stops",
        Kv3Value::Array(vec![
            pair(0.25, [255., 0., 127.]),
            pair(0.75, [0., 255., 64.]),
        ]),
    )]);
    let texture = gradient_texture(&gradient).unwrap();
    let pixels = texture.mips[0].data.as_chunks::<4>().0;
    assert_eq!(pixels.len(), 64);
    assert_eq!(pixels[0], [255, 0, 127, 255]);
    assert_eq!(pixels[16], pixels[0]);
    assert_eq!(pixels[32], [127, 127, 95, 255]);
    assert_eq!(pixels[48], [0, 255, 64, 255]);
    assert_eq!(pixels[63], pixels[48]);
}

#[test]
fn extracts_ranges_curves_and_renderer_fields_from_kv3() {
    let graph = obj(vec![
        ("m_ConstantColor", vec3([255.0, 128.0, 0.0])),
        (
            "m_Initializers",
            Kv3Value::Array(vec![
                obj(vec![
                    ("_class", s("C_INIT_InitFloat")),
                    ("m_nOutputField", Kv3Value::Integer(1)),
                    (
                        "m_InputValue",
                        obj(vec![
                            ("m_nType", s("PF_TYPE_RANDOM_UNIFORM")),
                            ("m_flRandomMin", f(0.2)),
                            ("m_flRandomMax", f(0.5)),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("_class", s("C_INIT_InitFloat")),
                    ("m_nOutputField", Kv3Value::Integer(3)),
                    (
                        "m_InputValue",
                        obj(vec![
                            ("m_nType", s("PF_TYPE_LITERAL")),
                            ("m_flLiteralValue", f(16.0)),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("_class", s("C_INIT_CreateWithinSphereTransform")),
                    ("m_LocalCoordinateSystemSpeedMin", vec3([1.0, 2.0, 3.0])),
                    ("m_LocalCoordinateSystemSpeedMax", vec3([4.0, 5.0, 6.0])),
                ]),
                obj(vec![
                    ("_class", s("C_INIT_VelocityRandom")),
                    ("m_LocalCoordinateSystemSpeedMin", vec3([10.0, 0.0, 0.0])),
                    ("m_LocalCoordinateSystemSpeedMax", vec3([20.0, 0.0, 0.0])),
                ]),
            ]),
        ),
        (
            "m_Operators",
            Kv3Value::Array(vec![
                obj(vec![
                    ("_class", s("C_OP_InterpolateRadius")),
                    ("m_bDisableOperator", Kv3Value::Bool(true)),
                    ("m_flEndScale", f(99.0)),
                ]),
                obj(vec![
                    ("_class", s("C_OP_InterpolateRadius")),
                    ("m_flStartScale", f(0.5)),
                    ("m_flEndScale", f(2.0)),
                    ("m_flBias", f(0.75)),
                ]),
                obj(vec![
                    ("_class", s("C_OP_FadeOut")),
                    ("m_flFadeOutTimeMin", f(0.3)),
                    ("m_flFadeOutTimeMax", f(0.6)),
                    ("m_bProportional", Kv3Value::Bool(false)),
                ]),
            ]),
        ),
        (
            "m_Emitters",
            Kv3Value::Array(vec![obj(vec![
                ("_class", s("C_OP_InstantaneousEmitter")),
                ("m_flStartTime", f(0.05)),
            ])]),
        ),
        (
            "m_Renderers",
            Kv3Value::Array(vec![
                obj(vec![
                    ("_class", s("C_OP_RenderSprites")),
                    ("m_flOverbrightFactor", f(2.5)),
                    ("m_flRadiusScale", f(1.25)),
                ]),
                obj(vec![
                    ("_class", s("C_OP_RenderSprites")),
                    ("m_bOnlyRenderInEffectsBloomPass", Kv3Value::Bool(true)),
                    ("m_bDisableOperator", Kv3Value::Bool(true)),
                    ("m_flOverbrightFactor", f(3.0)),
                ]),
                obj(vec![
                    ("_class", s("C_OP_RenderSprites")),
                    ("m_bOnlyRenderInEffectsBloomPass", Kv3Value::Bool(true)),
                    (
                        "m_nOutputBlendMode",
                        s("PARTICLE_OUTPUT_BLEND_MODE_LIGHTEN"),
                    ),
                    ("m_flOverbrightFactor", f(6.0)),
                ]),
            ]),
        ),
    ]);

    let profile = ParticleProfile::from_kv3("muzzleSmoke", &graph);
    assert_eq!(profile.life, Some([0.2, 0.5]));
    assert_eq!(profile.radius, Some([16.0, 16.0]));
    assert_eq!(profile.color, Some([[255.0, 128.0, 0.0]; 2]));
    assert_eq!(profile.growth, Some([0.5, 2.0, 0.75]));
    assert_eq!(profile.velocity, Some([[11.0, 2.0, 3.0], [24.0, 5.0, 6.0]]));
    assert_eq!(profile.fade_out, Some([0.3, 0.6]));
    assert!(profile.fade_out_absolute);
    assert_eq!(profile.birth_times, vec![0.05]);
    assert_eq!(profile.overbright, Some(2.5));
    assert_eq!(profile.bloom_overbright, Some(6.0));
    assert_eq!(profile.bloom_lighten, Some(true));
    assert_eq!(profile.radius_scale, Some(1.25));
}

#[test]
fn extracts_he_lens_distance_alpha_curve() {
    let graph = obj(vec![
        (
            "m_PreEmissionOperators",
            Kv3Value::Array(vec![obj(vec![
                ("_class", s("C_OP_DistanceBetweenCPsToCP")),
                ("m_nOutputCP", f(3.0)),
                ("m_flInputMin", f(100.0)),
                ("m_flInputMax", f(1200.0)),
                ("m_flOutputMin", f(0.0)),
                ("m_flOutputMax", f(1.0)),
            ])]),
        ),
        (
            "m_Initializers",
            Kv3Value::Array(vec![obj(vec![
                ("_class", s("C_INIT_InitFloat")),
                ("m_nOutputField", Kv3Value::Integer(7)),
                (
                    "m_InputValue",
                    obj(vec![
                        ("m_nControlPoint", f(3.0)),
                        (
                            "m_Curve",
                            obj(vec![(
                                "m_spline",
                                Kv3Value::Array(vec![
                                    obj(vec![("x", f(0.0)), ("y", f(1.0))]),
                                    obj(vec![("x", f(1.0)), ("y", f(0.0))]),
                                ]),
                            )]),
                        ),
                    ]),
                ),
            ])]),
        ),
    ]);

    let profile = ParticleProfile::from_kv3("heLens", &graph);
    let da = profile.distance_alpha.expect("distance_alpha");
    assert_eq!(da.input, [100.0, 1200.0]);
    assert_eq!(da.output, [0.0, 1.0]);
    assert_eq!(da.curve, vec![[0.0, 1.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]]);
}

#[test]
fn extracts_max_particles_budget_from_kv3() {
    let graph = obj(vec![("m_nMaxParticles", Kv3Value::Integer(9))]);
    assert_eq!(
        ParticleProfile::from_kv3("heBriefDebris", &graph).max_particles,
        Some(9)
    );
    let empty = obj(vec![]);
    assert_eq!(
        ParticleProfile::from_kv3("heBriefDebris", &empty).max_particles,
        None
    );
}

#[test]
fn extracts_standard_muzzle_light_and_screen_space_fade() {
    let literal = |v| {
        obj(vec![
            ("m_nType", s("PF_TYPE_LITERAL")),
            ("m_flLiteralValue", f(v)),
        ])
    };
    let graph = obj(vec![(
        "m_Renderers",
        Kv3Value::Array(vec![
            obj(vec![
                ("_class", s("C_OP_RenderStandardLight")),
                ("m_flIntensity", literal(0.2)),
                ("m_flRadiusMultiplier", literal(0.5)),
                (
                    "m_vecColorScale",
                    obj(vec![
                        ("m_nType", s("PVEC_TYPE_LITERAL_COLOR")),
                        ("m_LiteralColor", vec3([226., 125., 37.])),
                    ]),
                ),
            ]),
            obj(vec![
                ("_class", s("C_OP_RenderSprites")),
                ("m_flStartFadeSize", literal(0.1)),
                ("m_flEndFadeSize", literal(0.65)),
            ]),
        ]),
    )]);
    let p = ParticleProfile::from_kv3("muzzleLight", &graph);
    assert_eq!(p.light_color, Some([226., 125., 37.]));
    assert_eq!(p.light_radius_scale, Some(0.5));
    assert_eq!(p.light_intensity, Some(0.2));
    assert_eq!(p.fade_size, Some([0.1, 0.65]));
}
