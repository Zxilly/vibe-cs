/** ARPL v8. Old envelopes are rejected, never upgraded or read compatibly. */
import { t } from '@lingui/core/macro';
import type { ReplayInventory } from '../shared/desktop/generated/ReplayInventory';

import { inflateVerified, MAXIMUM_BINARY_BYTES } from './compressedBinary';
import type { ReplayCacheMetadata, ReplayFidelityMetadata, ReplayFrameRecord, ReplayInputState, ReplayPaint, ReplayPayload, ReplayProjectileRecord, ReplaySide } from '../shared/desktop/dto';

const maximumPlayerRecords = 1_000_000;
const maximumEffectRecords = 1_000_000;
const maximumFrames = 100_000;
const maximumLooks = 16_384;
const maximumFlames = 64;
const maximumSmokeCells = 32 ** 3;
const maximumWeaponFires = 100_000;
const maximumWeaponFiresPerFrame = 512;
const sides: readonly (ReplaySide | null)[] = [null, 'T', 'CT'];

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
  u32(): number { return this.view.getUint32(this.take(4), true); }
  f32(): number { return this.view.getFloat32(this.take(4), true); }
  raw(length: number): Uint8Array { return this.bytes.subarray(this.take(length), this.offset); }
  text(): string { const length = this.u16(); if (length > 512) invalid(); return this.decoder.decode(this.raw(length)); }
  json(): unknown { const length = this.u32(); if (length > 64 * 1024) invalid(); return JSON.parse(this.decoder.decode(this.raw(length))) as unknown; }
  delta(): number {
    let value = 0;
    for (let shift = 0; shift <= 28; shift += 7) {
      const byte = this.u8();
      if (shift === 28 && byte > 15) invalid();
      value += (byte & 127) * 2 ** shift;
      if ((byte & 128) === 0) {
        if (shift !== 0 && byte === 0) invalid();
        return Math.floor(value / 2) ^ -(value & 1);
      }
    }
    return invalid();
  }
  position(previous: number[]): [number, number, number] {
    const position: [number, number, number] = [0, 0, 0];
    for (let axis = 0; axis < 3; axis += 1) {
      const value = previous[axis]! + this.delta();
      if (value < -16_000_000 || value > 16_000_000) invalid();
      previous[axis] = value; position[axis] = value / 16;
    }
    return position;
  }
  done(): boolean { return this.offset === this.bytes.length; }
}

function cacheMetadata(value: unknown): ReplayCacheMetadata {
  if (!value || typeof value !== 'object') throw new Error(t`战术回放缓存元数据无效`);
  const record = value as Record<string, unknown>;
  const expected = ['state', 'key', 'bytes', 'generated_at', 'repaired', 'reason'];
  if (Object.keys(record).some((key) => !expected.includes(key))) throw new Error(t`当前回放缓存字段无效`);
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
  if (header.getUint32(0, true) !== 0x4c505241 || header.getUint16(4, true) !== 8 || header.getUint16(6, true) !== 1) throw new Error(t`不支持的二进制回放格式`);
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
  const smokeShapes = new Map<number, NonNullable<ReplayProjectileRecord['smoke_voxels']>>();
  const smokeColors = new Map<number, [number, number, number]>();
  const bombPosition = [0, 0, 0];
  const frames: ReplayFrameRecord[] = [];
  // A dense match has hundreds of thousands of player records, but only 1,024
  // possible input masks. Share frozen values; player poses remain independent.
  const inputs = new Map<number, ReplayInputState>();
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
    const seenPlayers = new Set<number>();
    for (let index = 0; index < playerCount; index += 1) {
      const playerIndex = reader.u8(); const identity = identities[playerIndex];
      if (identity === undefined || seenPlayers.has(playerIndex)) invalid();
      seenPlayers.add(playerIndex);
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
      const flags = reader.u8();
      const player = { ...identity, position, yaw, pitch, health, armor, alive: alive === 1, weapon, input, ...look, duck };
      if (flags === 0) {
        players.push(player);
      } else {
        const airborne = flags & 3;
        const reloading = (flags >> 5) & 3;
        const flash_remaining = reader.f32();
        if ((flags & 0x90) !== 16 || airborne === 3 || reloading === 3 || !(flash_remaining >= 0 && flash_remaining <= 60)) invalid();
        players.push({ ...player, motion: { airborne: airborne === 0 ? null : airborne === 2, planting: Boolean(flags & 4),
          defusing: Boolean(flags & 8), flash_remaining, ...(reloading === 0 ? {} : { reloading: reloading === 2 }) } });
      }
    }
    const effectCount = reader.u16(); effectRecords += effectCount;
    if (effectCount > 512 || effectRecords > maximumEffectRecords) invalid();
    const projectiles: ReplayFrameRecord['projectiles'] = [];
    const seenProjectiles = new Set<number>();
    for (let index = 0; index < effectCount; index += 1) {
      const idIndex = reader.u16(); const id = string(idIndex); const kind = string(reader.u16());
      const owner_id = optionalString(reader.u16()); const flags = reader.u8();
      if (flags > 15 || seenProjectiles.has(idIndex)) invalid();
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
      seenProjectiles.add(idIndex);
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
      const flame = [...previous];
      const flames = Array.from({ length: flameCount }, () => reader.position(flame));
      const length = reader.u16();
      const projectile: ReplayProjectileRecord = { id, kind, owner_id, phase,
        start_tick, end_tick, position, active: Boolean(flags & 1), masks_vision: Boolean(flags & 2), radius, flames,
        ...(smokeColor === undefined ? {} : { smoke_color: smokeColor }) };
      if (length === 0xffff) {
        smokeShapes.delete(idIndex);
        projectiles.push(projectile);
      } else {
        let smoke = smokeShapes.get(idIndex);
        if (kind !== 'smoke' || projectile.phase !== 'effect') invalid();
        if (length !== 0xfffe) {
          if (length > maximumSmokeCells) invalid();
          smoke = [];
          let end = 0;
          for (let run = 0; run < length; run += 1) {
            const start = reader.u16();
            const count = reader.u16();
            const density = reader.u8();
            if (start < end || count === 0 || density === 0 || start + count > maximumSmokeCells) invalid();
            end = start + count;
            smoke.push([start, count, density]);
          }
          smokeShapes.set(idIndex, smoke);
        }
        if (smoke === undefined) invalid();
        projectiles.push({ ...projectile, smoke_voxels: smoke });
      }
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
    if (tick < previousFireTick || tick > fidelity.end_tick || shooter === undefined || weapon_item === 0 || weapon_item === 0xffff) invalid();
    previousFireTick = tick;
    while (frames[fireFrameIndex]!.tick < tick) fireFrameIndex += 1;
    const fires = frames[fireFrameIndex]!.weapon_fires ??= [];
    if (fires.length === maximumWeaponFiresPerFrame) invalid();
    fires.push({ tick, player_id: shooter.id, weapon_item });
  }
  if (!reader.done()) invalid();
  return { frames, cache, fidelity };
}
