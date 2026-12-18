//! Read the base of the server's `AnimGraph2` pose recipe while importing the demo.
//! The task and asset numbers belong to this demo's string tables. Never infer
//! them from the order of clips in the current game installation.

use std::collections::HashMap;

use demoparser::parse_demo::AnimGraphData;
use vibe_cs_domain::{REPLAY_MAX_POSE_SAMPLES, ReplayAim, ReplayPose, ReplayPoseSample};

use super::PlayerSnapshot;

pub(super) fn attach(mut graph: AnimGraphData, players: &mut [PlayerSnapshot]) {
    let Some(assets) = Assets::read(&graph.worldmodel, &graph.task_types) else {
        return;
    };
    graph.samples.sort_unstable_by_key(|s| (s.tick, s.steamid));
    let mut samples = graph.samples.into_iter().peekable();
    let mut caches = HashMap::<u64, PoseCache>::new();
    for player in players {
        if player.life_state != 0 || player.health == 0 {
            caches.remove(&player.steam_id);
            continue;
        }
        let Ok(tick) = i32::try_from(player.tick) else {
            continue;
        };
        let key = (tick, player.steam_id);
        while samples.next_if(|s| (s.tick, s.steamid) < key).is_some() {}
        let Some(sample) = samples.next_if(|s| (s.tick, s.steamid) == key) else {
            continue;
        };
        let cache = caches.entry(player.steam_id).or_default();
        if cache.pawn != player.motion.pawn_entity {
            cache.slots.clear();
            cache.pawn = player.motion.pawn_entity;
        }
        player.pose = assets
            .decode(&sample.topology, &sample.dynamic, &mut cache.slots)
            .map(|mut pose| {
                pose.velocity = sample
                    .velocity
                    .filter(|v| v.iter().all(|axis| (-2048.0..=2047.9375).contains(axis)));
                pose
            });
    }
}

#[derive(Default)]
struct PoseCache {
    pawn: Option<u32>,
    slots: HashMap<u8, Vec<ReplayPoseSample>>,
}

struct Assets<'a> {
    clips: Vec<Option<&'a str>>,
    shots: HashMap<usize, &'a str>,
    tasks: &'a [String],
    clip_bits: u32,
    task_bits: u32,
}

struct Bits<'a> {
    data: &'a [u8],
    cursor: usize,
}

impl Bits<'_> {
    /// The two streams are little-endian, least significant bit first.
    fn read(&mut self, width: u32) -> Option<usize> {
        let end = self.cursor.checked_add(width as usize)?;
        let bytes = self.data.get(self.cursor / 8..end.div_ceil(8))?;
        let mut buf = [0; 4];
        buf[..bytes.len()].copy_from_slice(bytes);
        let word = u32::from_le_bytes(buf) >> (self.cursor % 8);
        self.cursor = end;
        Some((word & ((1 << width) - 1)) as usize)
    }
}

#[derive(Clone, Copy)]
enum Node {
    Sample { clip: usize, phase: u16 },
    Blend { a: usize, b: usize, amount: u8 },
    Reuse(u8),
    Source(usize),
}

// Entity data is untrusted. Bound both the recipe and its resolved blend tree.
const MAX_NODES: usize = 64;

impl<'a> Assets<'a> {
    fn read(bytes: &'a [u8], tasks: &'a [String]) -> Option<Self> {
        let (header, names) = bytes.split_at_checked(8)?;
        let version = u32::from_le_bytes(header[..4].try_into().ok()?);
        let count = u32::from_le_bytes(header[4..].try_into().ok()?);
        if version != 1 || !(1..=65535).contains(&count) || !(1..=255).contains(&tasks.len()) {
            return None;
        }
        let mut clips = Vec::with_capacity(count as usize);
        let mut shots = HashMap::new();
        for item in names.strip_suffix(&[0])?.split(|b| *b == 0) {
            if clips.len() == count as usize {
                return None;
            }
            let path = std::str::from_utf8(item).ok()?;
            if let Some(shot) = shot_clip(path) {
                shots.insert(clips.len(), shot);
            }
            clips.push(base_clip(path));
        }
        (clips.len() == count as usize).then_some(Self {
            clips,
            shots,
            tasks,
            clip_bits: count.ilog2() + 1,
            task_bits: tasks.len().ilog2() + 1,
        })
    }

    fn decode(
        &self,
        topology: &[u8],
        dynamic: &[u8],
        cache: &mut HashMap<u8, Vec<ReplayPoseSample>>,
    ) -> Option<ReplayPose> {
        let mut layout = Bits {
            data: topology,
            cursor: 0,
        };
        // The dynamic payload starts with the server tick, independent of the
        // demo tick used to index this sample.
        let mut values = Bits {
            data: dynamic,
            cursor: 32,
        };
        let width = u32::try_from(layout.read(4)?).ok()?;
        let count = layout.read(width)?;
        if !(1..=MAX_NODES).contains(&count) {
            return None;
        }
        let mut nodes = [Node::Source(0); MAX_NODES];
        let mut base = None;
        let mut shot = None;
        let mut aim = None;
        for i in 0..count {
            let task = self.tasks.get(layout.read(self.task_bits)?)?.as_str();
            let mut input = || layout.read(width).filter(|idx| *idx < i);
            let node = match task {
                "CNmSampleTask" => Node::Sample {
                    clip: values.read(self.clip_bits)?,
                    phase: u16::try_from(values.read(16)?).ok()?,
                },
                "CNmCachedPoseWriteTask" => {
                    let src = input()?;
                    let cache_index = u8::try_from(values.read(6)?).ok()?;
                    cache.remove(&cache_index);
                    if let Some(pose) = self.resolve(&nodes, src, cache) {
                        cache.insert(cache_index, pose);
                    }
                    Node::Source(src)
                }
                "CNmCachedPoseReadTask" => Node::Reuse(u8::try_from(values.read(6)?).ok()?),
                "CNmBlendTask" | "CNmAdditiveBlendTask" | "CNmModelSpaceBlendTask" => {
                    let a = input()?;
                    let b = input()?;
                    // An additive layer applies to the base, it is never a third
                    // branch of the locomotion blend. Preserve that base even if
                    // the optional layer has an unsupported mask.
                    if task != "CNmBlendTask" {
                        base.get_or_insert(a);
                    }
                    let Some((amount, mask)) = blend_params(&mut values) else {
                        base?;
                        break;
                    };
                    if task == "CNmBlendTask" && mask.is_none() {
                        Node::Blend { a, b, amount }
                    } else {
                        base.get_or_insert(a);
                        if task == "CNmAdditiveBlendTask"
                            && amount > 0
                            && let Node::Sample { clip, phase } = nodes[b]
                            && let Some(&name) = self.shots.get(&clip)
                        {
                            shot = Some(ReplayPoseSample {
                                clip: name.to_owned(),
                                phase,
                                weight: u16::from(amount) * 257,
                            });
                        }
                        Node::Source(a)
                    }
                }
                "CNmAimCSTask" => {
                    base.get_or_insert(input()?);
                    aim = read_aim(&mut values);
                    break;
                }
                "CNmOverlayBlendTask"
                | "CNmFootIKTask"
                | "CNmSnapWeaponTask"
                | "CNmChainLookatTask"
                | "CNmTwoBoneIKTask" => {
                    base.get_or_insert(input()?);
                    break;
                }
                _ if base.is_some() => break,
                _ => return None,
            };
            nodes[i] = node;
        }
        Some(ReplayPose {
            samples: self.resolve(&nodes, base.unwrap_or(count - 1), cache)?,
            velocity: None,
            aim,
            // Trust an upper layer only when the following AimCS record
            // confirms the bit layout. A bad mask must not synthesize a shot.
            fire: aim.and(shot),
        })
    }

    fn resolve(
        &self,
        nodes: &[Node],
        root: usize,
        cache: &HashMap<u8, Vec<ReplayPoseSample>>,
    ) -> Option<Vec<ReplayPoseSample>> {
        // Edges only point to earlier nodes. Propagating weights backwards
        // visits a shared subtree once, even on malformed branching graphs.
        let mut weights = [0u32; MAX_NODES];
        weights[root] = u32::from(u16::MAX);
        let mut out = Vec::new();
        for i in (0..=root).rev() {
            let weight = weights[i];
            if weight == 0 {
                continue;
            }
            match nodes[i] {
                Node::Source(src) => weights[src] += weight,
                Node::Blend { a, b, amount } => {
                    let right = (weight * u32::from(amount) + 127) / 255;
                    weights[b] += right;
                    weights[a] += weight - right;
                }
                Node::Sample { clip, phase } => {
                    out.push(ReplayPoseSample {
                        clip: self.clips.get(clip)?.as_ref()?.to_string(),
                        phase,
                        weight: u16::try_from(weight).ok()?,
                    });
                }
                Node::Reuse(cache_index) => {
                    for sample in cache.get(&cache_index)?.iter().rev() {
                        let scale = u32::from(u16::MAX);
                        let w = (u32::from(sample.weight) * weight + scale / 2) / scale;
                        if w > 0 {
                            out.push(ReplayPoseSample {
                                weight: u16::try_from(w).ok()?,
                                ..sample.clone()
                            });
                        }
                    }
                }
            }
            if out.len() > REPLAY_MAX_POSE_SAMPLES {
                return None;
            }
        }
        out.reverse();
        (!out.is_empty()).then_some(out)
    }
}

fn blend_params(bits: &mut Bits<'_>) -> Option<(u8, Option<u16>)> {
    let weight = u8::try_from(bits.read(8)?).ok()?;
    let mask = if bits.read(1)? == 0 {
        None
    } else {
        let id = u16::try_from(bits.read(12)?).ok()?;
        // Other mask recipes can be variable length.
        if !matches!(id, 1 | 769) {
            return None;
        }
        Some(id)
    };
    Some((weight, mask))
}

fn read_aim(bits: &mut Bits<'_>) -> Option<ReplayAim> {
    let yaw = u16::try_from(bits.read(16)?).ok()?;
    let pitch = u16::try_from(bits.read(16)?).ok()?;
    // Full aim, with neither of the optional overrides blended in. Other
    // combinations have their own IK rules and must not lower both hands.
    if bits.read(24)? != 0xff {
        return None;
    }
    let weapon_drop = u8::try_from(bits.read(8)?).ok()?;
    Some(ReplayAim {
        yaw,
        pitch,
        weapon_drop,
    })
}

fn shot_clip(path: &str) -> Option<&str> {
    let path = path
        .strip_prefix("animation/anims/world/")?
        .strip_suffix(".vnmclip")?;
    let (kind, path) = path.split_once('/')?;
    let (_, name) = path.rsplit_once('/')?;
    (matches!(kind, "rifle" | "pistol") && name.starts_with("shoot_") && valid_clip_name(name))
        .then_some(name)
}

fn valid_clip_name(name: &str) -> bool {
    name.len() <= 96
        && name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
}

fn base_clip(path: &str) -> Option<&str> {
    let path = path
        .strip_prefix("animation/anims/world/")?
        .strip_suffix(".vnmclip")?;
    let (folder, name) = path.rsplit_once('/')?;
    if !matches!(
        folder,
        "knife/_default_knife" | "pistol/_default_pistol" | "rifle/_default_rifle"
    ) {
        return None;
    }
    let (family, _) = name.split_once('_')?;
    (matches!(
        family,
        "idle" | "crouch" | "walk" | "run" | "planted" | "turn" | "ladder" | "jump" | "inair"
    ) && valid_clip_name(name))
    .then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A 16-task type table means 5-bit task IDs. There are 975 entries in
    // this recording's AnimAssetData, so its asset references use 10 bits.
    fn tables() -> (Vec<u8>, Vec<String>) {
        let mut data = 1u32.to_le_bytes().to_vec();
        data.extend(975u32.to_le_bytes());
        for index in 0..975 {
            let name = match index {
                281 => "planted_start_w_rifle",
                436 => "planted_slow_w2e_rifle",
                850 => "walk_e_rifle",
                406 => "run_e_rifle",
                22 => "run_ne_rifle",
                _ => "",
            };
            if index == 754 {
                data.extend(b"animation/anims/world/rifle/rifle_ak/shoot_ak.vnmclip");
            } else if !name.is_empty() {
                data.extend(
                    format!("animation/anims/world/rifle/_default_rifle/{name}.vnmclip").as_bytes(),
                );
            }
            data.push(0);
        }
        let mut tasks = vec![String::new(); 16];
        tasks[1] = "CNmSampleTask".into();
        tasks[7] = "CNmBlendTask".into();
        tasks[8] = "CNmAdditiveBlendTask".into();
        tasks[14] = "CNmAimCSTask".into();
        (data, tasks)
    }

    #[test]
    fn planted_direction_change_stops_at_the_weapon_layer() {
        let (data, tasks) = tables();
        let assets = Assets::read(&data, &tasks).unwrap();
        let layout = [0xf3, 0x10, 0x0e, 0x12, 0x90, 0xe6, 0x58, 0x0a];
        let states = [
            0x78, 0xea, 0x01, 0x00, 0x19, 0x05, 0x4a, 0xd1, 0x06, 0x78, 0x80, 0xe2, 0x39, 0x00,
            0x80, 0xff,
        ];
        let result = assets
            .decode(&layout, &states, &mut HashMap::new())
            .unwrap();
        assert_eq!(
            result.samples,
            [
                ReplayPoseSample {
                    clip: "planted_start_w_rifle".into(),
                    phase: 21121,
                    weight: 55255
                },
                ReplayPoseSample {
                    clip: "planted_slow_w2e_rifle".into(),
                    phase: 1920,
                    weight: 10280
                },
            ]
        );
        for cut in 0..12 {
            assert!(
                assets
                    .decode(&layout, &states[..cut], &mut HashMap::new())
                    .is_none()
            );
        }
        assert!(
            assets
                .decode(&layout[..2], &states, &mut HashMap::new())
                .is_none()
        );
    }

    #[test]
    fn nested_locomotion_keeps_synchronized_run_phase_and_total_weight() {
        let (data, tasks) = tables();
        let assets = Assets::read(&data, &tasks).unwrap();
        let layout = [
            0xb4, 0x21, 0x1c, 0x88, 0x70, 0x64, 0x02, 0xa2, 0x0a, 0xc8, 0xce, 0x61, 0x49,
        ];
        let states = [
            0xc8, 0xea, 0x01, 0x00, 0x52, 0xfb, 0xb6, 0x59, 0xe6, 0xdb, 0xd6, 0xc9, 0x02, 0xdf,
            0x36, 0x5f, 0xcf, 0x01, 0x00, 0xfc, 0x0f, 0x00, 0x79, 0x33, 0x6d, 0xff, 0x07, 0x00,
            0x00, 0xe0, 0xa3, 0xdf, 0x3f, 0x00, 0x40, 0xf1,
        ];
        let result = assets
            .decode(&layout, &states, &mut HashMap::new())
            .unwrap();
        assert_eq!(
            result.aim,
            Some(ReplayAim {
                yaw: 32768,
                pitch: 32399,
                weapon_drop: 197
            })
        );
        assert_eq!(
            result.fire,
            Some(ReplayPoseSample {
                clip: "shoot_ak".into(),
                phase: 46745,
                weight: 65535
            })
        );
        let truncated = assets
            .decode(&layout, &states[..21], &mut HashMap::new())
            .unwrap();
        assert!(truncated.fire.is_none() && truncated.aim.is_none());
        assert_eq!(truncated.samples, result.samples);
        let result = result.samples;
        assert_eq!(result.len(), 3);
        assert!(result.iter().all(|s| s.phase == 28094));
        assert_eq!(result[2].clip, "run_ne_rifle");
        assert_eq!(result[2].weight, 190 * 257);
        assert_eq!(
            result.iter().map(|s| u32::from(s.weight)).sum::<u32>(),
            65535
        );
    }
}
