//! Source 2 vertex tangent frames, ported literally from `ValveResourceFormat`
//! (VRF, commit-independent names): `Resource/Blocks/VBIB.cs`
//! `DecompressNormalTangents2` (CS2 `R32_UINT` packed frame), `DecompressNormal` /
//! `DecompressTangent` (v1 `R8G8B8A8_UNORM`), mirrored in the shader twin
//! `Renderer/Shaders/common/compression.slang` `DecompressNormalTangent2`.
//! The bitangent is `cross(normal, tangent.xyz) * sign(tangent.w)`, VRF
//! `Renderer/Shaders/common/utils.slang` `GetBitangent`.

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let length = v.iter().map(|value| value * value).sum::<f32>().sqrt();
    if length > 0.0 {
        v.map(|value| value / length)
    } else {
        [0.0; 3]
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// VRF `DecompressNormalTangents2`: sign bit 0, tangent angle bits 1..=11, octahedral
/// normal X bits 12..=21 and Y bits 22..=31. Returns the unit normal and the tangent
/// with the bitangent sign in `w` (bit 0 clear is negative).
pub(super) fn r32_uint_frame(packed: u32) -> ([f32; 3], [f32; 4]) {
    let sign_bit = packed & 1;
    let t_bits = f32::from(((packed >> 1) & 0x7ff) as u16);
    let x_bits = f32::from(((packed >> 12) & 0x3ff) as u16);
    let y_bits = f32::from(((packed >> 22) & 0x3ff) as u16);
    let x = (x_bits / 1023.0) * 2.0 - 1.0;
    let y = (y_bits / 1023.0) * 2.0 - 1.0;
    let derived_z = 1.0 - x.abs() - y.abs();
    let compensation = (-derived_z).clamp(0.0, 1.0);
    let unfold = |value: f32| {
        if value >= 0.0 {
            value - compensation
        } else {
            value + compensation
        }
    };
    let normal = normalize([unfold(x), unfold(y), derived_z]);
    let tangent_sign = if normal[2] >= 0.0 { 1.0 } else { -1.0 };
    let rcp_tangent_z = 1.0 / (tangent_sign + normal[2]);
    let unaligned = [
        -tangent_sign * (normal[0] * normal[0]) * rcp_tangent_z + 1.0,
        -tangent_sign * ((normal[0] * normal[1]) * rcp_tangent_z),
        -tangent_sign * normal[0],
    ];
    let angle = t_bits / 2047.0 * std::f32::consts::TAU;
    let (sin, cos) = angle.sin_cos();
    let turned = cross(normal, unaligned);
    let tangent: [f32; 3] = std::array::from_fn(|axis| unaligned[axis] * cos + turned[axis] * sin);
    let w = if sign_bit == 0 { -1.0 } else { 1.0 };
    (normal, [tangent[0], tangent[1], tangent[2], w])
}

/// VRF `DecompressNormal`: two bytes folded around their sign bits.
fn byte_pair_direction(x: u8, y: u8) -> [f32; 3] {
    let mut x = f32::from(x) - 128.0;
    let mut y = f32::from(y) - 128.0;
    let z_sign_bit = if x < 0.0 { 1.0 } else { 0.0 };
    let t_sign_bit = if y < 0.0 { 1.0 } else { 0.0 };
    let z_sign = -(2.0 * z_sign_bit - 1.0);
    let t_sign = -(2.0 * t_sign_bit - 1.0);
    x = x * z_sign - z_sign_bit;
    y = y * t_sign - t_sign_bit;
    x -= 64.0;
    y -= 64.0;
    let x_sign_bit = if x < 0.0 { 1.0 } else { 0.0 };
    let y_sign_bit = if y < 0.0 { 1.0 } else { 0.0 };
    let x_sign = -(2.0 * x_sign_bit - 1.0);
    let y_sign = -(2.0 * y_sign_bit - 1.0);
    x = (x * x_sign - x_sign_bit) / 63.0;
    y = (y * y_sign - y_sign_bit) / 63.0;
    let z = 1.0 - x - y;
    let oolen = 1.0 / (x * x + y * y + z * z).sqrt();
    [x * oolen * x_sign, y * oolen * y_sign, z * oolen * z_sign]
}

/// VRF `DecompressTangent` over bytes 2 and 3 of a v1 `R8G8B8A8_UNORM` NORMAL; the
/// bitangent sign is negative when byte 3 is below 128.
pub(super) fn rgba8_tangent(bytes: [u8; 4]) -> [f32; 4] {
    let [x, y, z] = byte_pair_direction(bytes[2], bytes[3]);
    [x, y, z, if bytes[3] < 128 { -1.0 } else { 1.0 }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn packed_frames_decode_orthonormal_with_unit_sign() {
        for x in (0..1024u32).step_by(31) {
            for y in (0..1024u32).step_by(37) {
                for t in [0u32, 1, 511, 1023, 1500, 2047] {
                    for sign in [0u32, 1] {
                        let packed = (y << 22) | (x << 12) | (t << 1) | sign;
                        let (normal, tangent) = r32_uint_frame(packed);
                        let t3 = [tangent[0], tangent[1], tangent[2]];
                        assert!((dot(normal, normal) - 1.0).abs() < 1e-4, "{packed:#x}");
                        assert!((dot(t3, t3) - 1.0).abs() < 1e-3, "{packed:#x}");
                        assert!(dot(normal, t3).abs() < 1e-3, "{packed:#x}");
                        assert_eq!(tangent[3].abs(), 1.0);
                        assert_eq!(tangent[3], if sign == 0 { -1.0 } else { 1.0 });
                    }
                }
            }
        }
    }

    #[test]
    fn tangent_angle_rotates_about_the_normal() {
        // Same normal, angle bits 511 apart: the tangents differ by 511 / 2047 of a turn.
        let base = (700u32 << 22) | (300 << 12);
        let (n0, t0) = r32_uint_frame(base);
        let (n1, t1) = r32_uint_frame(base | (511 << 1));
        assert_eq!(n0, n1);
        let d = dot([t0[0], t0[1], t0[2]], [t1[0], t1[1], t1[2]]);
        let expected = (511.0 / 2047.0 * std::f32::consts::TAU).cos();
        assert!((d - expected).abs() < 1e-4, "{d} vs {expected}");
    }

    #[test]
    fn byte_tangents_are_unit_with_vrf_sign() {
        for b2 in (0..=255u8).step_by(5) {
            for b3 in (0..=255u8).step_by(7) {
                let tangent = rgba8_tangent([0, 0, b2, b3]);
                let t3 = [tangent[0], tangent[1], tangent[2]];
                assert!((dot(t3, t3) - 1.0).abs() < 1e-4);
                assert_eq!(tangent[3], if b3 < 128 { -1.0 } else { 1.0 });
            }
        }
    }
}
