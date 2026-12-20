//! CS2 Rubikon `VPhysXAggregateData_t` ragdolls in Source coordinates.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::Source;
use crate::{Kv3Value, Resource, Result, SourceAssetError, decode_kv3, decode_physics_kv3};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeRagdollPhysics {
    /// Valve part order, used by the joint and collision pair indices.
    pub bodies: Vec<NativeRagdollBody>,
    pub joints: Vec<NativeRagdollJoint>,
    /// Unordered body pairs with collision disabled by a joint, sorted and deduplicated.
    pub disabled_collision_pairs: Vec<[u16; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeRagdollBody {
    pub bone_name: String,
    pub mass: f32,
    pub dynamics: NativeRagdollDynamics,
    /// Model-space position in Source units, Z up.
    pub bind_translation: [f32; 3],
    /// Model-space quaternion in XYZW order.
    pub bind_rotation: [f32; 4],
    // All collider coordinates and radii are body-local Source units.
    pub capsules: Vec<NativeRagdollCapsule>,
    pub spheres: Vec<NativeRagdollSphere>,
    pub hull_points: Vec<Vec<[f32; 3]>>,
}

/// Rubikon part properties and the contact material selected by its shapes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeRagdollDynamics {
    pub inertia_scale: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub friction: f32,
    pub restitution: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeRagdollCapsule {
    /// Centers of the two hemispheres, in body-local coordinates.
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub radius: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeRagdollSphere {
    pub center: [f32; 3],
    pub radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeRagdollJointKind {
    Spherical,
    Revolute,
    Conical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeRagdollJoint {
    pub parent_body: u16,
    pub child_body: u16,
    pub kind: NativeRagdollJointKind,
    /// Position in the first body's local frame, in Source units.
    pub parent_frame_pos: [f32; 3],
    /// Orientation in the first body's local frame, in XYZW order.
    pub parent_frame_rot: [f32; 4],
    /// Position in the second body's local frame, in Source units.
    pub child_frame_pos: [f32; 3],
    /// Orientation in the second body's local frame, in XYZW order.
    pub child_frame_rot: [f32; 4],
    /// Minimum and maximum swing angle, or None when the swing limit is disabled.
    pub swing_limit_rad: Option<[f32; 2]>,
    /// Minimum and maximum twist angle, or None when the twist limit is disabled.
    pub twist_limit_rad: Option<[f32; 2]>,
    pub friction: f32,
    pub linear_damping_ratio: f32,
    pub angular_damping_ratio: f32,
}

fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidPhysics(message.into())
}

pub(super) fn read(source: &Source, bytes: &[u8]) -> Result<Option<NativeRagdollPhysics>> {
    let resource = Resource::parse(bytes)?;
    let surfaces = || {
        let data = source.read("surfaceproperties/surfaceproperties.vsurf")?;
        decode_kv3(Resource::parse(&data)?.required(*b"DATA")?.data)
    };
    if resource.unique(*b"PHYS")?.is_some()
        && let Some(physics) = extract(&decode_physics_kv3(bytes)?, surfaces)?
    {
        return Ok(Some(physics));
    }
    let data = decode_kv3(resource.required(*b"DATA")?.data)?;
    let Some(references) = data.object()?.get("m_refPhysicsData") else {
        return Ok(None);
    };
    let mut ragdoll = None;
    for reference in references.array()? {
        let path = reference.string()?;
        if path.is_empty() {
            continue;
        }
        let bytes = source.read(path.strip_suffix("_c").unwrap_or(path))?;
        let physics = Resource::parse(&bytes)?;
        let root = decode_kv3(physics.required(*b"DATA")?.data)?;
        if let Some(physics) = extract(&root, surfaces)?
            && ragdoll.replace(physics).is_some()
        {
            return Err(invalid("model references multiple ragdoll aggregates"));
        }
    }
    Ok(ragdoll)
}

fn extract(
    root: &Kv3Value,
    load_surfaces: impl FnOnce() -> Result<Kv3Value>,
) -> Result<Option<NativeRagdollPhysics>> {
    let Some(joints) = root.object()?.get("m_joints") else {
        return Ok(None);
    };
    let joints = joints.array()?;
    if joints.is_empty() {
        return Ok(None);
    }
    let table = load_surfaces()?;
    let surfaces = table.field("SurfacePropertiesList")?.array()?;
    let materials = root
        .field("m_surfacePropertyHashes")?
        .array()?
        .iter()
        .map(|hash| {
            let hash = hash.unsigned()?;
            let surface = surfaces
                .iter()
                .find(|item| item.get("m_nameHash").and_then(|v| v.unsigned().ok()) == Some(hash))
                .ok_or_else(|| invalid(format!("unknown ragdoll surface {hash}")))?;
            let physics = surface.field("physics")?;
            Ok([
                nonnegative(physics, "friction")?,
                nonnegative(physics, "elasticity")?,
            ])
        })
        .collect::<Result<Vec<_>>>()?;
    let parts = root.field("m_parts")?.array()?;
    let poses = root.field("m_bindPose")?.array()?;
    let names = root.field("m_boneNames")?.array()?;
    let bone_parents = root.field("m_boneParents")?.array()?;
    if parts.len() != poses.len() || parts.len() != bone_parents.len() {
        return Err(invalid(
            "ragdoll part, bind pose, and bone mapping counts differ",
        ));
    }
    let bodies = parts
        .iter()
        .zip(poses)
        .zip(bone_parents)
        .map(|((part, pose), parent)| {
            let name = names
                .get(parent.index()?)
                .ok_or_else(|| invalid("ragdoll part bone index outside name table"))?
                .string()?;
            if name.is_empty() {
                return Err(invalid("ragdoll part has an empty bone name"));
            }
            body(part, pose, name, &materials)
        })
        .collect::<Result<_>>()?;
    let mut disabled = BTreeSet::new();
    let joints = joints
        .iter()
        .map(|value| {
            let joint = joint(value, parts.len())?;
            if !value.field("m_bEnableCollision")?.boolean()? {
                let mut pair = [joint.parent_body, joint.child_body];
                pair.sort_unstable();
                disabled.insert(pair);
            }
            Ok(joint)
        })
        .collect::<Result<_>>()?;
    Ok(Some(NativeRagdollPhysics {
        bodies,
        joints,
        disabled_collision_pairs: disabled.into_iter().collect(),
    }))
}

fn body(
    part: &Kv3Value,
    pose: &Kv3Value,
    name: &str,
    materials: &[[f32; 2]],
) -> Result<NativeRagdollBody> {
    let (bind_translation, bind_rotation) = bind_pose(pose)?;
    let shape = part.field("m_rnShape")?;
    // All the primitives in an agent part form a single compound collider.
    let mut material = None;
    let mut check_surface = |desc: &Kv3Value| -> Result<()> {
        let index = desc.field("m_nSurfacePropertyIndex")?.index()?;
        if material.replace(index).is_some_and(|prior| prior != index) {
            return Err(invalid("ragdoll part mixes contact materials"));
        }
        Ok(())
    };
    let capsules = shape
        .field("m_capsules")?
        .array()?
        .iter()
        .map(|desc| {
            check_surface(desc)?;
            let capsule = desc.field("m_Capsule")?;
            let [start, end] = capsule.field("m_vCenter")?.array()? else {
                return Err(invalid("ragdoll capsule requires two centers"));
            };
            Ok(NativeRagdollCapsule {
                start: finite(start.vector()?)?,
                end: finite(end.vector()?)?,
                radius: positive(capsule, "m_flRadius")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let spheres = shape
        .field("m_spheres")?
        .array()?
        .iter()
        .map(|desc| {
            check_surface(desc)?;
            let sphere = desc.field("m_Sphere")?;
            Ok(NativeRagdollSphere {
                center: finite(sphere.field("m_vCenter")?.vector()?)?,
                radius: positive(sphere, "m_flRadius")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let hull_points = shape
        .field("m_hulls")?
        .array()?
        .iter()
        .map(|desc| {
            check_surface(desc)?;
            hull(desc)
        })
        .collect::<Result<Vec<_>>>()?;
    if !shape.field("m_meshes")?.array()?.is_empty() {
        return Err(invalid("triangle mesh in ragdoll body"));
    }
    let index = material.ok_or_else(|| invalid(format!("ragdoll body {name} has no collider")))?;
    let &[friction, restitution] = materials
        .get(index)
        .ok_or_else(|| invalid("ragdoll surface index outside material table"))?;
    Ok(NativeRagdollBody {
        bone_name: name.to_owned(),
        mass: positive(part, "m_flMass")?,
        dynamics: NativeRagdollDynamics {
            inertia_scale: positive(part, "m_flInertiaScale")?,
            linear_damping: nonnegative(part, "m_flLinearDamping")?,
            angular_damping: nonnegative(part, "m_flAngularDamping")?,
            friction,
            restitution,
        },
        bind_translation,
        bind_rotation,
        capsules,
        spheres,
        hull_points,
    })
}

fn hull(desc: &Kv3Value) -> Result<Vec<[f32; 3]>> {
    let hull = desc.field("m_Hull")?;
    let vertices = match hull.get("m_VertexPositions") {
        Some(vertices) => vertices,
        None => hull.field("m_Vertices")?,
    };
    let (points, remainder) = vertices.blob()?.as_chunks::<12>();
    if !remainder.is_empty() || points.len() < 4 {
        return Err(invalid("invalid ragdoll hull vertex buffer"));
    }
    points
        .iter()
        .map(|point| {
            let (axes, _) = point.as_chunks::<4>();
            finite([axes[0], axes[1], axes[2]].map(f32::from_le_bytes))
        })
        .collect()
}

fn joint(value: &Kv3Value, body_count: usize) -> Result<NativeRagdollJoint> {
    let body_index = |name| {
        let index = value.field(name)?.index()?;
        u16::try_from(index)
            .ok()
            .filter(|_| index < body_count)
            .ok_or_else(|| invalid(format!("joint {name} outside ragdoll part table")))
    };
    let parent_body = body_index("m_nBody1")?;
    let child_body = body_index("m_nBody2")?;
    if parent_body == child_body {
        return Err(invalid("ragdoll joint connects a body to itself"));
    }
    let kind = match value.field("m_nType")?.index()? {
        1 => NativeRagdollJointKind::Spherical,
        3 => NativeRagdollJointKind::Revolute,
        4 => NativeRagdollJointKind::Conical,
        other => return Err(invalid(format!("unsupported ragdoll joint type {other}"))),
    };
    let (parent_frame_pos, parent_frame_rot) = joint_frame(value.field("m_Frame1")?)?;
    let (child_frame_pos, child_frame_rot) = joint_frame(value.field("m_Frame2")?)?;
    Ok(NativeRagdollJoint {
        parent_body,
        child_body,
        kind,
        parent_frame_pos,
        parent_frame_rot,
        child_frame_pos,
        child_frame_rot,
        swing_limit_rad: angle_limit(value, "m_bEnableSwingLimit", "m_SwingLimit")?,
        twist_limit_rad: angle_limit(value, "m_bEnableTwistLimit", "m_TwistLimit")?,
        friction: scalar(value, "m_flFriction")?,
        linear_damping_ratio: scalar(value, "m_flLinearDampingRatio")?,
        angular_damping_ratio: scalar(value, "m_flAngularDampingRatio")?,
    })
}

fn angle_limit(joint: &Kv3Value, enabled: &str, range: &str) -> Result<Option<[f32; 2]>> {
    if !joint.field(enabled)?.boolean()? {
        return Ok(None);
    }
    let range = joint.field(range)?;
    let min = scalar(range, "m_flMin")?;
    let max = scalar(range, "m_flMax")?;
    if min > max {
        return Err(invalid("ragdoll joint limit minimum exceeds maximum"));
    }
    Ok(Some([min, max]))
}

fn joint_frame(value: &Kv3Value) -> Result<([f32; 3], [f32; 4])> {
    let [tx, ty, tz, scale, x, y, z, w] = finite(value.vector()?)?;
    if (scale - 1.0).abs() > 0.001 {
        return Err(invalid("ragdoll joint frame has non-unit scale"));
    }
    let rotation = [x, y, z, w];
    let length = dot(rotation, rotation).sqrt();
    if (length - 1.0).abs() > 0.001 {
        return Err(invalid("ragdoll joint frame rotation is not unit length"));
    }
    Ok(([tx, ty, tz], rotation.map(|value| value / length)))
}

fn bind_pose(value: &Kv3Value) -> Result<([f32; 3], [f32; 4])> {
    let [xx, xy, xz, tx, yx, yy, yz, ty, zx, zy, zz, tz] = finite(value.vector()?)?;
    let rows = [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]];
    let cross = [xy * yz - xz * yy, xz * yx - xx * yz, xx * yy - xy * yx];
    if rows.iter().any(|&row| (dot(row, row) - 1.0).abs() > 0.001)
        || dot(rows[0], rows[1]).abs() > 0.001
        || (dot(cross, rows[2]) - 1.0).abs() > 0.001
    {
        return Err(invalid("ragdoll bind pose is not a rigid transform"));
    }

    // Use the largest quaternion component to avoid a near-zero denominator.
    let terms = [
        1.0 + xx - yy - zz,
        1.0 - xx + yy - zz,
        1.0 - xx - yy + zz,
        1.0 + xx + yy + zz,
    ];
    let numerators = [
        [terms[0], xy + yx, xz + zx, zy - yz],
        [xy + yx, terms[1], yz + zy, xz - zx],
        [xz + zx, yz + zy, terms[2], yx - xy],
        [zy - yz, xz - zx, yx - xy, terms[3]],
    ];
    let index = (0..terms.len())
        .max_by(|&left, &right| terms[left].total_cmp(&terms[right]))
        .unwrap();
    let rotation = numerators[index];
    let length = dot(rotation, rotation).sqrt();
    Ok(([tx, ty, tz], rotation.map(|term| term / length)))
}

fn dot<const N: usize>(left: [f32; N], right: [f32; N]) -> f32 {
    left.into_iter().zip(right).map(|(a, b)| a * b).sum()
}

fn finite<const N: usize>(values: [f32; N]) -> Result<[f32; N]> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(values)
    } else {
        Err(invalid("non-finite ragdoll value"))
    }
}

#[allow(clippy::cast_possible_truncation, reason = "Rubikon scalars are f32")]
fn scalar(object: &Kv3Value, field: &str) -> Result<f32> {
    let [value] = finite([object.field(field)?.float()? as f32])?;
    Ok(value)
}

fn positive(object: &Kv3Value, field: &str) -> Result<f32> {
    let value = scalar(object, field)?;
    if value <= 0.0 {
        return Err(invalid(format!("ragdoll {field} must be positive")));
    }
    Ok(value)
}

fn nonnegative(object: &Kv3Value, field: &str) -> Result<f32> {
    let value = scalar(object, field)?;
    if value < 0.0 {
        return Err(invalid(format!("negative ragdoll {field}")));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object<const N: usize>(fields: [(&str, Kv3Value); N]) -> Kv3Value {
        Kv3Value::Object(fields.map(|(name, value)| (name.to_owned(), value)).into())
    }

    fn vector(values: impl IntoIterator<Item = f64>) -> Kv3Value {
        Kv3Value::Array(values.into_iter().map(Kv3Value::Float).collect())
    }

    fn surfaces() -> Kv3Value {
        let physics = object([
            ("friction", Kv3Value::Float(0.75)),
            ("elasticity", Kv3Value::Float(0.25)),
        ]);
        let material = object([("m_nameHash", Kv3Value::Unsigned(42)), ("physics", physics)]);
        object([("SurfacePropertiesList", Kv3Value::Array(vec![material]))])
    }

    fn fixture() -> Kv3Value {
        use Kv3Value::{Array, Blob, Bool, Float, Integer, String};
        let vertices: [f32; 12] = [0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1.];
        let vertices = Blob(vertices.into_iter().flat_map(f32::to_le_bytes).collect());
        let hull = object([("m_VertexPositions", vertices)]);
        let centers = Array(vec![vector([0., 1., 0.]), vector([0., 4., 0.])]);
        let capsule = object([("m_flRadius", Float(1.5)), ("m_vCenter", centers)]);
        let sphere = object([
            ("m_flRadius", Float(2.)),
            ("m_vCenter", vector([0., 0., 1.])),
        ]);
        let primitive =
            |name, value| object([(name, value), ("m_nSurfacePropertyIndex", Integer(0))]);
        let shape = object([
            ("m_capsules", Array(vec![primitive("m_Capsule", capsule)])),
            ("m_spheres", Array(vec![primitive("m_Sphere", sphere)])),
            ("m_hulls", Array(vec![primitive("m_Hull", hull)])),
            ("m_meshes", Array(vec![])),
        ]);
        let part = object([
            ("m_rnShape", shape),
            ("m_flMass", Float(25.)),
            ("m_flInertiaScale", Float(5.)),
            ("m_flLinearDamping", Float(0.)),
            ("m_flAngularDamping", Float(2.)),
        ]);
        let frame = vector([1., 2., 3., 1., 0., 0., 0., 1.]);
        let twist = object([("m_flMin", Float(-0.5)), ("m_flMax", Float(1.25))]);
        let joint = object([
            ("m_nBody1", Integer(1)),
            ("m_nBody2", Integer(0)),
            ("m_nType", Integer(4)),
            ("m_Frame1", frame.clone()),
            ("m_Frame2", frame),
            ("m_bEnableCollision", Bool(false)),
            ("m_bEnableSwingLimit", Bool(false)),
            ("m_bEnableTwistLimit", Bool(true)),
            ("m_TwistLimit", twist),
            ("m_flFriction", Float(0.25)),
            ("m_flLinearDampingRatio", Float(0.)),
            ("m_flAngularDampingRatio", Float(0.125)),
        ]);
        let pose = vector([0., -1., 0., 11., 1., 0., 0., 12., 0., 0., 1., 13.]);
        let names = Array(vec![String("pelvis".into()), String("spine_2".into())]);
        object([
            ("m_boneNames", names),
            ("m_surfacePropertyHashes", Array(vec![Integer(42)])),
            ("m_boneParents", Array(vec![Integer(1), Integer(0)])),
            ("m_parts", Array(vec![part.clone(), part])),
            ("m_bindPose", Array(vec![pose.clone(), pose])),
            ("m_joints", Array(vec![joint])),
        ])
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "synthetic constants are exactly representable"
    )]
    fn ragdoll_physics_decodes_shapes_frames_and_limits() {
        let physics = extract(&fixture(), || Ok(surfaces())).unwrap().unwrap();
        let body = &physics.bodies[0];
        assert_eq!(body.bone_name, "spine_2");
        assert_eq!(body.mass, 25.);
        assert_eq!(
            body.dynamics,
            NativeRagdollDynamics {
                inertia_scale: 5.,
                linear_damping: 0.,
                angular_damping: 2.,
                friction: 0.75,
                restitution: 0.25,
            }
        );
        assert_eq!(body.bind_translation, [11., 12., 13.]);
        let [x, y, z, w] = body.bind_rotation;
        let quarter_turn = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!([x, y], [0., 0.]);
        assert!((z - quarter_turn).abs() < 1e-6 && (w - quarter_turn).abs() < 1e-6);
        let capsule = &body.capsules[0];
        assert_eq!(
            (capsule.start, capsule.end, capsule.radius),
            ([0., 1., 0.], [0., 4., 0.], 1.5)
        );
        let sphere = &body.spheres[0];
        assert_eq!((sphere.center, sphere.radius), ([0., 0., 1.], 2.));
        assert_eq!(
            body.hull_points[0],
            [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]
        );
        let joint = &physics.joints[0];
        assert_eq!(joint.kind, NativeRagdollJointKind::Conical);
        assert_eq!([joint.parent_body, joint.child_body], [1, 0]);
        assert_eq!(joint.parent_frame_pos, [1., 2., 3.]);
        assert_eq!(joint.child_frame_rot, [0., 0., 0., 1.]);
        assert_eq!(joint.swing_limit_rad, None);
        assert_eq!(joint.twist_limit_rad, Some([-0.5, 1.25]));
        assert_eq!(joint.friction, 0.25);
        assert_eq!(joint.angular_damping_ratio, 0.125);
        assert_eq!(physics.disabled_collision_pairs, [[0, 1]]);
    }

    #[test]
    fn ragdoll_physics_rejects_invalid_dynamics_and_unknown_surfaces() {
        for (key, value) in [
            ("m_flInertiaScale", 0.),
            ("m_flLinearDamping", -0.25),
            ("m_flAngularDamping", f64::NAN),
        ] {
            let Kv3Value::Object(mut root) = fixture() else {
                unreachable!()
            };
            let Kv3Value::Array(parts) = root.get_mut("m_parts").unwrap() else {
                unreachable!()
            };
            let Kv3Value::Object(part) = &mut parts[0] else {
                unreachable!()
            };
            part.insert(key.to_owned(), Kv3Value::Float(value));
            assert!(
                extract(&Kv3Value::Object(root), || Ok(surfaces())).is_err(),
                "{key}"
            );
        }
        let empty = object([("SurfacePropertiesList", Kv3Value::Array(vec![]))]);
        assert!(extract(&fixture(), || Ok(empty)).is_err());
    }

    #[test]
    fn ragdoll_physics_rejects_malformed_geometry_and_joints() {
        for (key, value) in [
            ("m_nBody1", Kv3Value::Integer(10)),
            ("m_Frame1", vector([0., 0., 0., 1., 0., 0., 0., 0.])),
            (
                "m_TwistLimit",
                object([
                    ("m_flMin", Kv3Value::Float(1.)),
                    ("m_flMax", Kv3Value::Float(0.)),
                ]),
            ),
        ] {
            let Kv3Value::Object(mut root) = fixture() else {
                unreachable!()
            };
            let Kv3Value::Array(joints) = root.get_mut("m_joints").unwrap() else {
                unreachable!()
            };
            let Kv3Value::Object(joint) = &mut joints[0] else {
                unreachable!()
            };
            joint.insert(key.to_owned(), value);
            assert!(
                extract(&Kv3Value::Object(root), || Ok(surfaces())).is_err(),
                "{key}"
            );
        }
        let bad_vertices = object([("m_VertexPositions", Kv3Value::Blob(vec![0; 49]))]);
        assert!(hull(&object([("m_Hull", bad_vertices)])).is_err());
        assert!(bind_pose(&vector([f64::NAN; 12])).is_err());
        assert!(
            extract(&object([("m_joints", Kv3Value::Array(vec![]))]), || panic!(
                "no ragdoll"
            ))
            .unwrap()
            .is_none()
        );
    }
}
