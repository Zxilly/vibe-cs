/** ARPL v14 whole-replay decoder. */
import { t } from '@lingui/core/macro';
import type { ReplayDynamicProp } from '../shared/desktop/generated/ReplayDynamicProp';
import type { ReplayDynamicPropState } from '../shared/desktop/generated/ReplayDynamicPropState';
import type { ReplayInventory } from '../shared/desktop/generated/ReplayInventory';
import type { ReplayRagdoll } from '../shared/desktop/generated/ReplayRagdoll';

import { inflateVerified, MAXIMUM_BINARY_BYTES } from './compressedBinary';
import type {
  ReplayBulletTrace, ReplayCacheMetadata, ReplayDeathEvent, ReplayFidelityMetadata, ReplayFrameRecord,
  ReplayGrenadeKind, ReplayGrenadeThrowEvent, ReplayHeDetonation, ReplayHurtEvent, ReplayInputState,
  ReplayMotion, ReplayPaint, ReplayPayload, ReplayProjectileRecord, ReplaySide,
} from '../shared/desktop/dto';

const maximumPlayerRecords = 1_000_000;
const maximumEffectRecords = 1_000_000;
const maximumFrames = 100_000;
const maximumLooks = 16_384;
const maximumFlames = 64;
const maximumSmokeCells = 32 ** 3;
const maximumWeaponFires = 100_000;
const maximumWeaponFiresPerFrame = 512;
const maximumBulletTraces = 1_000_000;
const maximumHeDetonations = 65_536;
const maximumCombatEventsPerKind = 100_000;
const maximumDynamicProps = 4_096;
const maximumDynamicPropStates = 1_000_000;
const sides: readonly (ReplaySide | null)[] = [null, 'T', 'CT'];
const grenadeKinds: readonly ReplayGrenadeKind[] = ['flash', 'he', 'smoke', 'molotov', 'decoy', 'incendiary'];

/** One palette entry: the per-sample appearance shared by many player records. */
interface ReplayLook {
  readonly side: ReplaySide | null;
  readonly character: number | null;
  readonly weapon_item: number | null;
  readonly weapon_paint: ReplayPaint | null;
  readonly inventory?: ReplayInventory;
}

function invalid(): never { throw new Error(t`回放数据无效或超出限制，请重新生成。`); }

class Reader {
  private offset = 0;
  private readonly view: DataView;
  private readonly decoder = new TextDecoder('utf-8', { fatal: true });
  constructor(private readonly bytes: Uint8Array<ArrayBuffer>) { this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength); }
  private take(length: number): number {
    if (!Number.isSafeInteger(length) || length < 0 || this.offset + length > this.bytes.length) invalid();
    const start = this.offset; this.offset += length; return start;
  }
  u8(): number { return this.view.getUint8(this.take(1)); }
  u16(): number { return this.view.getUint16(this.take(2), true); }
  i16(): number { return this.view.getInt16(this.take(2), true); }
  handle(): number {
    const handle = this.u16() + this.u8() * 0x1_0000;
    if (handle === 0xff_ffff || (handle & 0x3fff) === 0) invalid();
    return handle;
  }
  u32(): number { return this.view.getUint32(this.take(4), true); }
  f32(): number { return this.view.getFloat32(this.take(4), true); }
  raw(length: number): Uint8Array { return this.bytes.subarray(this.take(length), this.offset); }
  text(): string { const length = this.u16(); if (length > 512) invalid(); return this.decoder.decode(this.raw(length)); }
  json(): unknown { const length = this.u32(); if (length > 64 * 1024) invalid(); return JSON.parse(this.decoder.decode(this.raw(length))) as unknown; }
  delta(): number {
    const bytes = this.bytes;
    let offset = this.offset;
    const first = bytes[offset++];
    if (first === undefined) invalid();
    // Most position deltas fit in one byte.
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
  done(): boolean { return this.offset === this.bytes.length; }
}

function readDynamicProps(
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

function readMotion(reader: Reader, tick: number): ReplayMotion | undefined {
  const flags = reader.u8();
  if (flags === 0) return undefined;
  if ((flags & 0x90) !== 16) invalid();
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
  if ((settings & ~31) !== 0) invalid();
  const left_handed = nullableFlag(settings & 3);
  const viewmodel_fov = settings & 4 ? reader.u16() / 256 : null;
  if (viewmodel_fov !== null && (viewmodel_fov < 1 || viewmodel_fov > 180)) invalid();
  const view_punch: ReplayMotion['view_punch'] = settings & 8 ? [reader.i16() / 128, reader.i16() / 128, reader.i16() / 128] : null;
  const pawn_entity = settings & 16 ? reader.handle() : null;
  return {
    airborne, planting: Boolean(flags & 4), defusing: Boolean(flags & 8), flash_remaining,
    ...(reloading === null ? {} : { reloading }),
    scoped: Boolean(state & 1), on_ladder: Boolean(state & 2), needs_bolt_action: Boolean(state & 4), pin_pulled: Boolean(state & 8),
    zoom_level, silencer_on, fov_override, throw_strength, active_weapon_ammo, active_weapon_entity, pawn_entity,
    aim_punch_pitch, aim_punch_yaw, view_punch,
    flash_max_alpha, flash_onset_tick, eye_offset_z, left_handed, viewmodel_fov,
  };
}

function readRagdoll(reader: Reader, hasAttacker: boolean): ReplayRagdoll {
  const flags = reader.u16();
  if (flags > 0x3ff || (!hasAttacker && (flags & 1))) invalid();
  const vector = (maximum = Infinity): [number, number, number] => {
    const point: [number, number, number] = [reader.f32(), reader.f32(), reader.f32()];
    if (point.some((axis) => !Number.isFinite(axis) || Math.abs(axis) > maximum)) invalid();
    return point;
  };
  const victim_position = vector(1_000_000);
  const attacker_position = flags & 1 ? vector(1_000_000) : null;
  const ragdoll_origin = flags & 2 ? vector(1_000_000) : null;
  const ragdoll_velocity = flags & 4 ? vector() : null;
  const ragdoll_force = flags & 8 ? vector() : null;
  const impact_position = flags & 16 ? vector(1_000_000) : null;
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

function readCombatEvents(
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
    if (item === 0xffff || flags > 15) invalid();
    return { tick, victim_player_id, attacker_player_id, weapon_item: item === 0 ? null : item,
      hitgroup: group === 0xff ? null : group, penetrated, headshot: Boolean(flags & 1),
      noscope: Boolean(flags & 2), throughsmoke: Boolean(flags & 4),
      ...(flags & 8 ? { ragdoll: readRagdoll(reader, attacker_player_id !== null) } : {}) };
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

function validateSmokeSpans(cells: Uint8Array): void {
  const view = new DataView(cells.buffer, cells.byteOffset, cells.byteLength);
  let end = 0;
  for (let offset = 0; offset < cells.length;) {
    if (offset + 4 > cells.length) invalid();
    const start = view.getUint16(offset, true) & 0x7fff;
    const length = view.getUint16(offset + 2, true);
    offset += 4;
    if (start < end || !length || start + length > maximumSmokeCells || offset + length > cells.length) invalid();
    end = start + length;
    const next = offset + length;
    while (offset < next) {
      if (cells[offset++] === 0) invalid();
    }
  }
}

function cacheMetadata(value: unknown): ReplayCacheMetadata {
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

function fidelityMetadata(value: unknown): ReplayFidelityMetadata {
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



function readInventory(value: unknown): ReplayInventory | undefined {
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
  if (!Array.isArray(weapons) || weapons.length > 24 || !weapons.every(item)
    || glove === undefined || (glove !== null && !item(glove))
    || (mesh_group_mask !== null && (typeof mesh_group_mask !== 'string' || !/^[a-f0-9]{1,16}$/.test(mesh_group_mask)))) invalid();
  return { weapons, glove, mesh_group_mask };
}

export async function decodeReplayBinary(buffer: ArrayBuffer): Promise<ReplayPayload> {
  if (buffer.byteLength < 16 || buffer.byteLength > MAXIMUM_BINARY_BYTES) invalid();
  const header = new DataView(buffer);
  if (header.getUint32(0, true) !== 0x4c505241 || header.getUint16(4, true) !== 14 || header.getUint16(6, true) !== 1) throw new Error(t`不支持的二进制回放格式`);
  const reader = new Reader(await inflateVerified(new Uint8Array(buffer, 16), header.getUint32(8, true), header.getUint32(12, true)));
  const cache = cacheMetadata(reader.json());
  const fidelity = fidelityMetadata(reader.json());
  const stringCount = reader.u16();
  if (stringCount > 16_384) invalid();
  const strings = Array.from({ length: stringCount }, () => reader.text());
  if (new Set(strings).size !== strings.length) invalid();
  const string = (index: number): string => { const value = strings[index]; if (value === undefined) invalid(); return value; };
  const optionalString = (index: number): string | null => index === 0xffff ? null : string(index);
  const rosterCount = reader.u16();
  if (rosterCount > 64) invalid();
  const identities = Array.from({ length: rosterCount }, () => {
    const id = string(reader.u16()); const name = string(reader.u16()); const side = reader.u8();
    if (id.length === 0 || side > 1) invalid();
    return { id, name, team: side === 0 ? 'A' as const : 'B' as const };
  });
  if (new Set(identities.map((identity) => identity.id)).size !== identities.length) invalid();
  const lookCount = reader.u16();
  if (lookCount > maximumLooks) invalid();
  // Paints are frozen and shared by every record that wears them, like inputs.
  const looks = Array.from({ length: lookCount }, (): ReplayLook => {
    const side = sides[reader.u8()]; const character = reader.u16(); const weaponItem = reader.u16(); const painted = reader.u8();
    if (side === undefined || painted > 1) invalid();
    let paint: ReplayPaint | null = null;
    if (painted === 1) {
      const kit = reader.u32(); const seed = reader.u32(); const wear = reader.f32();
      if (kit === 0 || !(wear >= 0 && wear <= 1)) invalid();
      paint = Object.freeze({ kit, seed, wear });
    }
    const inventory = readInventory(reader.json());
    return { side, character: character === 0xffff ? null : character, weapon_item: weaponItem === 0xffff ? null : weaponItem,
      weapon_paint: paint, ...(inventory === undefined ? {} : { inventory }) };
  });
  const frameCount = reader.u32();
  if (frameCount > maximumFrames || frameCount !== fidelity.frame_count) invalid();
  if (frameCount === 0 && (fidelity.start_tick !== 0 || fidelity.end_tick !== 0)) invalid();
  const playerPositions = identities.map(() => [0, 0, 0]);
  const projectilePositions = new Map<number, number[]>();
  const smokeTracks = new Map<number, NonNullable<ReplayProjectileRecord['smoke_field']>>();
  const smokeColors = new Map<number, [number, number, number]>();
  const bombPosition = [0, 0, 0];
  const frames: ReplayFrameRecord[] = [];
  // A dense match has hundreds of thousands of player records, but only 1,024
  // possible input masks. Share frozen values; player poses remain independent.
  const inputs = new Map<number, ReplayInputState>();
  // The rosters and string table give each identity a dense index.
  const lastPlayerFrame = new Uint32Array(rosterCount);
  const lastProjectileFrame = new Uint32Array(stringCount);
  let previousTick = -1;
  let playerRecords = 0;
  let effectRecords = 0;
  for (let frameIndex = 0; frameIndex < frameCount; frameIndex += 1) {
    const tick = reader.u32();
    if (tick <= previousTick || (frameIndex === 0 && tick !== fidelity.start_tick) || (frameIndex === frameCount - 1 && tick !== fidelity.end_tick)) invalid();
    previousTick = tick;
    const playerCount = reader.u8();
    playerRecords += playerCount;
    if (playerCount > rosterCount || playerRecords > maximumPlayerRecords) invalid();
    const players: ReplayFrameRecord['players'] = [];
    const frameStamp = frameIndex + 1;
    for (let index = 0; index < playerCount; index += 1) {
      const playerIndex = reader.u8(); const identity = identities[playerIndex];
      if (identity === undefined || lastPlayerFrame[playerIndex] === frameStamp) invalid();
      lastPlayerFrame[playerIndex] = frameStamp;
      const position = reader.position(playerPositions[playerIndex]!);
      const yaw = reader.i16() / 128; const pitch = reader.i16() / 128;
      if (Math.abs(yaw) > 180 || Math.abs(pitch) > 180) invalid();
      const health = reader.u8(); const armor = reader.u8(); const alive = reader.u8();
      const weapon = string(reader.u16()); const mask = reader.u16();
      const look = looks[reader.u16()]; const duck = reader.u8() / 255;
      if (alive > 1 || (mask !== 0xffff && (mask & ~1023) !== 0) || look === undefined) invalid();
      let input = mask === 0xffff ? null : inputs.get(mask);
      if (input === undefined) {
        input = Object.freeze({
          forward: Boolean(mask & 1), left: Boolean(mask & 2), backward: Boolean(mask & 4), right: Boolean(mask & 8),
          jump: Boolean(mask & 16), crouch: Boolean(mask & 32), walk: Boolean(mask & 64), reload: Boolean(mask & 128),
          fire: Boolean(mask & 256), secondary_fire: Boolean(mask & 512),
        });
        inputs.set(mask, input);
      }
      const motion = readMotion(reader, tick);
      const playerFields: Omit<ReplayFrameRecord['players'][number], 'duck'> = {
        id: identity.id, name: identity.name, team: identity.team, position, yaw, pitch, health, armor, alive: alive === 1,
        weapon, input, side: look.side, character: look.character, weapon_item: look.weapon_item, weapon_paint: look.weapon_paint,
      };
      if (look.inventory !== undefined) playerFields.inventory = look.inventory;
      const player = Object.assign(playerFields, { duck });
      if (motion !== undefined) player.motion = motion;
      players.push(player);
    }
    const effectCount = reader.u16(); effectRecords += effectCount;
    if (effectCount > 512 || effectRecords > maximumEffectRecords) invalid();
    const projectiles: ReplayFrameRecord['projectiles'] = [];
    for (let index = 0; index < effectCount; index += 1) {
      const idIndex = reader.u16(); const id = string(idIndex); const kind = string(reader.u16());
      const owner_id = optionalString(reader.u16()); const flags = reader.u8();
      if (flags > 15 || lastProjectileFrame[idIndex] === frameStamp) invalid();
      const phase = (flags & 4) === 0 ? 'flying' : 'effect';
      let smokeColor: [number, number, number] | undefined;
      if ((flags & 8) !== 0) {
        if (kind !== 'smoke' || phase !== 'effect') invalid();
        const red = reader.u8(); const green = reader.u8(); const blue = reader.u8();
        const previousColor = smokeColors.get(idIndex);
        if (previousColor?.[0] === red && previousColor[1] === green && previousColor[2] === blue) {
          smokeColor = previousColor;
        } else {
          smokeColor = [red, green, blue];
          smokeColors.set(idIndex, smokeColor);
        }
      }
      lastProjectileFrame[idIndex] = frameStamp;
      let previous = projectilePositions.get(idIndex);
      if (previous === undefined) { previous = [0, 0, 0]; projectilePositions.set(idIndex, previous); }
      const position = reader.position(previous);
      const rawRadius = reader.f32();
      const radius = Number.isNaN(rawRadius) ? null : rawRadius;
      if (radius !== null && (!Number.isFinite(radius) || radius < 0 || radius > 4096)) invalid();
      const start_tick = reader.u32(); const end_tick = reader.u32();
      if (start_tick > end_tick) invalid();
      const flameCount = reader.u8();
      if (flameCount > maximumFlames) invalid();
      const flames: ReplayProjectileRecord['flames'] = [];
      if (flameCount !== 0) {
        const flame = previous.slice();
        for (let index = 0; index < flameCount; index += 1) flames.push(reader.position(flame));
      }
      const length = reader.u16();
      const projectile: ReplayProjectileRecord = { id, kind, owner_id, phase,
        start_tick, end_tick, position, active: Boolean(flags & 1), masks_vision: Boolean(flags & 2), radius, flames };
      if (smokeColor !== undefined) projectile.smoke_color = smokeColor;
      if (length === 0xffff) {
        smokeTracks.delete(idIndex);
      } else {
        let smoke = smokeTracks.get(idIndex);
        if (kind !== 'smoke' || projectile.phase !== 'effect') invalid();
        if (length !== 0xfffe) {
          smoke = [];
          let previousTick = -1;
          for (let index = 0; index < length; index++) {
            const tick = reader.u32();
            if (tick <= previousTick) invalid();
            previousTick = tick;
            const server_tick = reader.u32();
            const cells = reader.raw(reader.u32());
            validateSmokeSpans(cells);
            smoke.push({ tick, server_tick, cells });
          }
          smokeTracks.set(idIndex, smoke);
        }
        if (smoke === undefined) invalid();
        projectile.smoke_field = smoke;
      }
      projectiles.push(projectile);
    }
    const hasBomb = reader.u8();
    if (hasBomb > 1) invalid();
    const bomb = hasBomb === 1 ? { position: reader.position(bombPosition), state: string(reader.u16()), carrier_id: optionalString(reader.u16()) } : null;
    frames.push({ tick, players, projectiles, bomb });
  }
  const fireCount = reader.u32();
  if (fireCount > maximumWeaponFires || (fireCount !== 0 && frameCount === 0)) invalid();
  let fireFrameIndex = 0;
  let previousFireTick = fidelity.start_tick;
  for (let index = 0; index < fireCount; index += 1) {
    const tick = reader.u32(); const shooter = identities[reader.u8()]; const weapon_item = reader.u16();
    const flags = reader.u8();
    if (tick < previousFireTick || tick > fidelity.end_tick || shooter === undefined || weapon_item === 0 || weapon_item === 0xffff || flags > 3) invalid();
    const weapon_entity = flags & 2 ? reader.handle() : null;
    previousFireTick = tick;
    while (frames[fireFrameIndex]!.tick < tick) fireFrameIndex += 1;
    const fires = frames[fireFrameIndex]!.weapon_fires ??= [];
    if (fires.length === maximumWeaponFiresPerFrame) invalid();
    fires.push({ tick, player_id: shooter.id, weapon_item, silenced: Boolean(flags & 1), weapon_entity });
  }
  const detonationCount = reader.u32();
  if (detonationCount > maximumHeDetonations || (detonationCount !== 0 && frameCount === 0)) invalid();
  const firstDetonationTick = Math.max(0, fidelity.start_tick - Math.ceil(fidelity.tick_rate * 5));
  const he_detonations: ReplayHeDetonation[] = [];
  let lastTick = -1;
  let lastEntity = -1;
  for (let index = 0; index < detonationCount; index += 1) {
    const tick = reader.u32();
    const entity_id = reader.u32();
    if (tick < firstDetonationTick || tick > fidelity.end_tick
      || tick < lastTick || (tick === lastTick && entity_id <= lastEntity)) invalid();
    const position: ReplayHeDetonation['position'] = [reader.f32(), reader.f32(), reader.f32()];
    if (!position.every(Number.isFinite)) invalid();
    he_detonations.push({ tick, entity_id, position });
    lastTick = tick;
    lastEntity = entity_id;
  }
  const traceCount = reader.u32();
  if (traceCount > maximumBulletTraces || (traceCount !== 0 && frameCount === 0)) invalid();
  const firstTraceTick = Math.max(0, fidelity.start_tick - Math.ceil(fidelity.tick_rate));
  const bullet_traces: ReplayBulletTrace[] = [];
  let lastTraceTick = firstTraceTick;
  for (let i = 0; i < traceCount; i += 1) {
    const tick = reader.u32();
    if (tick < lastTraceTick || tick > fidelity.end_tick) invalid();
    const start: ReplayBulletTrace['start'] = [reader.f32(), reader.f32(), reader.f32()];
    const end: ReplayBulletTrace['end'] = [reader.f32(), reader.f32(), reader.f32()];
    if (!start.every(Number.isFinite) || !end.every(Number.isFinite) || start.every((n, axis) => n === end[axis])) invalid();
    bullet_traces.push({ tick, start, end });
    lastTraceTick = tick;
  }
  const combat = readCombatEvents(reader, fidelity, identities);
  fidelity.dynamic_props = readDynamicProps(reader, fidelity, optionalString);
  if (!reader.done()) invalid();
  return { frames, cache, fidelity, he_detonations, bullet_traces, ...combat };
}
