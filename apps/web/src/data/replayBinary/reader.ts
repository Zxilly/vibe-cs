import { t } from '@lingui/core/macro';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import type { ReplayDynamicPropState } from '../../shared/desktop/generated/ReplayDynamicPropState';
import type { ReplayInventory } from '../../shared/desktop/generated/ReplayInventory';
import type { ReplayView } from '../../shared/desktop/generated/ReplayView';
import type { ReplayPose } from '../../shared/desktop/generated/ReplayPose';
import type { ReplayPoseSample } from '../../shared/desktop/generated/ReplayPoseSample';
import type { ReplayRagdoll } from '../../shared/desktop/generated/ReplayRagdoll';
import type { ReplayDroppedWeapon } from '../../shared/desktop/generated/ReplayDroppedWeapon';
import type {
  ReplayCacheMetadata,
  ReplayDeathEvent,
  ReplayFidelityMetadata,
  ReplayGrenadeKind,
  ReplayGrenadeThrowEvent,
  ReplayHurtEvent,
  ReplayMotion,
  ReplayPaint,
  ReplayPayload,
  ReplayProjectileRecord,
  ReplaySide,
} from '../../shared/desktop/dto';

export const maximumPlayerRecords = 1_000_000;
export const maximumEffectRecords = 1_000_000;
export const maximumFrames = 100_000;
export const maximumLooks = 16_384;
export const maximumFlames = 64;
const maximumSmokeCells = 32 ** 3;
export const maximumWeaponFires = 100_000;
export const maximumWeaponFiresPerFrame = 512;
export const maximumBulletTraces = 1_000_000;
export const maximumHeDetonations = 65_536;
const maximumCombatEventsPerKind = 100_000;
const maximumDynamicProps = 4_096;
const maximumDynamicPropStates = 1_000_000;
const maximumPoseSamples = 16;
const poseClip = /^[A-Za-z0-9_]{1,96}$/;
export const sides: readonly (ReplaySide | null)[] = [null, 'T', 'CT'];
const grenadeKinds: readonly ReplayGrenadeKind[] = ['flash', 'he', 'smoke', 'molotov', 'decoy', 'incendiary'];

/** One palette entry: the per-sample appearance shared by many player records. */
export interface ReplayLook {
  readonly side: ReplaySide | null;
  readonly character: number | null;
  readonly weapon_item: number | null;
  readonly weapon_paint: ReplayPaint | null;
  readonly inventory?: ReplayInventory;
}

export function invalid(): never {
  throw new Error(t`回放数据无效或超出限制，请重新生成。`);
}

export class Reader {
  private offset = 0;
  private readonly viewmodelOffsets = new Map<number, [number, number, number]>();
  private readonly view: DataView;
  private readonly decoder = new TextDecoder('utf-8', { fatal: true });
  constructor(private readonly bytes: Uint8Array<ArrayBuffer>) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }
  private take(length: number): number {
    if (!Number.isSafeInteger(length) || length < 0 || this.offset + length > this.bytes.length) invalid();
    const start = this.offset;
    this.offset += length;
    return start;
  }
  u8(): number { return this.view.getUint8(this.take(1)); }
  u16(): number { return this.view.getUint16(this.take(2), true); }
  i16(): number { return this.view.getInt16(this.take(2), true); }
  angle(): number {
    const value = this.i16() / 128;
    if (Math.abs(value) > 180) invalid();
    return value;
  }
  viewmodelOffset(): [number, number, number] {
    // Offsets repeat across almost every sample. The three i16s fit exactly
    // in a JS number and the small, per-replay cache expires with the reader.
    const x = this.i16(), y = this.i16(), z = this.i16();
    const key = (x * 65536 + y) * 65536 + z;
    let offset = this.viewmodelOffsets.get(key);
    if (offset) return offset;
    offset = [x / 256, y / 256, z / 256];
    Object.freeze(offset);
    if (this.viewmodelOffsets.size < 64) this.viewmodelOffsets.set(key, offset);
    return offset;
  }
  handle(): number {
    const handle = this.u16() + this.u8() * 0x1_0000;
    if (handle === 0xff_ffff || (handle & 0x3fff) === 0) invalid();
    return handle;
  }
  u32(): number { return this.view.getUint32(this.take(4), true); }
  f32(): number { return this.view.getFloat32(this.take(4), true); }
  vector(maximum = Infinity): [number, number, number] {
    const point: [number, number, number] = [this.f32(), this.f32(), this.f32()];
    if (point.some((axis) => !Number.isFinite(axis) || Math.abs(axis) > maximum)) invalid();
    return point;
  }
  raw(length: number): Uint8Array { return this.bytes.subarray(this.take(length), this.offset); }
  text(): string { const length = this.u16(); if (length > 512) invalid(); return this.decoder.decode(this.raw(length)); }
  json(): unknown { const length = this.u32(); if (length > 64 * 1024) invalid(); return JSON.parse(this.decoder.decode(this.raw(length))) as unknown; }
  delta(): number {
    const bytes = this.bytes;
    let offset = this.offset;
    const first = bytes[offset++];
    if (first === undefined) invalid();
    if (first < 128) {
      this.offset = offset;
      return (first >>> 1) ^ -(first & 1);
    }
    let value = first & 127;
    for (let shift = 7; shift <= 28; shift += 7) {
      const byte = bytes[offset++];
      if (byte === undefined || (shift === 28 && byte > 15)) invalid();
      value |= (byte & 127) << shift;
      if (byte < 128) {
        if (byte === 0) invalid();
        this.offset = offset;
        return (value >>> 1) ^ -(value & 1);
      }
    }
    return invalid();
  }
  position(previous: number[]): [number, number, number] {
    const x = previous[0]! + this.delta();
    const y = previous[1]! + this.delta();
    const z = previous[2]! + this.delta();
    if (Math.abs(x) > 16_000_000 || Math.abs(y) > 16_000_000 || Math.abs(z) > 16_000_000) invalid();
    previous[0] = x; previous[1] = y; previous[2] = z;
    return [x / 16, y / 16, z / 16];
  }
  remaining(): number { return this.bytes.length - this.offset; }
  done(): boolean { return this.offset === this.bytes.length; }
}

export function readDynamicProps(
  reader: Reader, fidelity: ReplayFidelityMetadata, optionalString: (index: number) => string | null,
): ReplayDynamicProp[] {
  const count = reader.u16();
  if (count > maximumDynamicProps || (count > 0 && fidelity.frame_count === 0)) invalid();
  const ids = new Set<number>();
  let statesRead = 0;
  const vector = (limit: number): [number, number, number] => {
    const values: [number, number, number] = [reader.f32(), reader.f32(), reader.f32()];
    if (!values.every((value) => Math.abs(value) <= limit)) invalid();
    return values;
  };
  return Array.from({ length: count }, () => {
    const id = reader.u32();
    const tag = reader.u8();
    if (ids.has(id) || tag > 1) invalid();
    ids.add(id);
    const door = tag === 1;
    const name = optionalString(reader.u16());
    if (name === '') invalid();
    const spawn_origin = vector(1_000_000);
    const spawn_angles = vector(360);
    const stateCount = reader.u32();
    statesRead += stateCount;
    if (stateCount === 0 || statesRead > maximumDynamicPropStates) invalid();
    const states: ReplayDynamicPropState[] = [];
    for (let index = 0; index < stateCount; index += 1) {
      const tick = reader.u32();
      const flag = reader.u8();
      const previous = states[index - 1];
      if (tick < fidelity.start_tick || tick > fidelity.end_tick || (previous !== undefined && tick <= previous.tick) || flag > 1) invalid();
      const angles = door ? vector(360) : spawn_angles;
      const interpolate = door && flag === 1;
      if (interpolate && (previous === undefined || angles.every((value, axis) => value === previous.angles[axis]))) invalid();
      states.push({ tick, intact: door || flag === 1, angles, interpolate });
    }
    return { id, kind: door ? 'rotating_door' : 'breakable', name, spawn_origin, spawn_angles, states };
  });
}

function nullableFlag(value: number): boolean | null {
  if (value === 3) invalid();
  return value === 0 ? null : value === 2;
}

function readPoseSample(reader: Reader, string: (index: number) => string): ReplayPoseSample {
  const clip = string(reader.u16()); const phase = reader.u16(); const weight = reader.u16();
  if (weight === 0 || !poseClip.test(clip)) invalid();
  return { clip, phase, weight };
}

/**
 * Recorded animation inputs that follow a player's motion record. The u8 header holds the
 * sample count in its low five bits (a zero header alone means absent), bit 5 velocity (3 x i16, 1/16 unit/s),
 * bit 6 AimCS (u16 yaw, u16 pitch, u8 weapon drop) and bit 7 the layer header.
 */
export function readPose(reader: Reader, string: (index: number) => string): ReplayPose | undefined {
  const header = reader.u8();
  if (header === 0) return undefined;
  const count = header & 0x1f;
  if (count === 0 || count > maximumPoseSamples) invalid();
  const samples = Array.from({ length: count }, () => readPoseSample(reader, string));
  const velocity: [number, number, number] | null = header & 0x20 ? [reader.i16() / 16, reader.i16() / 16, reader.i16() / 16] : null;
  const aim = header & 0x40
    ? { yaw: reader.u16(), pitch: reader.u16(), weapon_drop: reader.u8(), crouch: reader.u8() }
    : null;
  const layers = header & 0x80 ? reader.u8() : 0;
  if ((header & 0x80) !== 0 && layers === 0) invalid();
  const readLayer = (length: number, prefix: string) => {
    if (length > maximumPoseSamples) invalid();
    const layer = Array.from({ length }, () => readPoseSample(reader, string));
    if (layer.some((sample) => !sample.clip.startsWith(prefix))
      || layer.reduce((sum, sample) => sum + sample.weight, 0) > 0xffff) invalid();
    return layer;
  };
  const upperBody = readLayer(layers & 0x1f, '');
  const jump = layers & 0x20 ? readLayer(reader.u8(), 'jump_additive_') : [];
  const flinch = layers & 0x20 ? readLayer(reader.u8(), 'flinch_') : [];
  if ((layers & 0x20) !== 0 && jump.length + flinch.length === 0) invalid();
  const body_yaw = layers & 0x40 ? reader.angle() : null;
  const fire = layers & 0x80 ? readPoseSample(reader, string) : null;
  if (fire !== null && !fire.clip.startsWith('shoot_')) invalid();
  return { samples, velocity, body_yaw, aim, upper_body: upperBody, fire, jump, flinch };
}

export function readView(reader: Reader, origin: number[]): ReplayView | undefined {
  const flags = reader.u8();
  if (flags === 0) return undefined;
  if (flags > 31) invalid();
  const eyes: ReplayView['eyes'] = [];
  const kicks: ReplayView['kicks'] = [];
  const previous = origin.slice();
  let last = 0;
  for (let i = 0; i < (flags & 15); i += 1) {
    const offset = reader.u8();
    const position = reader.position(previous);
    const eye_z = reader.u16() / 256;
    const pitch = reader.angle();
    const yaw = reader.angle();
    if (offset <= last || offset >= 16 || position.some(v => Math.abs(v) > 16_384)
      || eye_z < 1 || eye_z > 128) invalid();
    eyes.push({ offset, position, eye_z, pitch, yaw });
    last = offset;
  }
  if (flags & 16) {
    const count = reader.u8();
    if (count === 0 || count > 128) invalid();
    const prior = [0, 0, 0, 0, 0];
    last = 0;
    for (let i = 0; i < count; i += 1) {
      const time = reader.u16();
      if (time < last || time > 4096) invalid();
      const angles: ReplayView['kicks'][number]['angles'] = [0, 0, 0, 0, 0];
      for (let k = 0; k < 5; k += 1) {
        const v = prior[k]! + reader.delta();
        if (Math.abs(v) > 256 * 1024) invalid();
        prior[k] = v;
        angles[k] = v / 1024;
      }
      kicks.push({ time, angles });
      last = time;
    }
  }
  return { eyes, kicks };
}

export function readMotion(reader: Reader, tick: number): ReplayMotion | undefined {
  const flags = reader.u8();
  if (flags === 0) return undefined;
  if ((flags & 16) === 0) invalid();
  const airborne = nullableFlag(flags & 3);
  const reloading = nullableFlag((flags >> 5) & 3);
  const state = reader.u16();
  const zoom_level = (state >> 4) & 3;
  if (zoom_level === 3) invalid();
  const silencer_on = nullableFlag((state >> 6) & 3);
  const fov_override = state & 0x100 ? reader.u8() : null;
  if (fov_override !== null && (fov_override === 0 || fov_override > 180)) invalid();
  const throw_strength = state & 0x200 ? reader.u8() / 255 : null;
  const active_weapon_ammo = state & 0x400 ? reader.u16() : null;
  const active_weapon_entity = state & 0x800 ? reader.handle() : null;
  const aim_punch_pitch = state & 0x1000 ? reader.i16() / 128 : 0;
  const aim_punch_yaw = state & 0x1000 ? reader.i16() / 128 : 0;
  let flash_remaining = 0;
  let flash_max_alpha = 0;
  let flash_onset_tick: number | null = null;
  if (state & 0x2000) {
    flash_remaining = reader.f32();
    flash_max_alpha = reader.u8();
    const onset = reader.u32();
    flash_onset_tick = onset === 0xffff_ffff ? null : onset;
    if (!(flash_remaining >= 0 && flash_remaining <= 60)
      || (flash_onset_tick !== null && (flash_onset_tick > tick || flash_remaining === 0))) invalid();
  }
  const eye_offset_z = state & 0x4000 ? reader.u16() / 256 : null;
  if (eye_offset_z !== null && eye_offset_z > 128) invalid();
  const settings = state & 0x8000 ? reader.u8() : 0;
  const left_handed = nullableFlag(settings & 3);
  const viewmodel_fov = settings & 4 ? reader.u16() / 256 : null;
  if (viewmodel_fov !== null && (viewmodel_fov < 1 || viewmodel_fov > 180)) invalid();
  const view_punch: ReplayMotion['view_punch'] = settings & 8 ? [reader.i16() / 128, reader.i16() / 128, reader.i16() / 128] : null;
  const pawn_entity = settings & 16 ? reader.handle() : null;
  const viewmodel_offset = settings & 32 ? reader.viewmodelOffset() : null;
  const deploy = settings & 64 ? reader.u16() : 0;
  if (deploy > 0x1ff) invalid();
  const weapon_switch_tick = settings & 64 ? tick - (deploy & 0xff) : null;
  const weapon_draw_alt = Boolean(deploy & 0x100);
  const stride_phase = settings & 128 ? reader.u16() : null;
  if (weapon_switch_tick !== null && (weapon_switch_tick < 0 || active_weapon_entity === null)) invalid();
  const weapon_inspect: ReplayMotion['weapon_inspect'] = flags & 128 ? [tick - reader.u16(), reader.u16()] : null;
  if (weapon_inspect && (weapon_inspect[0] < (weapon_switch_tick ?? 0)
    || weapon_inspect[1] === 0 || active_weapon_entity === null)) invalid();
  return {
    airborne, planting: Boolean(flags & 4), defusing: Boolean(flags & 8), flash_remaining,
    ...(reloading === null ? {} : { reloading }),
    scoped: Boolean(state & 1), on_ladder: Boolean(state & 2), needs_bolt_action: Boolean(state & 4), pin_pulled: Boolean(state & 8),
    zoom_level, silencer_on, fov_override, throw_strength, active_weapon_ammo, active_weapon_entity,
    weapon_switch_tick, weapon_draw_alt, weapon_inspect, stride_phase, pawn_entity,
    aim_punch_pitch, aim_punch_yaw, view_punch,
    flash_max_alpha, flash_onset_tick, eye_offset_z, left_handed, viewmodel_fov, viewmodel_offset,
  };
}

function readRagdoll(reader: Reader, hasAttacker: boolean): ReplayRagdoll {
  const flags = reader.u16();
  if (flags > 0x3ff || (!hasAttacker && (flags & 1))) invalid();
  const victim_position = reader.vector(1_000_000);
  const attacker_position = flags & 1 ? reader.vector(1_000_000) : null;
  const ragdoll_origin = flags & 2 ? reader.vector(1_000_000) : null;
  const ragdoll_velocity = flags & 4 ? reader.vector() : null;
  const ragdoll_force = flags & 8 ? reader.vector() : null;
  const impact_position = flags & 16 ? reader.vector(1_000_000) : null;
  const force_bone = flags & 32 ? reader.i16() : null;
  const death_yaw = flags & 64 ? reader.f32() : null;
  if (death_yaw !== null && !(Math.abs(death_yaw) <= 360)) invalid();
  const death_pose = flags & 128 ? reader.i16() : null;
  const death_frame = flags & 256 ? reader.i16() : null;
  const force_is_direction = Boolean(flags & 512);
  if (force_is_direction && (attacker_position === null || ragdoll_force === null
    || Math.abs(ragdoll_force.reduce((sum, axis) => sum + axis * axis, 0) - 1) > 0.001)) invalid();
  return { victim_position, attacker_position, ragdoll_origin, ragdoll_velocity, ragdoll_force,
    force_is_direction, impact_position, force_bone, death_yaw, death_pose, death_frame };
}

const droppableItems = new Set([
  1, 2, 3, 4, 7, 8, 9, 10, 11, 13, 14, 16, 17, 19, 23, 24, 25, 26, 27, 28, 29, 30, 31,
  32, 33, 34, 35, 36, 38, 39, 40, 43, 44, 45, 46, 47, 48, 60, 61, 63, 64,
]);

function readDroppedWeapons(reader: Reader, death: number, end: number): ReplayDroppedWeapon[] {
  const count = reader.u8();
  if (count < 1 || count > 3) invalid();
  const result: ReplayDroppedWeapon[] = [];
  for (let i = 0; i < count; i++) {
    const weapon_item = reader.u16();
    const weapon_entity = reader.u32();
    const until = reader.u32();
    const length = reader.u16();
    if (!droppableItems.has(weapon_item) || weapon_entity >= 0xff_ffff || (weapon_entity & 0x3fff) === 0
      || result.some((other) => other.weapon_entity === weapon_entity)
      || until > end || length < 1 || length > 4096 || length * 28 > reader.remaining()) invalid();
    let previous = -1;
    const samples = Array.from({ length }, (_, index) => {
      const tick = reader.u32();
      if ((index === 0 && tick !== death) || tick <= previous || tick > end || (until !== 0 && tick >= until)) invalid();
      previous = tick;
      return { tick, position: reader.vector(16_384), angles: reader.vector(180) };
    });
    result.push({ weapon_item, weapon_entity, end_tick: until === 0 ? null : until, samples });
  }
  return result;
}

export function readCombatEvents(
  reader: Reader,
  fidelity: ReplayFidelityMetadata,
  identities: readonly { id: string }[],
): Pick<ReplayPayload, 'hurt_events' | 'death_events' | 'grenade_throw_events'> {
  const actor = (index: number) => identities[index]?.id ?? invalid();
  const attacker = () => {
    const index = reader.u8();
    return index === 0xff ? null : actor(index);
  };
  const table = <T>(read: (tick: number) => T): T[] => {
    const count = reader.u32();
    if (count > maximumCombatEventsPerKind || (count !== 0 && fidelity.frame_count === 0)) invalid();
    let previous = fidelity.start_tick;
    return Array.from({ length: count }, () => {
      const tick = reader.u32();
      if (tick < previous || tick > fidelity.end_tick) invalid();
      previous = tick;
      return read(tick);
    });
  };
  const hurt_events = table((tick): ReplayHurtEvent => {
    const victim_player_id = actor(reader.u8());
    const attacker_player_id = attacker();
    const hitgroup = reader.u8();
    return { tick, victim_player_id, attacker_player_id, hitgroup, damage: reader.u16(), armor_damage: reader.u16(), headshot: hitgroup === 1 };
  });
  const death_events = table((tick): ReplayDeathEvent => {
    const victim_player_id = actor(reader.u8());
    const attacker_player_id = attacker();
    const item = reader.u16();
    const group = reader.u8();
    const penetrated = reader.u8();
    const flags = reader.u8();
    if (item === 0xffff || flags > 31) invalid();
    return { tick, victim_player_id, attacker_player_id, weapon_item: item === 0 ? null : item,
      hitgroup: group === 0xff ? null : group, penetrated, headshot: Boolean(flags & 1),
      noscope: Boolean(flags & 2), throughsmoke: Boolean(flags & 4),
      ...(flags & 8 ? { ragdoll: readRagdoll(reader, attacker_player_id !== null) } : {}),
      ...(flags & 16 ? { dropped_weapons: readDroppedWeapons(reader, tick, fidelity.end_tick) } : {}) };
  });
  const grenade_throw_events = table((tick): ReplayGrenadeThrowEvent => {
    const player_id = actor(reader.u8());
    const flags = reader.u8();
    const kind = grenadeKinds[flags & 7];
    if (flags > 15 || kind === undefined) invalid();
    return { tick, player_id, kind, strength: flags & 8 ? reader.u8() / 255 : null };
  });
  return { hurt_events, death_events, grenade_throw_events };
}

export function readSmokeField(reader: Reader, frameCount: number): NonNullable<ReplayProjectileRecord['smoke_field']> {
  const size = reader.u32();
  // Even a one-cell span needs two descriptor bytes and one density.
  if (size > frameCount * maximumSmokeCells * 5 || size * 3 > reader.remaining() * 5) invalid();
  const storage = new Uint8Array(size);
  const view = new DataView(storage.buffer);
  const last = new Uint8Array(size === 0 ? 0 : maximumSmokeCells);
  const frames: NonNullable<ReplayProjectileRecord['smoke_field']> = [];
  let offset = 0;
  let previousTick = -1;
  for (let i = 0; i < frameCount; i++) {
    const tick = reader.u32();
    if (tick <= previousTick) invalid();
    previousTick = tick;
    const serverTick = reader.u32();
    const spans = reader.u16();
    const densityCount = reader.u16();
    const begin = offset;
    if (spans > densityCount || densityCount > maximumSmokeCells || offset + spans * 4 + densityCount > size) invalid();
    const deltas = reader.raw(densityCount);
    let index = 0;
    let end = 0;
    for (let j = 0; j < spans; j++) {
      const code = reader.u8();
      const position = code === 0 ? reader.u16() : end + reader.u8();
      if (code !== 0 && position >= maximumSmokeCells) invalid();
      const tagged = position | ((code & 128) << 8);
      const start = tagged & 0x7fff;
      const count = code === 0 ? reader.u16() : code & 127;
      if (start < end || count === 0 || start + count > maximumSmokeCells || index + count > densityCount) invalid();
      end = start + count;
      view.setUint16(offset, tagged, true);
      view.setUint16(offset + 2, count, true);
      offset += 4;
      for (let cell = start; cell < end; cell++) {
        const density = (last[cell]! + deltas[index++]!) & 255;
        if (density === 0) invalid();
        last[cell] = density;
        storage[offset++] = density;
      }
    }
    if (index !== densityCount) invalid();
    frames.push({ tick, server_tick: serverTick, cells: storage.subarray(begin, offset) });
  }
  if (offset !== size) invalid();
  return frames;
}

export function cacheMetadata(value: unknown): ReplayCacheMetadata {
  if (!value || typeof value !== 'object') throw new Error(t`战术回放缓存元数据无效`);
  const record = value as Record<string, unknown>;
  const expected = new Set(['state', 'key', 'bytes', 'generated_at', 'repaired', 'reason']);
  if (Object.keys(record).some((key) => !expected.has(key))) throw new Error(t`当前回放缓存字段无效`);
  const cache = record as ReplayCacheMetadata;
  if (!['hit', 'generated', 'bypassed'].includes(cache.state)
      || !(typeof cache.key === 'string' || cache.key === null)
      || !Number.isSafeInteger(cache.bytes) || cache.bytes < 0
      || !(typeof cache.generated_at === 'string' || cache.generated_at === null)
      || typeof cache.repaired !== 'boolean'
      || !(typeof cache.reason === 'string' || cache.reason === null)) throw new Error(t`当前回放缓存字段无效`);
  return cache;
}

export function fidelityMetadata(value: unknown): ReplayFidelityMetadata {
  if (!value || typeof value !== 'object') throw new Error(t`战术回放缓存元数据无效`);
  const fidelity = value as ReplayFidelityMetadata;
  if (!['entity_snapshots', 'hybrid'].includes(fidelity.mode)
      || !Number.isFinite(fidelity.tick_rate) || fidelity.tick_rate < 8 || fidelity.tick_rate > 1024
      || !Number.isSafeInteger(fidelity.frame_count) || fidelity.frame_count < 0
      || !Number.isSafeInteger(fidelity.positioned_event_count) || fidelity.positioned_event_count < 0
      || fidelity.positioned_event_count > maximumEffectRecords
      || !Number.isSafeInteger(fidelity.start_tick) || fidelity.start_tick < 0
      || !Number.isSafeInteger(fidelity.end_tick) || fidelity.end_tick < fidelity.start_tick) {
    throw new Error(t`战术回放缓存元数据无效`);
  }
  return fidelity;
}

export function readInventory(value: unknown): ReplayInventory | undefined {
  if (value === null) return undefined;
  if (typeof value !== 'object') invalid();
  const { weapons, glove, mesh_group_mask } = value as Partial<ReplayInventory>;
  const item = (candidate: unknown): boolean => {
    if (typeof candidate !== 'object' || candidate === null) return false;
    const { item, active, attributes, name } = candidate as ReplayInventory['weapons'][number];
    return Number.isInteger(item) && item > 0 && item < 65_535 && typeof active === 'boolean'
      && (name === null || (typeof name === 'string' && name.length <= 128))
      && Array.isArray(attributes) && attributes.length <= 64
      && attributes.every((pair) => Array.isArray(pair) && pair.length === 2
        && pair.every((digit) => Number.isInteger(digit) && digit >= 0 && digit <= 0xffff_ffff));
  };
  // Item services may supply a kit in addition to the 24 weapon handles.
  if (!Array.isArray(weapons) || weapons.length > 25 || !weapons.every(item)
    || (weapons.length === 25 && !weapons.some((entry) => entry.item === 55))
    || glove === undefined || (glove !== null && !item(glove))
    || (mesh_group_mask !== null && (typeof mesh_group_mask !== 'string' || !/^[a-f0-9]{1,16}$/.test(mesh_group_mask)))) invalid();
  return { weapons, glove, mesh_group_mask };
}
