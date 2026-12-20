/** ARPL v18 whole-replay decoder. */
import { t } from '@lingui/core/macro';

import { inflateVerified, MAXIMUM_BINARY_BYTES } from './compressedBinary';
import {
  Reader,
  cacheMetadata,
  fidelityMetadata,
  invalid,
  maximumBulletTraces,
  maximumEffectRecords,
  maximumFlames,
  maximumFrames,
  maximumHeDetonations,
  maximumLooks,
  maximumPlayerRecords,
  maximumWeaponFires,
  maximumWeaponFiresPerFrame,
  readCombatEvents,
  readDynamicProps,
  readInventory,
  readMotion,
  readPose,
  readView,
  sides,
  readSmokeField,
  type ReplayLook,
} from './replayBinary/reader';
import type {
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
  ReplayInputState,
  ReplayPaint,
  ReplayPayload,
  ReplayProjectileRecord,
} from '../shared/desktop/dto';

export async function decodeReplayBinary(buffer: ArrayBuffer): Promise<ReplayPayload> {
  if (buffer.byteLength < 16 || buffer.byteLength > MAXIMUM_BINARY_BYTES) invalid();
  const header = new DataView(buffer);
  if (header.getUint32(0, true) !== 0x4c505241 || header.getUint16(4, true) !== 18 || header.getUint16(6, true) !== 1) throw new Error(t`不支持的二进制回放格式`);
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
  const inputs = new Map<number, ReplayInputState>();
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
      const yaw = reader.angle(); const pitch = reader.angle();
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
      const pose = readPose(reader, string);
      const view = readView(reader, playerPositions[playerIndex]!);
      const playerFields: Omit<ReplayFrameRecord['players'][number], 'duck'> = {
        id: identity.id, name: identity.name, team: identity.team, position, yaw, pitch, health, armor, alive: alive === 1,
        weapon, input, side: look.side, character: look.character, weapon_item: look.weapon_item, weapon_paint: look.weapon_paint,
      };
      if (look.inventory !== undefined) playerFields.inventory = look.inventory;
      const player = Object.assign(playerFields, { duck });
      if (motion !== undefined) player.motion = motion;
      if (pose !== undefined) player.pose = pose;
      if (view !== undefined) player.view = view;
      players.push(player);
    }
    const effectCount = reader.u16(); effectRecords += effectCount;
    if (effectCount > 512 || effectRecords > maximumEffectRecords) invalid();
    const projectiles: ReplayFrameRecord['projectiles'] = [];
    for (let index = 0; index < effectCount; index += 1) {
      const idIndex = reader.u16(); const id = string(idIndex); const kind = string(reader.u16());
      const owner_id = optionalString(reader.u16()); const flags = reader.u8();
      if (flags > 31 || lastProjectileFrame[idIndex] === frameStamp) invalid();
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
      let angles: ReplayProjectileRecord['angles'];
      if (flags & 16) {
        if (phase !== 'flying') invalid();
        angles = [reader.angle(), reader.angle(), reader.angle()];
      }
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
        for (let flameIndex = 0; flameIndex < flameCount; flameIndex += 1) flames.push(reader.position(flame));
      }
      const length = reader.u16();
      const projectile: ReplayProjectileRecord = { id, kind, owner_id, phase,
        start_tick, end_tick, position, active: Boolean(flags & 1), masks_vision: Boolean(flags & 2), radius, flames };
      if (angles !== undefined) projectile.angles = angles;
      if (smokeColor !== undefined) projectile.smoke_color = smokeColor;
      if (length === 0xffff) {
        smokeTracks.delete(idIndex);
      } else {
        let smoke = smokeTracks.get(idIndex);
        if (kind !== 'smoke' || projectile.phase !== 'effect') invalid();
        if (length !== 0xfffe) {
          smoke = readSmokeField(reader, length);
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
    if (tick < previousFireTick || tick > fidelity.end_tick || shooter === undefined || weapon_item === 0 || weapon_item === 0xffff || flags > 7) invalid();
    const weapon_entity = flags & 2 ? reader.handle() : null;
    const ray = flags & 4 ? {
      origin: [reader.f32(), reader.f32(), reader.f32()] as [number, number, number],
      pitch: reader.f32(),
      yaw: reader.f32(),
    } : undefined;
    if (ray && ![...ray.origin, ray.pitch, ray.yaw].every(Number.isFinite)) invalid();
    previousFireTick = tick;
    while (frames[fireFrameIndex]!.tick < tick) fireFrameIndex += 1;
    const fires = frames[fireFrameIndex]!.weapon_fires ??= [];
    if (fires.length === maximumWeaponFiresPerFrame) invalid();
    fires.push({ tick, player_id: shooter.id, weapon_item, silenced: Boolean(flags & 1), weapon_entity, ...(ray && { ray }) });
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
