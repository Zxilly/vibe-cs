use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::{RenderCombatEvent, SceneFrameSnapshot};

use super::{
    NativeReplayData,
    combat::Combat,
    event_tick,
    frames::ReplayFrames,
    supplements::{ReplayBombPhase, ReplayBombTransition, Rounds},
};

/// Tracks the decal history delivered to one viewport in evaluation order.
#[derive(Debug, Default)]
pub struct ReplayDecalCursor {
    previous: Option<Delivery>,
    revision: u64,
}

impl ReplayDecalCursor {
    /// Send the full current history at the next evaluation, e.g. after a seek or viewport reset.
    pub fn reset(&mut self) {
        self.previous = None;
    }
}

#[derive(Debug)]
struct Delivery {
    stream: Arc<()>,
    round: Option<usize>,
    tick: f64,
    count: usize,
}

#[derive(Debug, Clone, Copy)]
enum Decal {
    Fire(u32),
    Impact(u32),
    He(u32),
    Hurt(u32),
    Kill(u32),
    Bomb(u32),
    Inferno(u32),
}

#[derive(Debug)]
struct InfernoCell {
    position: [f32; 3],
    end: u32,
    incendiary: bool,
}

#[derive(Debug)]
pub(super) struct Decals {
    stream: Arc<()>,
    buckets: Vec<Vec<(f64, Decal)>>,
    infernos: Vec<InfernoCell>,
}

impl Decals {
    pub(super) fn new(
        replay: &ReplayFrames,
        combat: &Combat,
        bombs: &[ReplayBombTransition],
        rounds: &Rounds,
    ) -> Self {
        let mut buckets = vec![Vec::new(); rounds.bucket_count()];
        let mut add = |tick, decal| {
            if let Some(round) = rounds.index(tick) {
                buckets[round].push((tick, decal));
            }
        };
        // A finite server trace wins over its firing ray, including on
        // an append that ends between their two packet ticks.
        let mut traced = vec![false; combat.fires.len()];
        for (index, trace) in combat.traces.iter().enumerate() {
            add(f64::from(trace.tick), Decal::Impact(index as u32));
            if let Some(fire) = trace.fire {
                traced[fire as usize] = true;
            }
        }
        for (index, fire) in combat.fires.iter().enumerate() {
            if fire.ray.is_some() && !traced[index] {
                add(f64::from(fire.tick), Decal::Fire(index as u32));
            }
        }
        for (index, he) in combat.he.iter().enumerate() {
            add(f64::from(he.tick), Decal::He(index as u32));
        }
        for (index, hurt) in combat.hurts.iter().enumerate() {
            add(event_tick(hurt), Decal::Hurt(index as u32));
        }
        for (index, death) in combat.deaths.iter().enumerate() {
            add(event_tick(death), Decal::Kill(index as u32));
        }
        for (index, bomb) in bombs
            .iter()
            .enumerate()
            .filter(|(_, bomb)| bomb.event == ReplayBombPhase::Exploded)
        {
            add(bomb.tick, Decal::Bomb(index as u32));
        }

        let mut infernos = Vec::new();
        for site in inferno_sites(replay) {
            for (tick, position) in site.cells {
                infernos.push(InfernoCell {
                    position,
                    end: site.end,
                    incendiary: site.incendiary,
                });
                add(f64::from(tick), Decal::Inferno((infernos.len() - 1) as u32));
            }
        }
        for bucket in &mut buckets {
            bucket.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        }
        Self {
            stream: Arc::new(()),
            buckets,
            infernos,
        }
    }

    pub(super) fn apply(
        &self,
        data: &NativeReplayData,
        bombs: &[ReplayBombTransition],
        cursor: &mut ReplayDecalCursor,
        snapshot: &mut SceneFrameSnapshot,
        round: Option<usize>,
    ) {
        let tick = snapshot.tick;
        let bucket = round.map_or(&[][..], |round| self.buckets[round].as_slice());
        let count = bucket.partition_point(|(event_tick, _)| *event_tick <= tick);
        let previous = cursor.previous.as_ref().filter(|previous| {
            Arc::ptr_eq(&previous.stream, &self.stream)
                && previous.round == round
                && previous.tick <= tick
        });
        let materialize = |from| {
            bucket[from..count]
                .iter()
                .map(|&(tick, decal)| self.event(data, bombs, decal, tick))
                .collect()
        };
        if let Some(previous) = previous {
            snapshot.round_decal_base_count = Some(previous.count);
            if previous.count != count {
                snapshot.round_decal_append = Some(materialize(previous.count));
                cursor.revision += 1;
            }
        } else {
            snapshot.round_decal_events = materialize(0);
            cursor.revision += 1;
        }
        cursor.previous = Some(Delivery {
            stream: Arc::clone(&self.stream),
            round,
            tick,
            count,
        });
        snapshot.round_decal_revision = Some(cursor.revision);
    }

    fn event(
        &self,
        data: &NativeReplayData,
        bombs: &[ReplayBombTransition],
        decal: Decal,
        tick: f64,
    ) -> RenderCombatEvent {
        let combat = &data.combat;
        match decal {
            Decal::Fire(index) => combat.fires[index as usize].event(&data.replay),
            Decal::Impact(index) => combat.traces[index as usize].impact(),
            Decal::He(index) => combat.he[index as usize].event(),
            Decal::Hurt(index) => combat.hurts[index as usize].clone(),
            Decal::Kill(index) => combat.deaths[index as usize].clone(),
            Decal::Bomb(index) => bombs[index as usize].render_event(),
            Decal::Inferno(index) => {
                let cell = &self.infernos[index as usize];
                RenderCombatEvent::GrenadeDetonate {
                    tick,
                    grenade: if cell.incendiary {
                        "incendiary"
                    } else {
                        "molotov"
                    }
                    .to_owned(),
                    position: cell.position,
                    team: None,
                    extinguished_tick: Some(f64::from(cell.end) + 1.0),
                }
            }
        }
    }
}

#[derive(Debug)]
struct InfernoSite {
    end: u32,
    incendiary: bool,
    seen: HashSet<[i32; 3]>,
    cells: Vec<(u32, [f32; 3])>,
}

#[derive(Debug, Eq, Hash, PartialEq)]
enum SiteId {
    Projectile(u16),
    Anonymous(u32, i32),
}

fn inferno_sites(replay: &ReplayFrames) -> Vec<InfernoSite> {
    let kinds: Vec<_> = replay
        .strings
        .iter()
        .map(|kind| {
            let name = kind.to_lowercase();
            let incendiary = name.contains("incendiary");
            (incendiary || name.contains("molotov") || name.contains("inferno"))
                .then_some(incendiary)
        })
        .collect();
    let mut indices = HashMap::new();
    let mut sites = Vec::new();
    for frame in &replay.frames {
        for effect in frame.projectiles.iter().filter(|effect| !effect.flying) {
            let Some(incendiary) = kinds[usize::from(effect.kind)] else {
                continue;
            };
            let id = if replay.text(effect.id).is_empty() {
                SiteId::Anonymous(frame.tick, js_round(f64::from(effect.position[0])))
            } else {
                SiteId::Projectile(effect.id)
            };
            let index = *indices.entry(id).or_insert_with(|| {
                sites.push(InfernoSite {
                    end: effect.end,
                    incendiary,
                    seen: HashSet::new(),
                    cells: Vec::new(),
                });
                sites.len() - 1
            });
            let site = &mut sites[index];
            site.end = site.end.max(effect.end);
            let flames = effect
                .flames
                .iter()
                .map(|cell| cell.position)
                .chain(effect.flames.is_empty().then_some(effect.position));
            for position in flames {
                let key = position.map(|axis| js_round(f64::from(axis) / 15.0));
                if site.seen.insert(key) {
                    site.cells.push((frame.tick, position));
                }
            }
        }
    }
    sites
}

fn js_round(value: f64) -> i32 {
    (value + 0.5).floor() as i32
}
