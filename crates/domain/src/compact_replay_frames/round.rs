//! Selected rounds retain economy and Agent evidence while sharing each smoke field once.
use super::{
    BoundedList, Budget, Dictionary, FieldTable, MAX_PLAYERS_PER_SAMPLE,
    MAX_PROJECTILES_PER_SAMPLE, Projectile, bounded_vec, encode_projectiles, read_weapon_fires,
    restore_fields, restore_projectiles, weapon_fires_empty,
};
use crate::{
    REPLAY_MAX_FRAMES, ReplayBomb, ReplaySmokeKeyframe, ReplayWeaponFire, RoundReplayFrame,
    RoundReplayPlayer, analysis::deserialize_required_nullable,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use std::borrow::Cow;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample<'a> {
    tick: u64,
    #[serde(deserialize_with = "read_players")]
    players: Cow<'a, [RoundReplayPlayer]>,
    #[serde(
        borrow,
        deserialize_with = "bounded_vec::<_, _, MAX_PROJECTILES_PER_SAMPLE>"
    )]
    projectiles: Vec<Projectile<'a>>,
    #[serde(
        default,
        skip_serializing_if = "weapon_fires_empty",
        deserialize_with = "read_weapon_fires"
    )]
    weapon_fires: Cow<'a, [ReplayWeaponFire]>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    bomb: Option<Cow<'a, ReplayBomb>>,
}

fn read_players<'a, 'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Cow<'a, [RoundReplayPlayer]>, D::Error> {
    bounded_vec::<_, _, MAX_PLAYERS_PER_SAMPLE>(de).map(Cow::Owned)
}

#[derive(Serialize)]
struct Encoded<'a> {
    smoke_fields: Vec<&'a [ReplaySmokeKeyframe]>,
    samples: Vec<Sample<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decoded<'a> {
    smoke_fields: FieldTable,
    #[serde(borrow)]
    samples: BoundedList<Sample<'a>, REPLAY_MAX_FRAMES>,
}

pub(crate) fn serialize<S: Serializer>(
    frames: &[RoundReplayFrame],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if frames.len() > REPLAY_MAX_FRAMES {
        return Err(ser::Error::custom("too many replay frames"));
    }
    let mut budget = Budget::default();
    let mut fields = Dictionary::new();
    let mut samples = Vec::with_capacity(frames.len());
    for frame in frames {
        budget
            .sample(frame.players.len(), frame.projectiles.len())
            .map_err(ser::Error::custom)?;
        budget
            .fires(&frame.weapon_fires)
            .map_err(ser::Error::custom)?;
        samples.push(Sample {
            tick: frame.tick,
            players: Cow::Borrowed(&frame.players),
            projectiles: encode_projectiles(&frame.projectiles, &mut fields, &mut budget)
                .map_err(ser::Error::custom)?,
            weapon_fires: Cow::Borrowed(&frame.weapon_fires),
            bomb: frame.bomb.as_ref().map(Cow::Borrowed),
        });
    }
    Encoded {
        smoke_fields: fields.entries,
        samples,
    }
    .serialize(serializer)
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<RoundReplayFrame>, D::Error> {
    let Decoded {
        smoke_fields,
        samples,
    } = Decoded::deserialize(deserializer)?;
    let mut budget = Budget::default();
    let fields = restore_fields(smoke_fields.0, &mut budget).map_err(de::Error::custom)?;
    samples
        .0
        .into_iter()
        .map(|sample| {
            budget
                .sample(sample.players.len(), sample.projectiles.len())
                .map_err(de::Error::custom)?;
            budget
                .fires(&sample.weapon_fires)
                .map_err(de::Error::custom)?;
            Ok(RoundReplayFrame {
                tick: sample.tick,
                players: sample.players.into_owned(),
                projectiles: restore_projectiles(sample.projectiles, &fields)
                    .map_err(de::Error::custom)?,
                weapon_fires: sample.weapon_fires.into_owned(),
                bomb: sample.bomb.map(Cow::into_owned),
            })
        })
        .collect()
}
