import type { ReplayBulletTrace, ReplayFrameRecord, ReplayHeDetonation } from '../../../shared/desktop/dto';
import type { ReplayHurtEvent } from '../../../shared/desktop/generated/ReplayHurtEvent';
import { frameIndexAtTick } from '../../map/replayModel';
import type { NativeCombatEvent, NativeTracerState } from '../nativeScene3d';
import { packetEye } from './packetEye';
import { isDeathEvent } from './replayCosmetics';
import { partitionPoint, visitTickRange } from './tickRange';

type EventOf<K extends NativeCombatEvent['kind']> = Extract<NativeCombatEvent, { kind: K }>;
type Impact = EventOf<'impact'>;
type Fire = EventOf<'fire'>;
type TraceAttribution = Required<Pick<NativeTracerState, 'playerId' | 'weaponItemDef' | 'silenced' | 'shotIndex'>>;
export type IndexedTrace = Impact & TraceAttribution;

const impactIndexes = new WeakMap<readonly ReplayBulletTrace[], readonly Impact[]>();
const deathIndexes = new WeakMap<readonly unknown[], readonly EventOf<'kill'>[]>();
const heIndexes = new WeakMap<readonly ReplayHeDetonation[], readonly EventOf<'grenadeDetonate'>[]>();

// Canonical names for the item IDs recorded by the Demo combat parser.
const DEATH_WEAPONS: Readonly<Partial<Record<number, string>>> = {
  1: 'deagle', 2: 'elite', 3: 'fiveseven', 4: 'glock', 7: 'ak47', 8: 'aug', 9: 'awp',
  10: 'famas', 11: 'g3sg1', 13: 'galilar', 14: 'm249', 16: 'm4a1', 17: 'mac10', 19: 'p90',
  23: 'mp5sd', 24: 'ump45', 25: 'xm1014', 26: 'bizon', 27: 'mag7', 28: 'negev', 29: 'sawedoff',
  30: 'tec9', 31: 'taser', 32: 'hkp2000', 33: 'mp7', 34: 'mp9', 35: 'nova', 36: 'p250',
  38: 'scar20', 39: 'sg556', 40: 'ssg08', 42: 'knife', 43: 'flashbang', 44: 'hegrenade',
  45: 'smokegrenade', 46: 'molotov', 47: 'decoy', 48: 'incgrenade', 49: 'c4', 59: 'knife_t',
  60: 'm4a1_silencer', 61: 'usp_silencer', 63: 'cz75a', 64: 'revolver',
  500: 'bayonet', 503: 'knife_css', 505: 'knife_flip', 506: 'knife_gut', 507: 'knife_karambit',
  508: 'knife_m9_bayonet', 509: 'knife_tactical', 512: 'knife_falchion', 514: 'knife_survival_bowie',
  515: 'knife_butterfly', 516: 'knife_push', 517: 'knife_cord', 518: 'knife_canis', 519: 'knife_ursus',
  520: 'knife_gypsy_jackknife', 521: 'knife_outdoor', 522: 'knife_stiletto', 523: 'knife_widowmaker',
  525: 'knife_skeleton', 526: 'knife_kukri',
};

function indexEvents<S, T extends { readonly tick: number }>(
  cache: WeakMap<readonly S[], readonly T[]>,
  source: readonly S[] | undefined,
  project: (value: S) => T | null,
): readonly T[] {
  if (source === undefined) return [];
  const cached = cache.get(source);
  if (cached !== undefined) return cached;
  const events: T[] = [];
  for (const raw of source) {
    const event = project(raw);
    if (event !== null) events.push(event);
  }
  events.sort((a, b) => a.tick - b.tick);
  cache.set(source, events);
  return events;
}

export function indexedImpacts(traces: readonly ReplayBulletTrace[]): readonly Impact[] {
  return indexEvents(impactIndexes, traces, (trace) => ({
    kind: 'impact', tick: trace.tick, start: trace.start, end: trace.end,
  }));
}

export function indexedHeDetonations(source: readonly ReplayHeDetonation[]): readonly EventOf<'grenadeDetonate'>[] {
  return indexEvents(heIndexes, source, ({ tick, position }) => ({
    kind: 'grenadeDetonate', tick, grenade: 'hegrenade', position,
  }));
}

function isHurtEvent(v: unknown): v is ReplayHurtEvent {
  return typeof v === 'object' && v !== null && 'victim_player_id' in v && 'damage' in v && 'tick' in v;
}

function hitPose(frames: readonly ReplayFrameRecord[], hurt: ReplayHurtEvent): NonNullable<EventOf<'hurt'>['hitPose']> | null {
  const frame = frames[frameIndexAtTick(frames, hurt.tick)];
  const victim = frame?.players.find((p) => p.id === hurt.victim_player_id);
  if (!frame || !victim) return null;
  const attacker = frame.players.find((p) => p.id === hurt.attacker_player_id);
  const offset = hurt.tick - frame.tick;
  const victimEyes = victim.alive ? packetEye(victim, offset) : undefined;
  const eyes = attacker?.alive ? packetEye(attacker, offset) : undefined;
  return {
    victimPosition: victimEyes?.position ?? victim.position,
    victimYaw: victimEyes?.yaw ?? victim.yaw,
    victimDuck: victim.duck,
    attackerPosition: eyes?.position ?? attacker?.position ?? null,
    attackerDuck: attacker?.duck ?? 0,
    attackerEyeZ: eyes?.eye_z ?? attacker?.motion?.eye_offset_z ?? null,
  };
}

export function indexedHurts(
  frames: readonly ReplayFrameRecord[], source: readonly unknown[] | undefined,
): readonly EventOf<'hurt'>[] {
  return indexEvents(indexFires(frames).hurts, source, (raw) => isHurtEvent(raw) ? {
    hitPose: hitPose(frames, raw),
    kind: 'hurt', tick: raw.tick, victimId: raw.victim_player_id, attackerId: raw.attacker_player_id,
    damage: raw.damage, hitgroup: raw.hitgroup, headshot: raw.headshot, armorDamage: raw.armor_damage,
  } : null);
}

export function indexedDeaths(source: readonly unknown[] | undefined): readonly EventOf<'kill'>[] {
  return indexEvents(deathIndexes, source, (raw) => {
    if (!isDeathEvent(raw)) return null;
    const rag = raw.ragdoll;
    const weaponItemDef = raw.weapon_item ?? null;
    return {
      kind: 'kill',
      tick: raw.tick,
      victimId: raw.victim_player_id,
      attackerId: raw.attacker_player_id,
      weapon: weaponItemDef === null ? null : (DEATH_WEAPONS[weaponItemDef] ?? null),
      weaponItemDef,
      headshot: raw.headshot,
      hitgroup: raw.hitgroup,
      victimPosition: rag?.victim_position ?? null,
      attackerPosition: rag?.attacker_position ?? null,
      ragdollVelocity: rag?.ragdoll_velocity ?? null,
      ragdollForce: rag?.ragdoll_force ?? null,
      forceIsDirection: rag?.force_is_direction ?? false,
      deathYaw: rag?.death_yaw ?? null,
      forceBone: rag?.force_bone ?? null,
      ragdollOrigin: rag?.ragdoll_origin ?? null,
      impactPosition: rag?.impact_position ?? null,
    };
  });
}

function projectFire(wf: NonNullable<ReplayFrameRecord['weapon_fires']>[number]) {
  return { kind: 'fire', tick: wf.tick, playerId: wf.player_id, weaponItemDef: wf.weapon_item, silenced: wf.silenced } as const;
}

interface IndexedFire {
  readonly tick: number;
  readonly frameIndex: number;
  readonly event: ReturnType<typeof projectFire>;
  readonly eye: Impact['start'] | null;
  readonly weaponFires: IndexedFire[];
}

interface FireIndex {
  readonly fires: readonly IndexedFire[];
  readonly events: readonly Fire[];
  readonly hurts: WeakMap<readonly unknown[], readonly EventOf<'hurt'>[]>;
  readonly traces: WeakMap<readonly ReplayBulletTrace[], readonly IndexedTrace[]>;
}

const fireIndexes = new WeakMap<readonly ReplayFrameRecord[], FireIndex>();

function indexFires(frames: readonly ReplayFrameRecord[]): FireIndex {
  const cached = fireIndexes.get(frames);
  if (cached !== undefined) return cached;
  const fires: IndexedFire[] = [];
  const byPlayer = new Map<string, Map<number, IndexedFire[]>>();
  for (let frameIndex = 0; frameIndex < frames.length; frameIndex += 1) {
    const frame = frames[frameIndex]!;
    for (const wf of frame.weapon_fires ?? []) {
      let weapons = byPlayer.get(wf.player_id);
      if (weapons === undefined) byPlayer.set(wf.player_id, weapons = new Map());
      let weaponFires = weapons.get(wf.weapon_item);
      if (weaponFires === undefined) weapons.set(wf.weapon_item, weaponFires = []);
      const player = frame.players.find((p) => p.id === wf.player_id);
      const eye: Impact['start'] | null = player === undefined ? null : [
        player.position[0], player.position[1],
        player.position[2] + (player.motion?.eye_offset_z ?? 64 - 18 * player.duck),
      ];
      const fire = { tick: wf.tick, frameIndex, event: projectFire(wf), eye, weaponFires };
      weaponFires.push(fire);
      fires.push(fire);
    }
  }
  // A replay buckets each fire onto the first frame at or after its tick.
  // Tick sorting also keeps each weapon's frame indices nondecreasing.
  for (const weapons of byPlayer.values()) {
    for (const shots of weapons.values()) shots.sort((a, b) => a.tick - b.tick);
  }
  fires.sort((a, b) => a.tick - b.tick);
  const index: FireIndex = { fires, events: fires.map(({ event }) => event), hurts: new WeakMap(), traces: new WeakMap() };
  fireIndexes.set(frames, index);
  return index;
}

export function indexedFires(frames: readonly ReplayFrameRecord[]): readonly Fire[] {
  return indexFires(frames).events;
}

const UNMATCHED_TRACE: TraceAttribution = {
  playerId: null, weaponItemDef: null, silenced: false, shotIndex: null,
};

function attributeTrace(
  frames: readonly ReplayFrameRecord[], fires: readonly IndexedFire[], trace: Impact,
): TraceAttribution {
  if (fires.length === 0) return UNMATCHED_TRACE;
  const frameIndex = Math.max(0, frameIndexAtTick(frames, trace.tick));
  let bestDistance = 96 * 96;
  let best: IndexedFire | undefined;
  visitTickRange(fires, trace.tick - 1, trace.tick + 1, (fire) => {
    if (Math.abs(fire.frameIndex - frameIndex) > 1 || fire.eye === null) return;
    const dx = fire.eye[0] - trace.start[0];
    const dy = fire.eye[1] - trace.start[1];
    const dz = fire.eye[2] - trace.start[2];
    const distance = dx * dx + dy * dy + dz * dz;
    if (distance < bestDistance) {
      best = fire;
      bestDistance = distance;
    }
  });
  if (best === undefined) return UNMATCHED_TRACE;
  const { tick, event, weaponFires } = best;
  const first = partitionPoint(weaponFires, (fire) => fire.frameIndex < frameIndex - 32);
  const last = partitionPoint(weaponFires, (fire) => fire.tick < tick);
  return { playerId: event.playerId, weaponItemDef: event.weaponItemDef, silenced: event.silenced, shotIndex: last - first };
}

export function indexedTraces(
  frames: readonly ReplayFrameRecord[], traces: readonly ReplayBulletTrace[],
): readonly IndexedTrace[] {
  const index = indexFires(frames);
  const cached = index.traces.get(traces);
  if (cached !== undefined) return cached;
  const result = indexedImpacts(traces).map((trace) => ({ ...trace, ...attributeTrace(frames, index.fires, trace) }));
  index.traces.set(traces, result);
  return result;
}
