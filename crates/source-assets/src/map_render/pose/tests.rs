//! Skeletons and animations built in code: no game bytes are involved.
use super::*;

const DECODERS: [&str; 6] = [
    "CCompressedStaticQuaternion",
    "CCompressedStaticFullVector3",
    "CCompressedStaticVector3",
    "CCompressedDeltaVector3",
    "CCompressedStaticFloat",
    "CCompressedFancyNewThing",
];

fn object(members: Vec<(&str, Kv3Value)>) -> Kv3Value {
    Kv3Value::Object(
        members
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn list(values: impl IntoIterator<Item = Kv3Value>) -> Kv3Value {
    Kv3Value::Array(values.into_iter().collect())
}

fn string(value: &str) -> Kv3Value {
    Kv3Value::String(value.to_owned())
}

fn int(value: i64) -> Kv3Value {
    Kv3Value::Integer(value)
}

fn floats<const N: usize>(values: [f32; N]) -> Kv3Value {
    list(
        values
            .into_iter()
            .map(|value| Kv3Value::Float(value.into())),
    )
}

fn bytes(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A skeleton of bones `bone0`, `bone1`... with these parents and places, none
/// of them turned.
pub(in super::super) fn skeleton(bones: &[(i64, [f32; 3])]) -> Kv3Value {
    object(vec![(
        "m_modelSkeleton",
        object(vec![
            (
                "m_boneName",
                list((0..bones.len()).map(|bone| string(&format!("bone{bone}")))),
            ),
            ("m_nParent", list(bones.iter().map(|bone| int(bone.0)))),
            (
                "m_bonePosParent",
                list(bones.iter().map(|bone| floats(bone.1))),
            ),
            (
                "m_boneRotParent",
                list(bones.iter().map(|_| floats([0.0, 0.0, 0.0, 1.0]))),
            ),
            (
                "m_boneScaleParent",
                list(bones.iter().map(|_| Kv3Value::Float(1.0))),
            ),
        ]),
    )])
}

/// What one segment says: its decoder, the variable, the bones it covers and
/// the values.
pub(in super::super) type Segment = (&'static str, &'static str, Vec<i16>, Vec<u8>);

/// A rig whose only animation, `name`, holds these segments.
pub(in super::super) fn rig(data: &Kv3Value, name: &str, segments: &[Segment]) -> Rig {
    // Channel elements are numbered apart from the bones they name.
    let channels = segments.iter().map(|(_, variable, bones, _)| {
        object(vec![
            ("m_szChannelClass", string("BoneChannel")),
            ("m_szVariableName", string(variable)),
            (
                "m_nElementIndexArray",
                list(bones.iter().map(|&bone| int(i64::from(bone) + 10))),
            ),
            (
                "m_szElementNameArray",
                list(bones.iter().map(|bone| string(&format!("BONE{bone}")))),
            ),
        ])
    });
    let records = segments.iter().enumerate().map(|(channel, segment)| {
        let (decoder, _, bones, values) = segment;
        let decoder = DECODERS.iter().position(|known| known == decoder).unwrap();
        let count = i16::try_from(bones.len()).unwrap();
        let mut container = Vec::new();
        for value in [i16::try_from(decoder).unwrap(), 0, count, 0] {
            container.extend_from_slice(&value.to_le_bytes());
        }
        for bone in bones {
            container.extend_from_slice(&(bone + 10).to_le_bytes());
        }
        container.extend_from_slice(values);
        object(vec![
            ("m_container", Kv3Value::Blob(container)),
            ("m_nLocalChannel", int(i64::try_from(channel).unwrap())),
        ])
    });
    let animation = object(vec![
        ("m_name", string(name)),
        (
            "m_pData",
            object(vec![(
                "m_frameblockArray",
                list([object(vec![
                    ("m_nStartFrame", int(0)),
                    (
                        "m_segmentIndexArray",
                        list((0..segments.len()).map(|i| int(i64::try_from(i).unwrap()))),
                    ),
                ])]),
            )]),
        ),
    ]);
    let animations = object(vec![
        ("m_animArray", list([animation])),
        (
            "m_decoderArray",
            list(DECODERS.map(|name| object(vec![("m_szName", string(name))]))),
        ),
        ("m_segmentArray", list(records)),
    ]);
    let key = object(vec![("m_dataChannelArray", list(channels))]);
    Rig::new(data, animations, key).unwrap()
}

/// A quarter turn about Z, packed: x and y zero, z the largest storable value
/// and w left out.
pub(in super::super) const QUARTER_TURN: [u8; 6] = [0x00, 0x40, 0x00, 0x40, 0xff, 0x7f];

fn moved(pose: Pose) -> Transform {
    match pose {
        Pose::Moved(transform) => transform,
        other => panic!("not moved: {other:?}"),
    }
}

fn near(actual: [f32; 3], expected: [f32; 3]) {
    for (a, b) in actual.iter().zip(expected) {
        assert!((a - b).abs() < 1e-2, "{actual:?} {expected:?}");
    }
}

#[test]
fn moves_the_mesh_from_the_stored_pose_to_frame_zero() {
    // One bone ten units out, which the animation turns about its own origin.
    let data = skeleton(&[(-1, [10.0, 0.0, 0.0])]);
    let rig = rig(
        &data,
        "ref",
        &[(
            "CCompressedStaticQuaternion",
            "Angle",
            vec![0],
            QUARTER_TURN.to_vec(),
        )],
    );
    let delta = moved(rig.pose("REF"));
    // The bone stays where it is; what lay ahead of it now lies to its left.
    near(delta.apply([10.0, 0.0, 0.0]), [10.0, 0.0, 0.0]);
    near(delta.apply([11.0, 0.0, 2.0]), [10.0, 1.0, 2.0]);
    assert_eq!(rig.pose("open"), Pose::Missing);
}

#[test]
fn composes_children_with_their_parents_and_reads_every_vector_form() {
    // A child that the animation leaves alone moves with its parent.
    let data = skeleton(&[(-1, [0.0; 3]), (0, [5.0, 0.0, 0.0])]);
    for (decoder, values) in [
        ("CCompressedStaticFullVector3", bytes(&[1.0, 2.0, 3.0])),
        // Halves: 1, 2 and 3.
        (
            "CCompressedStaticVector3",
            vec![0x00, 0x3c, 0x00, 0x40, 0x00, 0x42],
        ),
        // A base and the delta of frame 0.
        (
            "CCompressedDeltaVector3",
            [
                bytes(&[0.0, 0.0, 0.0]),
                vec![0x00, 0x3c, 0x00, 0x40, 0x00, 0x42],
            ]
            .concat(),
        ),
    ] {
        let rig = rig(&data, "ref", &[(decoder, "Position", vec![0], values)]);
        let delta = moved(rig.pose("ref"));
        near(delta.apply([0.0; 3]), [1.0, 2.0, 3.0]);
        near(delta.apply([5.0, 0.0, 0.0]), [6.0, 2.0, 3.0]);
    }
    let scaled = rig(
        &data,
        "ref",
        &[("CCompressedStaticFloat", "Scale", vec![0], bytes(&[2.0]))],
    );
    near(
        moved(scaled.pose("ref")).apply([5.0, 1.0, 0.0]),
        [10.0, 2.0, 0.0],
    );
}

#[test]
fn model_sequence_preserves_independent_bone_scaling() {
    let data = skeleton(&[(-1, [0.0; 3]), (0, [0.0; 3]), (1, [0.0, 0.0, 2.0])]);
    let model = crate::map_render::model::Model {
        rig: Some(rig(
            &data,
            "thrown",
            &[(
                "CCompressedStaticFloat",
                "Scale",
                vec![1, 2],
                bytes(&[1.5, 0.0001]),
            )],
        )),
        ..Default::default()
    };
    assert_eq!(
        model.first_frame_bones("absent").unwrap(),
        [] as [[[f32; 4]; 3]; 0]
    );
    let pose = model.first_frame_bones("thrown").unwrap();
    assert_eq!(pose.len(), 3);
    assert_eq!(pose[0], Transform::IDENTITY.0);
    near(Transform(pose[1]).apply([1.0, 0.0, 0.0]), [1.5, 0.0, 0.0]);
    near(Transform(pose[2]).apply([1.0, 0.0, 0.0]), [0.0, 0.0, 3.0]);
}

#[test]
fn leaves_the_bind_pose_when_bones_differ_or_an_animation_cannot_be_read() {
    let data = skeleton(&[(-1, [0.0; 3]), (-1, [0.0; 3])]);
    let vector = "CCompressedStaticFullVector3";
    let apart = |second: f32| {
        let values = bytes(&[1.0, 0.0, 0.0, second, 0.0, 0.0]);
        rig(&data, "ref", &[(vector, "Position", vec![0, 1], values)]).pose("ref")
    };
    assert!(matches!(apart(1.2), Pose::Moved(_)));
    assert_eq!(apart(1.5), Pose::Unreadable);

    let unknown = rig(
        &data,
        "ref",
        &[("CCompressedFancyNewThing", "Position", vec![0], vec![0; 12])],
    );
    assert_eq!(unknown.pose("ref"), Pose::Unreadable);
    let short = rig(&data, "ref", &[(vector, "Position", vec![0], vec![0; 4])]);
    assert_eq!(short.pose("ref"), Pose::Unreadable);
}

#[test]
fn unpacks_the_omitted_component_from_its_flags() {
    const SIGN: u16 = 0x8000;
    near_quaternion(quaternion(QUARTER_TURN), [0.0, 0.0, 0.707, 0.707]);
    // The signs of the first two words name the omitted component, that of the
    // third its sign.
    // The range flag and 0.5.
    let half = 0x6d41_u16;
    let pack = |signs: [u16; 3]| {
        let mut bytes = [0; 6];
        for (pair, sign) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(signs) {
            *pair = (half | sign).to_le_bytes();
        }
        quaternion(bytes)
    };
    for (signs, expected) in [
        ([0, 0, 0], [0.5, 0.5, 0.5, 0.5]),
        ([0, 0, SIGN], [0.5, 0.5, 0.5, -0.5]),
        ([0, SIGN, SIGN], [-0.5, 0.5, 0.5, 0.5]),
        ([SIGN, 0, SIGN], [0.5, -0.5, 0.5, 0.5]),
        ([SIGN, SIGN, SIGN], [0.5, 0.5, -0.5, 0.5]),
    ] {
        near_quaternion(pack(signs), expected);
    }
}

fn near_quaternion(actual: [f32; 4], expected: [f32; 4]) {
    for (a, b) in actual.iter().zip(expected) {
        assert!((a - b).abs() < 1e-3, "{actual:?} {expected:?}");
    }
}
