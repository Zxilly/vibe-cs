//! Single-target X-axis twist drivers authored in the agent and glove VMDLs.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{
    markup::{block, scalar, value},
    model_invalid,
};
use crate::{Kv3Value, Result, map_render::pose::Bone};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NativeTwistConstraint {
    pub bone: usize,
    pub target: usize,
    pub offset: [f32; 4],
    pub weight: f32,
}

// m_nBoneHash is a Source 2 CUtlStringToken (MurmurHash2 of the lowercase name).
fn bone_token(name: &str) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let name = name.to_ascii_lowercase();
    let (words, tail) = name.as_bytes().as_chunks::<4>();
    let mut h = 0x3141_5926 ^ u32::try_from(name.len()).expect("VMDL has a 32-bit size");
    for &word in words {
        let k = u32::from_le_bytes(word).wrapping_mul(M);
        h = h.wrapping_mul(M) ^ (k ^ (k >> 24)).wrapping_mul(M);
    }
    if !tail.is_empty() {
        let mut word = [0; 4];
        word[..tail.len()].copy_from_slice(tail);
        h = (h ^ u32::from_le_bytes(word)).wrapping_mul(M);
    }
    h = (h ^ (h >> 13)).wrapping_mul(M);
    h ^ (h >> 15)
}

fn single<'a>(item: &'a str, key: &str) -> Option<&'a str> {
    let (items, _) = block(value(item, key)?, '[', ']')?;
    let (first, rest) = block(items, '{', '}')?;
    (!rest.contains('{')).then_some(first)
}

fn read(item: &str, ids: &HashMap<u32, usize>) -> Option<NativeTwistConstraint> {
    let resolve = |entry: &str| {
        ids.get(&scalar::<u32>(value(entry, "m_nBoneHash")?)?)
            .copied()
    };
    let slave = single(item, "m_slaves")?;
    let target = single(item, "m_targets")?;
    let (rotation, _) = block(value(target, "m_qOffset")?, '[', ']')?;
    let mut components = rotation.split(',');
    let mut offset = [0.; 4];
    for v in &mut offset {
        *v = components
            .next()?
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|x| x.is_finite())?;
    }
    let weight = scalar::<f32>(value(slave, "m_flWeight")?)?;
    let norm = offset.iter().map(|v| v * v).sum::<f32>();
    if components.next().is_some() || (norm - 1.).abs() > 1e-3 || !weight.is_finite() {
        return None;
    }
    Some(NativeTwistConstraint {
        bone: resolve(slave)?,
        target: resolve(target)?,
        offset,
        weight,
    })
}

pub(super) fn constraints(data: &Kv3Value, bones: &[Bone]) -> Result<Vec<NativeTwistConstraint>> {
    let Some(list) = data
        .get("m_modelInfo")
        .and_then(|v| v.get("m_keyValueText"))
        .and_then(|v| v.string().ok())
        .and_then(|text| value(text, "BoneConstraintList"))
    else {
        return Ok(Vec::new());
    };
    let ids = bones
        .iter()
        .enumerate()
        .map(|(i, b)| (bone_token(&b.name), i))
        .collect();
    let invalid = || model_invalid("invalid CTiltTwistConstraint in BoneConstraintList");
    let (mut items, _) = block(list, '[', ']').ok_or_else(invalid)?;
    let mut constraints = Vec::new();
    while let Some((item, rest)) = block(items, '{', '}') {
        items = rest;
        if value(item, "_class").is_some_and(|s| s.starts_with("\"CTiltTwistConstraint\""))
            && value(item, "m_nTargetAxis").and_then(scalar::<u32>) == Some(0)
            && value(item, "m_nSlaveAxis").and_then(scalar::<u32>) == Some(0)
        {
            constraints.push(read(item, &ids).ok_or_else(invalid)?);
        }
    }
    Ok(constraints)
}
