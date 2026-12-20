use std::{collections::HashSet, sync::Arc};

use super::{
    ReplayLookCosmetics, ReplayRosterEntry, ReplayStoreError, Result,
    motion::Motion,
    pose::{CompactPose, CompactPoseSample, PoseStringFlags, read_pose},
    wire::{
        CacheMetadata, Fidelity, MAX_EFFECT_RECORDS, MAX_FRAMES, MAX_LOOKS, MAX_PLAYER_RECORDS,
        MAX_PLAYERS, MAX_STRINGS, Reader, require,
    },
};
use crate::RenderFireCell;

#[derive(Debug)]
pub(super) struct ReplayFrames {
    pub(super) fidelity: Fidelity,
    pub(super) server_tick_offset: Option<f64>,
    pub(super) strings: Vec<String>,
    pub(super) roster: Vec<ReplayRosterEntry>,
    pub(super) looks: Vec<ReplayLookCosmetics>,
    pub(super) frames: Vec<Frame>,
    pub(super) pose_samples: Vec<CompactPoseSample>,
    pub(super) cosmetic_hints: Vec<(u8, u16)>,
}

#[derive(Debug)]
pub(super) struct Frame {
    pub(super) tick: u32,
    pub(super) players: Vec<Player>,
    pub(super) projectiles: Vec<Projectile>,
    pub(super) bomb: Option<Bomb>,
}

impl Frame {
    pub(super) fn player(&self, actor: u8) -> Option<&Player> {
        self.players.iter().find(|player| player.actor == actor)
    }
}

#[derive(Debug)]
pub(super) struct Player {
    pub(super) position: [f32; 3],
    pub(super) yaw: f32,
    pub(super) pitch: f32,
    pub(super) actor: u8,
    pub(super) health: u8,
    pub(super) alive: bool,
    pub(super) weapon: u16,
    pub(super) look: u16,
    pub(super) duck: f32,
    pub(super) secondary_fire: bool,
    pub(super) motion: Motion,
    /// Recorded server animation inputs; `None` when the record carries none.
    pub(super) pose: Option<CompactPose>,
    pub(super) view: Option<Box<super::view::View>>,
}

#[derive(Debug)]
pub(super) struct Projectile {
    pub(super) position: [f32; 3],
    pub(super) angles: Option<[f32; 3]>,
    pub(super) id: u16,
    pub(super) kind: u16,
    pub(super) owner: Option<u16>,
    pub(super) active: bool,
    pub(super) flying: bool,
    pub(super) radius: Option<f32>,
    pub(super) start: u32,
    pub(super) end: u32,
    pub(super) flames: Arc<[RenderFireCell]>,
    pub(super) smoke: Option<Arc<[SmokeKeyframe]>>,
    pub(super) smoke_color: Option<[u8; 3]>,
}

#[derive(Debug)]
pub(super) struct SmokeKeyframe {
    pub(super) tick: u32,
    pub(super) server_tick: u32,
    pub(super) cells: Box<[u8]>,
}

#[derive(Debug)]
pub(super) struct Bomb {
    pub(super) position: [f32; 3],
    pub(super) state: u16,
    pub(super) carrier: Option<u16>,
}

pub(super) fn string(table: &[String], index: u16) -> Result<&str> {
    table
        .get(usize::from(index))
        .map(String::as_str)
        .ok_or(ReplayStoreError::Invalid("string index"))
}

pub(super) fn optional_string_index(table: &[String], index: u16) -> Result<Option<u16>> {
    if index == u16::MAX {
        Ok(None)
    } else {
        string(table, index)?;
        Ok(Some(index))
    }
}

impl ReplayFrames {
    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self> {
        reader.json::<CacheMetadata>()?.validate()?;
        let fidelity = reader.json::<Fidelity>()?;
        fidelity.validate()?;
        let strings = read_strings(reader)?;
        let roster = read_roster(reader, &strings)?;
        let look_count = usize::from(reader.u16()?);
        require(look_count <= MAX_LOOKS, "look palette size")?;
        let looks = (0..look_count)
            .map(|_| ReplayLookCosmetics::read(reader))
            .collect::<Result<Vec<_>>>()?;

        let count = reader.count(MAX_FRAMES, "frame count")?;
        require(count == fidelity.frame_count, "frame count metadata")?;
        let pose_string_flags = PoseStringFlags::build(&strings);
        let dense_hints_len = roster.len().saturating_mul(look_count);
        let use_dense_hints = dense_hints_len <= 131_072;
        let mut input = FrameReader {
            tick_rate: fidelity.tick_rate,
            strings: &strings,
            pose_string_flags: &pose_string_flags,
            pose_samples: Vec::with_capacity(count.saturating_mul(16).min(1_048_576)),
            look_count,
            projectile_state: (0..strings.len())
                .map(|_| ProjectileHistory::default())
                .collect(),
            positions: vec![[0; 3]; roster.len()],
            bomb_position: [0; 3],
            players_read: 0,
            effects_read: 0,
            dense_hints: if use_dense_hints {
                vec![false; dense_hints_len]
            } else {
                Vec::new()
            },
            sparse_hints: HashSet::new(),
        };

        let mut frames = Vec::with_capacity(count);
        for index in 0..count {
            let mut frame = input.read(reader, index)?;
            require(
                frames
                    .last()
                    .is_none_or(|previous: &Frame| previous.tick < frame.tick)
                    && (index != 0 || frame.tick == fidelity.start_tick)
                    && (index + 1 != count || frame.tick == fidelity.end_tick),
                "frame tick order or bounds",
            )?;
            if let Some(prev) = frames.last()
                && f64::from(frame.tick - prev.tick) <= 0.25 * fidelity.tick_rate
            {
                for player in &mut frame.players {
                    let item = looks[usize::from(player.look)].weapon_item_def;
                    if player.alive
                        && crate::animation_rig::is_grenade_weapon(item.map(|id| id as u16))
                        && let Some(prior) = prev.player(player.actor).filter(|p| p.alive)
                    {
                        player.motion.observe_pin(prior.motion, frame.tick);
                    }
                }
            }
            frames.push(frame);
        }
        let mut cosmetic_hints = if use_dense_hints {
            let mut out = Vec::new();
            for actor in 0..roster.len() {
                let row = actor * look_count;
                for look in 0..look_count {
                    if input.dense_hints[row + look] {
                        out.push((actor as u8, look as u16));
                    }
                }
            }
            out
        } else {
            let mut out: Vec<_> = input.sparse_hints.into_iter().collect();
            out.sort_unstable();
            out
        };
        if !use_dense_hints {
            cosmetic_hints.sort_unstable();
        }
        // ARPL stores paired Demo and net_Tick values in the smoke journal. Keep
        // the recording's origin independent of the currently visible effects.
        let server_tick_offset = frames
            .iter()
            .flat_map(|frame| &frame.projectiles)
            .find_map(|projectile| projectile.smoke.as_ref()?.first())
            .map(|sample| f64::from(sample.server_tick) - f64::from(sample.tick));
        let pose_samples = input.pose_samples;
        Ok(Self {
            fidelity,
            server_tick_offset,
            strings,
            roster,
            looks,
            frames,
            pose_samples,
            cosmetic_hints,
        })
    }

    pub(super) fn text(&self, index: u16) -> &str {
        &self.strings[usize::from(index)]
    }

    pub(super) fn player_id(&self, actor: u8) -> &str {
        &self.roster[usize::from(actor)].id
    }

    pub(super) fn look(&self, player: &Player) -> &ReplayLookCosmetics {
        &self.looks[usize::from(player.look)]
    }

    pub(super) fn frame_index(&self, tick: f64) -> usize {
        self.frames
            .partition_point(|frame| f64::from(frame.tick) <= tick)
            .saturating_sub(1)
    }
}

fn read_strings(reader: &mut Reader<'_>) -> Result<Vec<String>> {
    let count = usize::from(reader.u16()?);
    require(count <= MAX_STRINGS, "string table size")?;
    let mut strings = Vec::with_capacity(count);
    for _ in 0..count {
        strings.push(reader.text()?);
    }
    let mut unique = HashSet::with_capacity(count);
    for s in &strings {
        require(unique.insert(s.as_str()), "duplicate string")?;
    }
    Ok(strings)
}

fn read_roster(reader: &mut Reader<'_>, strings: &[String]) -> Result<Vec<ReplayRosterEntry>> {
    let count = usize::from(reader.u16()?);
    require(count <= MAX_PLAYERS, "roster size")?;
    let mut ids = HashSet::new();
    (0..count)
        .map(|_| {
            let id = string(strings, reader.u16()?)?;
            let name = string(strings, reader.u16()?)?;
            let team = if reader.flag()? { "B" } else { "A" };
            require(!id.is_empty() && ids.insert(id), "roster identity")?;
            Ok(ReplayRosterEntry {
                id: id.to_owned(),
                name: name.to_owned(),
                team,
            })
        })
        .collect()
}

#[derive(Default)]
struct ProjectileHistory {
    position: [i32; 3],
    stamp: usize,
    flames: Arc<[RenderFireCell]>,
    smoke: Option<Arc<[SmokeKeyframe]>>,
}

struct FrameReader<'a> {
    tick_rate: f64,
    strings: &'a [String],
    pose_string_flags: &'a PoseStringFlags,
    pose_samples: Vec<CompactPoseSample>,
    look_count: usize,
    projectile_state: Vec<ProjectileHistory>,
    positions: Vec<[i32; 3]>,
    bomb_position: [i32; 3],
    players_read: usize,
    effects_read: usize,
    dense_hints: Vec<bool>,
    sparse_hints: HashSet<(u8, u16)>,
}

impl FrameReader<'_> {
    fn read(&mut self, reader: &mut Reader<'_>, index: usize) -> Result<Frame> {
        let tick = reader.u32()?;
        let count = usize::from(reader.u8()?);
        self.players_read += count;
        require(
            count <= self.positions.len() && self.players_read <= MAX_PLAYER_RECORDS,
            "player count",
        )?;
        let mut seen = 0u64;
        let mut players = Vec::with_capacity(count);
        for _ in 0..count {
            let actor = reader.u8()?;
            require(usize::from(actor) < self.positions.len(), "player index")?;
            let flag = 1u64 << actor;
            require(seen & flag == 0, "duplicate player in frame")?;
            seen |= flag;
            let position = reader.position(&mut self.positions[usize::from(actor)])?;
            let yaw = reader.angle()?;
            let pitch = reader.angle()?;
            require(yaw.abs() <= 180.0 && pitch.abs() <= 180.0, "player angle")?;
            let health = reader.u8()?;
            let _armor = reader.u8()?;
            let alive = reader.flag()?;
            let weapon = reader.u16()?;
            string(self.strings, weapon)?;
            let input = reader.u16()?;
            require(input == u16::MAX || input <= 1023, "input flags")?;
            let look = reader.u16()?;
            require(usize::from(look) < self.look_count, "look index")?;
            let duck = f32::from(reader.u8()?) / 255.0;
            let motion = Motion::read(reader, tick)?;
            let pose = read_pose(reader, self.pose_string_flags, &mut self.pose_samples)?;
            let view = super::view::read_view(reader, self.positions[usize::from(actor)])?;
            players.push(Player {
                position,
                yaw,
                pitch,
                actor,
                health,
                alive,
                weapon,
                look,
                duck,
                motion,
                pose,
                view,
                secondary_fire: input != u16::MAX && input & 512 != 0,
            });
            if self.dense_hints.is_empty() {
                self.sparse_hints.insert((actor, look));
            } else {
                self.dense_hints[usize::from(actor) * self.look_count + usize::from(look)] = true;
            }
        }
        let count = usize::from(reader.u16()?);
        self.effects_read += count;
        require(
            count <= 512 && self.effects_read <= MAX_EFFECT_RECORDS,
            "projectile count",
        )?;
        let projectiles = (0..count)
            .map(|_| self.read_projectile(reader, index + 1, tick))
            .collect::<Result<_>>()?;
        let has_bomb = reader.flag()?;
        let bomb = reader.optional(has_bomb, |reader| {
            let position = reader.position(&mut self.bomb_position)?;
            let state = reader.u16()?;
            string(self.strings, state)?;
            let carrier = optional_string_index(self.strings, reader.u16()?)?;
            Ok(Bomb {
                position,
                state,
                carrier,
            })
        })?;
        Ok(Frame {
            tick,
            players,
            projectiles,
            bomb,
        })
    }

    fn read_projectile(
        &mut self,
        reader: &mut Reader<'_>,
        stamp: usize,
        tick: u32,
    ) -> Result<Projectile> {
        let id = reader.u16()?;
        let previous = self
            .projectile_state
            .get_mut(usize::from(id))
            .ok_or(ReplayStoreError::Invalid("projectile identity"))?;
        require(previous.stamp != stamp, "duplicate projectile in frame")?;
        previous.stamp = stamp;
        let kind = reader.u16()?;
        let kind_name = string(self.strings, kind)?;
        let owner = optional_string_index(self.strings, reader.u16()?)?;
        let flags = reader.u8()?;
        require(flags <= 31, "projectile flags")?;
        let flying = flags & 4 == 0;
        let is_smoke = kind_name == "smoke" && !flying;
        let smoke_color = reader.optional(flags & 8 != 0, |r| {
            require(is_smoke, "smoke color on non-smoke effect")?;
            r.bytes()
        })?;
        let position = reader.position(&mut previous.position)?;
        let angles = reader.optional(flags & 16 != 0, |r| {
            require(flying, "projectile angles on effect")?;
            let angles = [r.angle()?, r.angle()?, r.angle()?];
            require(
                angles.iter().all(|axis| axis.abs() <= 180.0),
                "projectile angles",
            )?;
            Ok(angles)
        })?;
        let raw_radius = reader.f32()?;
        let radius = (!raw_radius.is_nan()).then_some(raw_radius);
        require(
            radius.is_none_or(|value| (0.0..=4096.0).contains(&value)),
            "effect radius",
        )?;
        let start = reader.u32()?;
        let end = reader.u32()?;
        require(start <= end, "effect tick range")?;
        let count = reader.u8()?;
        require(count <= 64, "flame count")?;
        let mut flame = previous.position;
        // Position deltas are quantized to sixteenths. Cells remain stationary
        // but the network list can shrink or reorder as the inferno spreads.
        // Record births at decode time so random access and playback agree.
        let mut cells = [[0.0; 3]; 64];
        let positions = &mut cells[..usize::from(count)];
        for position in positions.iter_mut() {
            *position = reader.position(&mut flame)?;
        }
        if !previous
            .flames
            .iter()
            .map(|cell| &cell.position)
            .eq(positions.iter())
        {
            let birth_sec = (f64::from(tick.saturating_sub(start)) / self.tick_rate) as f32;
            previous.flames = positions
                .iter()
                .map(|&position| {
                    previous
                        .flames
                        .iter()
                        .find(|c| c.position == position)
                        .copied()
                        .unwrap_or(RenderFireCell {
                            position,
                            birth_sec,
                        })
                })
                .collect();
        }
        let flames = Arc::clone(&previous.flames);
        let smoke_count = reader.u16()?;
        match smoke_count {
            u16::MAX => previous.smoke = None,
            0xfffe => require(
                is_smoke && previous.smoke.is_some(),
                "smoke field reference",
            )?,
            count => {
                require(is_smoke, "smoke field on non-smoke effect")?;
                previous.smoke = Some(read_smoke(reader, count)?);
            }
        }
        Ok(Projectile {
            position,
            angles,
            id,
            kind,
            owner,
            active: flags & 1 != 0,
            flying,
            radius,
            start,
            end,
            flames,
            smoke: previous.smoke.clone(),
            smoke_color,
        })
    }
}

fn read_smoke(reader: &mut Reader<'_>, count: u16) -> Result<Arc<[SmokeKeyframe]>> {
    const CELLS: usize = 32 * 32 * 32;
    // The most compact case is one two-byte descriptor per density,
    // expanding from three bytes to five in the renderer's span layout.
    let mut remaining = reader.count(reader.0.len() * 5 / 3, "smoke field byte count")?;
    let mut last = vec![0_u8; if remaining > 0 { CELLS } else { 0 }];
    let mut previous_tick = None;
    let mut keyframes = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let tick = reader.u32()?;
        require(
            previous_tick.is_none_or(|previous| previous < tick),
            "smoke tick order",
        )?;
        previous_tick = Some(tick);
        let server_tick = reader.u32()?;
        let spans = usize::from(reader.u16()?);
        let density_count = usize::from(reader.u16()?);
        let len = spans * 4 + density_count;
        require(
            spans <= density_count && density_count <= CELLS && len <= remaining,
            "smoke sizes",
        )?;
        remaining -= len;
        let mut deltas = Reader(reader.raw(density_count)?);
        let mut cells = Vec::with_capacity(len);
        let mut end = 0_u16;
        for _ in 0..spans {
            let code = reader.u8()?;
            let (tagged, length) = if code == 0 {
                (reader.u16()?, reader.u16()?)
            } else {
                let start = end + u16::from(reader.u8()?);
                require(start < 0x8000, "smoke span gap")?;
                (start | (u16::from(code & 128) << 8), u16::from(code & 127))
            };
            let start = tagged & 0x7fff;
            let limit = usize::from(start) + usize::from(length);
            require(start >= end && length > 0 && limit <= CELLS, "smoke span")?;
            cells.extend_from_slice(&tagged.to_le_bytes());
            cells.extend_from_slice(&length.to_le_bytes());
            let residuals = deltas.raw(usize::from(length))?;
            for (density, delta) in last[usize::from(start)..limit].iter_mut().zip(residuals) {
                *density = density.wrapping_add(*delta);
                require(*density != 0, "smoke density")?;
                cells.push(*density);
            }
            end = start + length;
        }
        require(deltas.0.is_empty(), "trailing smoke densities")?;
        keyframes.push(SmokeKeyframe {
            tick,
            server_tick,
            cells: cells.into_boxed_slice(),
        });
    }
    require(remaining == 0, "smoke field byte count")?;
    Ok(keyframes.into())
}
