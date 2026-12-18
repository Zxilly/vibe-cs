use crate::{RenderCombatEvent, RenderTracerState, scene::RenderHitPose};

use super::{
    Result,
    frames::ReplayFrames,
    wire::{
        Fidelity, MAX_COMBAT_EVENTS, MAX_FIRES, MAX_FIRES_PER_FRAME, MAX_HE, MAX_TRACES, Reader,
        require,
    },
};

#[derive(Debug, Default)]
pub(super) struct Combat {
    pub(super) fires: Vec<Fire>,
    pub(super) traces: Vec<Trace>,
    pub(super) he: Vec<He>,
    pub(super) hurts: Vec<RenderCombatEvent>,
    pub(super) deaths: Vec<RenderCombatEvent>,
}

#[derive(Debug)]
pub(super) struct Fire {
    pub(super) tick: u32,
    pub(super) actor: u8,
    weapon: u16,
    silenced: bool,
}

impl Fire {
    pub(super) fn event(&self, replay: &ReplayFrames) -> RenderCombatEvent {
        RenderCombatEvent::Fire {
            tick: f64::from(self.tick),
            player_id: replay.player_id(self.actor).to_owned(),
            weapon: None,
            weapon_item_def: Some(u32::from(self.weapon)),
            silenced: self.silenced,
        }
    }
}

#[derive(Debug)]
pub(super) struct Trace {
    pub(super) tick: u32,
    pub(super) start: [f32; 3],
    pub(super) end: [f32; 3],
    pub(super) attribution: Option<super::cadence::Attribution>,
}

impl Trace {
    pub(super) fn impact(&self) -> RenderCombatEvent {
        RenderCombatEvent::Impact {
            tick: f64::from(self.tick),
            start: self.start,
            end: self.end,
        }
    }

    pub(super) fn tracer(
        &self,
        replay: &ReplayFrames,
        fires: &[Fire],
        tick: f64,
    ) -> RenderTracerState {
        let tick_rate = replay.fidelity.tick_rate;
        let age = (tick - f64::from(self.tick)) / tick_rate;
        let mut tracer = RenderTracerState {
            start: self.start,
            end: self.end,
            alpha: (1.0 - age / 0.12).max(0.0) as f32,
            age_sec: Some(age as f32),
            ..Default::default()
        };
        if let Some(attribution) = self.attribution {
            let fire = &fires[attribution.fire as usize];
            tracer.player_id = Some(replay.player_id(fire.actor).to_owned());
            tracer.weapon_item_def = Some(u32::from(fire.weapon));
            tracer.silenced = fire.silenced;
            tracer.shot_index = Some(attribution.shot_index);
        }
        tracer
    }
}

#[derive(Debug)]
pub(super) struct He {
    pub(super) tick: u32,
    pub(super) position: [f32; 3],
}

impl He {
    pub(super) fn event(&self) -> RenderCombatEvent {
        RenderCombatEvent::GrenadeDetonate {
            tick: f64::from(self.tick),
            grenade: "hegrenade".to_owned(),
            position: self.position,
            team: None,
            extinguished_tick: None,
        }
    }
}

impl Combat {
    pub(super) fn read(reader: &mut Reader<'_>, replay: &ReplayFrames) -> Result<Self> {
        let fidelity = &replay.fidelity;
        let (fires, fire_frames) = read_fires(reader, replay)?;
        let he = read_he(reader, fidelity)?;
        let mut traces = read_traces(reader, fidelity)?;
        let hurts = read_events(reader, fidelity, |reader, tick| {
            let victim = actor(reader, replay)?;
            let shooter = attacker(reader, replay)?;
            let victim_id = replay.player_id(victim).to_owned();
            let attacker_id = shooter.map(|id| replay.player_id(id).to_owned());
            let hitgroup = u32::from(reader.u8()?);
            Ok(RenderCombatEvent::Hurt {
                tick,
                victim_id,
                attacker_id,
                hitgroup,
                damage: f32::from(reader.u16()?),
                armor_damage: f32::from(reader.u16()?),
                hit_pose: hit_pose(replay, tick, victim, shooter),
                headshot: hitgroup == 1,
            })
        })?;
        let deaths = read_events(reader, fidelity, |reader, tick| {
            read_death(reader, replay, tick)
        })?;
        // Throw strength captured on the player drives the renderer; the sparse throw table
        // has no corresponding snapshot event. Validate it while advancing to the prop table.
        read_events::<()>(reader, fidelity, |reader, _| {
            actor(reader, replay)?;
            let flags = reader.u8()?;
            require(flags <= 15 && flags & 7 <= 5, "grenade throw flags")?;
            reader.optional(flags & 8 != 0, Reader::u8)?;
            Ok(())
        })?;
        super::cadence::attribute_traces(replay, &fires, &fire_frames, &mut traces);
        Ok(Self {
            fires,
            traces,
            he,
            hurts,
            deaths,
        })
    }
}

// Hurt ticks are server ticks, without the observer delay or camera grid.
// Use the intervening packet if it was retained between two dense samples.
fn hit_pose(
    replay: &ReplayFrames,
    tick: f64,
    victim: u8,
    shooter: Option<u8>,
) -> Option<RenderHitPose> {
    let frame = replay.frames.get(replay.frame_index(tick))?;
    let sample = |actor| {
        let player = frame.player(actor)?;
        let eye = super::view::packet_eye((frame, tick), actor).map(|(_, eye)| eye);
        Some((
            eye.map_or(player.position, |e| e.position),
            player.duck,
            eye.map_or(player.yaw, |e| e.yaw),
            eye.map(|e| e.eye_z).or(player.motion.eye_offset_z),
        ))
    };
    let (victim_position, victim_duck, victim_yaw, _) = sample(victim)?;
    let attacker = shooter.and_then(sample);
    Some(RenderHitPose {
        victim_position,
        victim_duck,
        victim_yaw,
        attacker_position: attacker.map(|(position, ..)| position),
        attacker_duck: attacker.map_or(0.0, |(_, duck, ..)| duck),
        attacker_eye_z: attacker.and_then(|(.., eye_z)| eye_z),
    })
}

fn actor(reader: &mut Reader<'_>, replay: &ReplayFrames) -> Result<u8> {
    let actor = reader.u8()?;
    require(
        usize::from(actor) < replay.roster.len(),
        "event actor index",
    )?;
    Ok(actor)
}

fn attacker(reader: &mut Reader<'_>, replay: &ReplayFrames) -> Result<Option<u8>> {
    let actor = reader.u8()?;
    if actor == u8::MAX {
        return Ok(None);
    }
    require(
        usize::from(actor) < replay.roster.len(),
        "event attacker index",
    )?;
    Ok(Some(actor))
}

fn read_fires(reader: &mut Reader<'_>, replay: &ReplayFrames) -> Result<(Vec<Fire>, Vec<usize>)> {
    let count = reader.count(MAX_FIRES, "weapon fire count")?;
    replay.fidelity.check_table(count)?;
    let mut previous_tick = replay.fidelity.start_tick;
    let mut fires = Vec::with_capacity(count);
    let mut fire_frames = Vec::with_capacity(count);
    let mut frame_index = 0;
    let mut in_frame = 0;
    for _ in 0..count {
        let tick = reader.u32()?;
        require(
            (previous_tick..=replay.fidelity.end_tick).contains(&tick),
            "weapon fire tick",
        )?;
        previous_tick = tick;
        let actor = actor(reader, replay)?;
        let weapon = reader.u16()?;
        let flags = reader.u8()?;
        require(
            (1..u16::MAX).contains(&weapon) && flags <= 3,
            "weapon fire fields",
        )?;
        reader.optional(flags & 2 != 0, Reader::handle)?;
        while replay.frames[frame_index].tick < tick {
            frame_index += 1;
            in_frame = 0;
        }
        in_frame += 1;
        require(in_frame <= MAX_FIRES_PER_FRAME, "weapon fires per frame")?;
        fires.push(Fire {
            tick,
            actor,
            weapon,
            silenced: flags & 1 != 0,
        });
        fire_frames.push(frame_index);
    }
    Ok((fires, fire_frames))
}

fn read_he(reader: &mut Reader<'_>, fidelity: &Fidelity) -> Result<Vec<He>> {
    let count = reader.count(MAX_HE, "HE count")?;
    fidelity.check_table(count)?;
    let first_tick = fidelity
        .start_tick
        .saturating_sub((fidelity.tick_rate * 5.0).ceil() as u32);
    let mut previous = None;
    (0..count)
        .map(|_| {
            let tick = reader.u32()?;
            let entity = reader.u32()?;
            require(
                (first_tick..=fidelity.end_tick).contains(&tick)
                    && previous.is_none_or(|key| key < (tick, entity)),
                "HE detonation key",
            )?;
            previous = Some((tick, entity));
            Ok(He {
                tick,
                position: reader.vector(f32::MAX)?,
            })
        })
        .collect()
}

fn read_traces(reader: &mut Reader<'_>, fidelity: &Fidelity) -> Result<Vec<Trace>> {
    let count = reader.count(MAX_TRACES, "trace count")?;
    fidelity.check_table(count)?;
    let mut previous_tick = fidelity
        .start_tick
        .saturating_sub(fidelity.tick_rate.ceil() as u32);
    (0..count)
        .map(|_| {
            let tick = reader.u32()?;
            require(
                (previous_tick..=fidelity.end_tick).contains(&tick),
                "trace tick",
            )?;
            previous_tick = tick;
            let start = reader.vector(f32::MAX)?;
            let end = reader.vector(f32::MAX)?;
            require(start != end, "zero-length trace")?;
            Ok(Trace {
                tick,
                start,
                end,
                attribution: None,
            })
        })
        .collect()
}

fn read_events<T>(
    reader: &mut Reader<'_>,
    fidelity: &Fidelity,
    mut read: impl FnMut(&mut Reader<'_>, f64) -> Result<T>,
) -> Result<Vec<T>> {
    let count = reader.count(MAX_COMBAT_EVENTS, "combat event count")?;
    fidelity.check_table(count)?;
    let mut previous = fidelity.start_tick;
    (0..count)
        .map(|_| {
            let tick = reader.u32()?;
            require(
                (previous..=fidelity.end_tick).contains(&tick),
                "combat event tick",
            )?;
            previous = tick;
            read(reader, f64::from(tick))
        })
        .collect()
}

#[derive(Default)]
struct Ragdoll {
    victim_position: Option<[f32; 3]>,
    attacker_position: Option<[f32; 3]>,
    origin: Option<[f32; 3]>,
    velocity: Option<[f32; 3]>,
    force: Option<[f32; 3]>,
    impact: Option<[f32; 3]>,
    force_bone: Option<i32>,
    yaw: Option<f32>,
    force_is_direction: bool,
}

impl Ragdoll {
    fn read(reader: &mut Reader<'_>, has_attacker: bool) -> Result<Self> {
        use super::motion::bit;
        const WORLD: f32 = 1_000_000.0;

        let flags = reader.u16()?;
        require(
            flags <= 0x3ff && (has_attacker || !bit(flags, 0)),
            "ragdoll flags",
        )?;
        let victim_position = Some(reader.vector(WORLD)?);
        let attacker_position = reader.optional(bit(flags, 0), |r| r.vector(WORLD))?;
        let origin = reader.optional(bit(flags, 1), |r| r.vector(WORLD))?;
        let velocity = reader.optional(bit(flags, 2), |r| r.vector(f32::MAX))?;
        let force = reader.optional(bit(flags, 3), |r| r.vector(f32::MAX))?;
        let impact = reader.optional(bit(flags, 4), |r| r.vector(WORLD))?;
        let force_bone = reader.optional(bit(flags, 5), Reader::i16)?.map(i32::from);
        let yaw = reader.optional(bit(flags, 6), Reader::f32)?;
        require(yaw.is_none_or(|yaw| yaw.abs() <= 360.0), "ragdoll yaw")?;
        reader.optional(bit(flags, 7), Reader::i16)?; // death pose
        reader.optional(bit(flags, 8), Reader::i16)?; // death frame
        let force_is_direction = bit(flags, 9);
        require(
            !force_is_direction
                || (attacker_position.is_some()
                    && force.is_some_and(|axis| {
                        (axis.map(f64::from).into_iter().map(|v| v * v).sum::<f64>() - 1.0).abs()
                            <= 0.001
                    })),
            "ragdoll force direction",
        )?;
        Ok(Self {
            victim_position,
            attacker_position,
            origin,
            velocity,
            force,
            impact,
            force_bone,
            yaw,
            force_is_direction,
        })
    }
}

fn read_death(
    reader: &mut Reader<'_>,
    replay: &ReplayFrames,
    tick: f64,
) -> Result<RenderCombatEvent> {
    let victim_id = replay.player_id(actor(reader, replay)?).to_owned();
    let attacker_id = attacker(reader, replay)?.map(|id| replay.player_id(id).to_owned());
    let item = reader.u16()?;
    let hitgroup = reader.u8()?;
    let _penetrated = reader.u8()?;
    let flags = reader.u8()?;
    require(item != u16::MAX && flags <= 15, "death event fields")?;
    let ragdoll = reader
        .optional(flags & 8 != 0, |r| Ragdoll::read(r, attacker_id.is_some()))?
        .unwrap_or_default();
    Ok(RenderCombatEvent::Kill {
        tick,
        victim_id,
        attacker_id,
        headshot: flags & 1 != 0,
        hitgroup: (hitgroup != u8::MAX).then_some(u32::from(hitgroup)),
        weapon: death_weapon(item).map(str::to_owned),
        victim_position: ragdoll.victim_position,
        attacker_position: ragdoll.attacker_position,
        ragdoll_velocity: ragdoll.velocity,
        ragdoll_force: ragdoll.force,
        force_is_direction: ragdoll.force_is_direction,
        death_yaw: ragdoll.yaw,
        force_bone: ragdoll.force_bone,
        ragdoll_origin: ragdoll.origin,
        impact_position: ragdoll.impact,
    })
}

fn death_weapon(item: u16) -> Option<&'static str> {
    Some(match item {
        1 => "deagle",
        2 => "elite",
        3 => "fiveseven",
        4 => "glock",
        7 => "ak47",
        8 => "aug",
        9 => "awp",
        10 => "famas",
        11 => "g3sg1",
        13 => "galilar",
        14 => "m249",
        16 => "m4a1",
        17 => "mac10",
        19 => "p90",
        23 => "mp5sd",
        24 => "ump45",
        25 => "xm1014",
        26 => "bizon",
        27 => "mag7",
        28 => "negev",
        29 => "sawedoff",
        30 => "tec9",
        31 => "taser",
        32 => "hkp2000",
        33 => "mp7",
        34 => "mp9",
        35 => "nova",
        36 => "p250",
        38 => "scar20",
        39 => "sg556",
        40 => "ssg08",
        42 => "knife",
        43 => "flashbang",
        44 => "hegrenade",
        45 => "smokegrenade",
        46 => "molotov",
        47 => "decoy",
        48 => "incgrenade",
        49 => "c4",
        59 => "knife_t",
        60 => "m4a1_silencer",
        61 => "usp_silencer",
        63 => "cz75a",
        64 => "revolver",
        500 => "bayonet",
        503 => "knife_css",
        505 => "knife_flip",
        506 => "knife_gut",
        507 => "knife_karambit",
        508 => "knife_m9_bayonet",
        509 => "knife_tactical",
        512 => "knife_falchion",
        514 => "knife_survival_bowie",
        515 => "knife_butterfly",
        516 => "knife_push",
        517 => "knife_cord",
        518 => "knife_canis",
        519 => "knife_ursus",
        520 => "knife_gypsy_jackknife",
        521 => "knife_outdoor",
        522 => "knife_stiletto",
        523 => "knife_widowmaker",
        525 => "knife_skeleton",
        526 => "knife_kukri",
        _ => return None,
    })
}

impl Fire {
    pub(super) fn weapon(&self) -> u16 {
        self.weapon
    }
}
