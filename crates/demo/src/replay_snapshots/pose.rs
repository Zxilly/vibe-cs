//! Read locomotion, aim and weapon layers of the server's `AnimGraph2` pose recipe.
//! The task and asset numbers belong to this demo's string tables. Never infer
//! them from the order of clips in the current game installation.

use std::collections::{HashMap, HashSet};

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
    let mut alternate_draws = HashSet::new();
    for player in &mut *players {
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
            .map(|(mut pose, draw_alt)| {
                if draw_alt
                    && player.weapon_item == Some(515)
                    && let Some(deploy) = player.motion.weapon_switch_tick
                {
                    alternate_draws.insert((player.steam_id, deploy));
                }
                pose.body_yaw = player.body_yaw;
                pose.velocity = sample
                    .velocity
                    .filter(|v| v.iter().all(|axis| (-2048.0..=2047.9375).contains(axis)));
                pose
            });
    }
    // A model-space draw sample can arrive several packets into a
    // transition. Its take belongs to the whole deployment, even on a seek.
    for player in players {
        if player.weapon_item == Some(515)
            && let Some(deploy) = player.motion.weapon_switch_tick
        {
            player.motion.weapon_draw_alt = alternate_draws.contains(&(player.steam_id, deploy));
        }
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
    actions: Vec<Option<&'a str>>,
    impulses: Vec<Option<&'a str>>,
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
        let mut actions = Vec::with_capacity(count as usize);
        let mut impulses = Vec::with_capacity(count as usize);
        for item in names.strip_suffix(&[0])?.split(|b| *b == 0) {
            if clips.len() == count as usize {
                return None;
            }
            let path = std::str::from_utf8(item).ok()?;
            actions.push(weapon_action_clip(path));
            impulses.push(
                path.strip_prefix("animation/anims/world/shared/")
                    .and_then(|name| name.strip_suffix(".vnmclip"))
                    .filter(|name| {
                        (name.starts_with("jump_additive_") || name.starts_with("flinch_"))
                            && valid_clip_name(name)
                    }),
            );
            if let Some(shot) = shot_clip(path) {
                shots.insert(clips.len(), shot);
            }
            clips.push(base_clip(path));
        }
        (clips.len() == count as usize).then_some(Self {
            clips,
            shots,
            actions,
            impulses,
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
    ) -> Option<(ReplayPose, bool)> {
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
        let mut upper_body = Vec::new();
        let mut jump = Vec::new();
        let mut flinch = Vec::new();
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
                    if let Some(pose) =
                        Self::resolve(&nodes, src, u16::MAX, &self.clips, Some(cache))
                    {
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
                        if task == "CNmModelSpaceBlendTask" && amount > 0 {
                            // A switch can still sample the released weapon after the
                            // equipment handle changes. Follow the entire action input,
                            // including its transition weights, on the pawn pose clock.
                            upper_body = Self::resolve(
                                &nodes,
                                b,
                                u16::from(amount) * 257,
                                &self.actions,
                                None,
                            )
                            .unwrap_or_default();
                        }
                        // The graph blends takeoff/landing and damage reactions
                        // on the whole skeleton. Each input can itself blend
                        // two clips, including two hits on the same limb.
                        if task == "CNmAdditiveBlendTask"
                            && mask.is_none()
                            && amount > 0
                            && let Some(layer) = Self::resolve(
                                &nodes,
                                b,
                                u16::from(amount) * 257,
                                &self.impulses,
                                None,
                            )
                        {
                            if layer.iter().all(|s| s.clip.starts_with("jump_additive_")) {
                                jump = layer;
                            } else if layer.iter().all(|s| s.clip.starts_with("flinch_")) {
                                flinch = layer;
                            }
                        }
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
        let draw_alt = upper_body.iter().any(|s| {
            matches!(
                s.clip.as_str(),
                "draw2_butterfly" | "draw2_crouch_butterfly"
            )
        });
        let samples = Self::resolve(
            &nodes,
            base.unwrap_or(count - 1),
            u16::MAX,
            &self.clips,
            Some(cache),
        )?;
        Some((
            ReplayPose {
                samples,
                velocity: None,
                body_yaw: None,
                aim,
                upper_body,
                jump,
                flinch,
                // Trust an upper layer only when the following AimCS record
                // confirms the bit layout. A bad mask must not synthesize a shot.
                fire: aim.and(shot),
            },
            draw_alt,
        ))
    }

    fn resolve(
        nodes: &[Node],
        root: usize,
        root_weight: u16,
        clips: &[Option<&str>],
        cache: Option<&HashMap<u8, Vec<ReplayPoseSample>>>,
    ) -> Option<Vec<ReplayPoseSample>> {
        // Edges only point to earlier nodes. Propagating weights backwards
        // visits a shared subtree once, even on malformed branching graphs.
        let mut weights = [0u32; MAX_NODES];
        weights[root] = u32::from(root_weight);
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
                        clip: clips.get(clip)?.as_ref()?.to_string(),
                        phase,
                        weight: u16::try_from(weight).ok()?,
                    });
                }
                Node::Reuse(cache_index) => {
                    for sample in cache?.get(&cache_index)?.iter().rev() {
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
        match id {
            1 | 769 => {}
            // A second switch can start while the previous grip is still
            // blending. Each step appends another upper-body mask and blends
            // the preceding result with it. Three operations use 2-bit
            // references (0,1), five use 3-bit references (0,1) then (2,3).
            3 | 5 => {
                let width = id.ilog2() + 1;
                for left in (0..usize::from(id) - 1).step_by(2) {
                    if bits.read(8)? != 0
                        || bits.read(2)? != 1
                        || bits.read(width)? != left
                        || bits.read(width)? != left + 1
                    {
                        return None;
                    }
                    bits.read(8)?;
                }
            }
            _ => return None,
        }
        Some(id)
    };
    Some((weight, mask))
}

fn read_aim(bits: &mut Bits<'_>) -> Option<ReplayAim> {
    let yaw = u16::try_from(bits.read(16)?).ok()?;
    let pitch = u16::try_from(bits.read(16)?).ok()?;
    // Require full aim. Partial overrides need their own blend weights.
    if bits.read(16)? != 0x00ff {
        return None;
    }
    Some(ReplayAim {
        yaw,
        pitch,
        crouch: u8::try_from(bits.read(8)?).ok()?,
        weapon_drop: u8::try_from(bits.read(8)?).ok()?,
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

fn weapon_action_clip(path: &str) -> Option<&str> {
    let path = path
        .strip_prefix("animation/anims/world/")?
        .strip_suffix(".vnmclip")?;
    let (kind, rest) = path.split_once('/')?;
    let (_, name) = rest.rsplit_once('/')?;
    (matches!(kind, "knife" | "grenade" | "rifle" | "pistol")
        && valid_clip_name(name)
        && !name.starts_with("shoot_"))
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
                33 => "planted_start_s_pistol",
                73 => "idle_pistol",
                113 => "walk_e_pistol",
                303 => "inair_w_pistol",
                752 => "inair_n_pistol",
                526 => "inair_crouch_w_pistol",
                663 => "walk_ne_pistol",
                281 => "planted_start_w_rifle",
                436 => "planted_slow_w2e_rifle",
                850 => "walk_e_rifle",
                406 => "run_e_rifle",
                22 => "run_ne_rifle",
                558 => "idle_knife",
                679 => "walk_w_knife",
                259 => "walk_nw_knife",
                _ => "",
            };
            if index == 228 {
                data.extend(b"animation/anims/world/knife/knife_butterfly/draw2_butterfly.vnmclip");
            } else if index == 129 {
                data.extend(b"animation/anims/world/shared/jump_additive_start_pistol.vnmclip");
            } else if index == 931 {
                data.extend(
                    b"animation/anims/world/shared/jump_additive_crouch_start_pistol.vnmclip",
                );
            } else if index == 273 {
                data.extend(b"animation/anims/world/shared/flinch_arm_right_pistol.vnmclip");
            } else if index == 182 {
                data.extend(b"animation/anims/world/grenade/_default_grenade/throw_underhand_grenade.vnmclip");
            } else if index == 678 {
                data.extend(b"animation/anims/world/knife/knife_karambit/draw_karambit.vnmclip");
            } else if index == 748 {
                data.extend(b"animation/anims/world/rifle/rifle_mp7/draw_mp7.vnmclip");
            } else if index == 754 {
                data.extend(b"animation/anims/world/rifle/rifle_ak/shoot_ak.vnmclip");
            } else if index == 905 {
                data.extend(b"animation/anims/world/pistol/pistol_glock/shoot_glock.vnmclip");
            } else if !name.is_empty() {
                let family = if name.ends_with("_pistol") {
                    "pistol"
                } else if name.ends_with("_knife") {
                    "knife"
                } else {
                    "rifle"
                };
                data.extend(
                    format!("animation/anims/world/{family}/_default_{family}/{name}.vnmclip")
                        .as_bytes(),
                );
            }
            data.push(0);
        }
        let mut tasks = vec![String::new(); 16];
        tasks[0] = "CNmCachedPoseWriteTask".into();
        tasks[1] = "CNmSampleTask".into();
        tasks[7] = "CNmBlendTask".into();
        tasks[8] = "CNmAdditiveBlendTask".into();
        tasks[10] = "CNmModelSpaceBlendTask".into();
        tasks[14] = "CNmAimCSTask".into();
        (data, tasks)
    }

    #[test]
    fn airborne_crouch_preserves_the_aim_override_and_shot_phase() {
        let (data, tasks) = tables();
        let assets = Assets::read(&data, &tasks).unwrap();
        // Mirage tick 9026. The hull is crouched, but the in-air animation
        // is still blending at 100/255. The last task owns the grip height.
        let layout = [
            0x95, 0x43, 0x38, 0x20, 0x84, 0x23, 0x46, 0x08, 0xa7, 0x98, 0x70, 0x0e, 0x3a, 0x24,
            0x85, 0x70, 0x16, 0x43, 0xaa, 0x85, 0x70, 0x1e, 0x44, 0x2e, 0x06, 0x24, 0x67, 0x40,
            0xb4, 0x3a, 0x5b, 0x2e,
        ];
        let mut state = [
            0xad, 0x8a, 0x02, 0x00, 0x2f, 0x01, 0x00, 0xc0, 0x0b, 0x00, 0xa0, 0xc3, 0x41, 0x00,
            0x00, 0x32, 0x2f, 0x01, 0xcf, 0xc2, 0x0b, 0x3c, 0xab, 0xc3, 0x41, 0xe0, 0x59, 0x32,
            0xe0, 0xbc, 0x00, 0x00, 0xc0, 0x14, 0x00, 0x80, 0xcc, 0xff, 0x00, 0x08, 0x64, 0x55,
            0x63, 0xf4, 0x55, 0x0d, 0x32, 0xff, 0x12, 0x07, 0x50, 0xf8, 0x1f, 0x00, 0x11, 0xfd,
            0x7f, 0xfe, 0x03, 0x00, 0xcc, 0x48, 0xfd, 0x07, 0xf8, 0xc7, 0x11,
        ];
        let decode = |bytes: &[u8]| {
            assets
                .decode(&layout, bytes, &mut HashMap::new())
                .unwrap()
                .0
        };
        let pose = decode(&state);
        assert_eq!(
            pose.aim,
            Some(ReplayAim {
                yaw: 32768,
                pitch: 43289,
                weapon_drop: 56,
                crouch: 255,
            })
        );
        let fire = pose.fire.unwrap();
        assert_eq!((fire.clip.as_str(), fire.phase), ("shoot_glock", 2560));
        let samples = |layer: Vec<ReplayPoseSample>| {
            layer
                .into_iter()
                .map(|s| (s.clip, s.phase, s.weight))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            samples(pose.jump),
            [
                ("jump_additive_start_pistol".into(), 6827, 155 * 257),
                ("jump_additive_crouch_start_pistol".into(), 6827, 100 * 257),
            ]
        );
        assert_eq!(
            samples(pose.flinch),
            [("flinch_arm_right_pistol".into(), 40959, u16::MAX)]
        );
        state[64] ^= 0x08;
        assert_eq!(decode(&state).aim.unwrap().crouch, 254);
        state[62] ^= 0x08;
        let partial = decode(&state);
        assert!(partial.aim.is_none() && partial.fire.is_none());
    }

    #[test]
    fn model_space_switch_uses_both_action_phases_and_its_own_mask_weight() {
        let (data, tasks) = tables();
        let assets = Assets::read(&data, &tasks).unwrap();
        // The grip transitions at 60/255 while the upper body transitions at
        // 120/255. Both use mask recipe 3. AimCS is overriding the full aim.
        let layout = [
            0xf4, 0x21, 0x1c, 0x88, 0x70, 0x64, 0x42, 0x38, 0x65, 0x88, 0x2e, 0x84, 0x93, 0xaa,
            0x70, 0x1d, 0x97, 0x06,
        ];
        let states = [
            0x32, 0x8a, 0x02, 0x00, 0x2e, 0xc2, 0xcd, 0x9f, 0x0a, 0x37, 0xbf, 0x6a, 0x20, 0xb8,
            0x79, 0x52, 0x98, 0x00, 0x00, 0x7c, 0x02, 0x00, 0xc0, 0xe3, 0xff, 0x00, 0x00, 0x44,
            0x3c, 0xb6, 0x60, 0x27, 0x99, 0x0a, 0xc0, 0x80, 0xe7, 0xff, 0x00, 0x00, 0x44, 0x78,
            0x00, 0x80, 0x4f, 0xa5, 0x00, 0x07, 0x00, 0x91,
        ];
        let decode = |bytes: &[u8]| {
            assets
                .decode(&layout, bytes, &mut HashMap::new())
                .unwrap()
                .0
        };
        let pose = decode(&states);
        assert!(pose.aim.is_none());
        assert!(pose.valid());
        assert_eq!(pose.samples.len(), 3);
        assert_eq!(
            pose.upper_body,
            [
                ReplayPoseSample {
                    clip: "throw_underhand_grenade".into(),
                    phase: 18_904,
                    weight: 135 * 257,
                },
                ReplayPoseSample {
                    clip: "draw_karambit".into(),
                    phase: 3072,
                    weight: 120 * 257,
                },
            ]
        );
        let truncated = decode(&states[..40]);
        assert_eq!(truncated.samples, pose.samples);
        assert_eq!(truncated.upper_body, []);
    }

    #[test]
    fn nested_grip_transition_keeps_the_overlapping_weapon_draws_aligned() {
        let (data, tasks) = tables();
        let assets = Assets::read(&data, &tasks).unwrap();
        // Grenade -> karambit -> MP7. The two grip masks have weights
        // 219/255 and 40/255. The MP7 draw already contributes 80/255.
        let layout = [
            0x35, 0x43, 0x38, 0x20, 0x84, 0x23, 0x46, 0x08, 0xa7, 0x98, 0x70, 0x0e, 0x42, 0x24,
            0x85, 0x10, 0x0e, 0x6b, 0x67, 0x39, 0xa5, 0x9e, 0x83, 0x25, 0x02,
        ];
        let states = [
            0x3a, 0x8a, 0x02, 0x00, 0xa7, 0xc2, 0x4d, 0x0c, 0x04, 0x37, 0x01, 0xc9, 0x45, 0xb8,
            0x89, 0x48, 0x98, 0x00, 0x00, 0x7c, 0x02, 0x00, 0xb0, 0xcd, 0x34, 0x00, 0x00, 0x14,
            0xff, 0x0b, 0x00, 0x20, 0x64, 0x1b, 0x20, 0x0d, 0xc5, 0x54, 0x00, 0x16, 0x76, 0x01,
            0x10, 0xd8, 0x05, 0x40, 0x80, 0x02, 0xe5, 0xff, 0x00, 0x00, 0x44, 0x50, 0x5c, 0x7f,
            0x48, 0x78, 0x00, 0x5e, 0x00, 0x84,
        ];
        let decode = |bytes: &[u8]| {
            assets
                .decode(&layout, bytes, &mut HashMap::new())
                .unwrap()
                .0
        };
        let pose = decode(&states);
        assert!(pose.valid());
        let [knife, first, second] = pose.upper_body.as_slice() else {
            panic!("expected the outgoing and both incoming draw samples");
        };
        assert_eq!(knife.clip, "draw_karambit");
        assert_eq!(knife.phase, 11_264);
        assert_eq!(knife.weight, 175 * 257);
        for draw in [first, second] {
            assert_eq!(draw.clip, "draw_mp7");
            assert_eq!(draw.phase, 2048);
        }
        assert_eq!(first.weight + second.weight, 80 * 257);
        let mut invalid = states;
        invalid[35] ^= 0x01;
        let base = decode(&invalid);
        assert_eq!(base.samples, pose.samples);
        assert_eq!(base.upper_body, []);
    }

    #[test]
    fn butterfly_take_comes_from_the_weighted_model_space_layer() {
        let (data, tasks) = tables();
        let assets = Assets::read(&data, &tasks).unwrap();
        // A live pistol-to-knife transition. The graph still uses pistol
        // locomotion while draw2 is sampled at phase 3072, weight 120/255.
        let layout = [
            0x45, 0x43, 0x38, 0x20, 0x00, 0x11, 0xc2, 0x21, 0x25, 0x1c, 0x73, 0xce, 0x40, 0x21,
            0x1c, 0xb5, 0x50, 0x62, 0x41, 0x35, 0x17, 0xd0, 0x83, 0x2e, 0x16, 0x09,
        ];
        let states = [
            0x29, 0x43, 0x04, 0x00, 0x49, 0x00, 0x00, 0x84, 0x10, 0x38, 0x34, 0x8b, 0xbf, 0x34,
            0x71, 0x3b, 0x89, 0xc4, 0x6d, 0x72, 0x71, 0x24, 0x6e, 0x8b, 0x93, 0x94, 0x14, 0x00,
            0x00, 0x0f, 0x00, 0x00, 0x3c, 0xfe, 0x0f, 0x00, 0x40, 0xc4, 0x43, 0x0e, 0x00, 0x03,
            0xde, 0x01, 0x00, 0x88, 0xf0, 0xe0, 0xda, 0xf6, 0x19, 0x1e, 0x00, 0x13, 0x7f, 0xbe,
            0x75, 0x00, 0x07, 0x00, 0x85, 0x01, 0x00, 0x32, 0xf8, 0x07, 0x00, 0xd8, 0xc1, 0xf7,
            0xff, 0x0f, 0x40, 0x2a, 0x10, 0x00, 0x02, 0xec, 0xfd, 0x03, 0x08, 0x48, 0x0f, 0x04,
            0xfe, 0x01, 0x42, 0x0f, 0x07, 0x02, 0x1d, 0xb1, 0x76, 0x27, 0xd1, 0xb7,
        ];
        let decode = |bytes: &[u8]| assets.decode(&layout, bytes, &mut HashMap::new()).unwrap();
        let (pose, alternate) = decode(&states);
        assert!(alternate);
        assert!(pose.fire.is_none());
        assert!(pose.samples.iter().all(|s| s.clip.ends_with("_pistol")));
        let mut unsupported = states;
        unsupported[35] ^= 0x80; // Unknown mask recipe before the draw.
        let (base, alternate) = decode(&unsupported);
        assert!(!alternate);
        assert_eq!(pose.samples, base.samples);
        let mut ordinary = states;
        ordinary[38] = 0x63;
        ordinary[39] = 0x09; // Clip 150 instead of 228.
        assert!(!decode(&ordinary).1);
        let mut zero_weight = states;
        zero_weight[41] &= 0x3f;
        zero_weight[42] &= 0xc0;
        assert!(!decode(&zero_weight).1);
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
        let (result, _) = assets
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
        let (result, _) = assets
            .decode(&layout, &states, &mut HashMap::new())
            .unwrap();
        assert_eq!(
            result.aim,
            Some(ReplayAim {
                yaw: 32768,
                pitch: 32399,
                weapon_drop: 197,
                crouch: 0,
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
        let (truncated, _) = assets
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
