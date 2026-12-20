import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../../shared/desktop/dto';
import { frameIndexAtTick, type TickRange } from '../../map/replayModel';
import type { NativePlayerState, ReplayShot } from '../nativeScene3d';
import { lerpAngleDeg } from './cameraMath';
import { resolveRoundIndex } from './roundEvents';
import { packetEye } from './packetEye';

type Vec3 = readonly [number, number, number];
type PlayerSignals = Pick<NativePlayerState,
  'position' | 'velocity' | 'pose' | 'yaw' | 'pitch' | 'duck' | 'onGround' | 'stridePhase' | 'eyeOffsetZ' | 'aimPunch' | 'viewPunch'
>;

const ZERO: Vec3 = [0, 0, 0];
const MAX_SEGMENT_DISTANCE = 512;

function lerp(a: number, b: number, alpha: number): number {
  return a + (b - a) * alpha;
}

function lerpVec(a: Vec3, b: Vec3, alpha: number): Vec3 {
  return [lerp(a[0], b[0], alpha), lerp(a[1], b[1], alpha), lerp(a[2], b[2], alpha)];
}

function segmentDelta(a: ReplayPlayerRecord, b: ReplayPlayerRecord): Vec3 | null {
  const x = b.position[0] - a.position[0];
  const y = b.position[1] - a.position[1];
  const z = b.position[2] - a.position[2];
  if (x * x + y * y + z * z > MAX_SEGMENT_DISTANCE * MAX_SEGMENT_DISTANCE) return null;
  return [x, y, z];
}

function chord(a: ReplayPlayerRecord | undefined, b: ReplayPlayerRecord | undefined, seconds: number): Vec3 | null {
  if (a === undefined || b === undefined || seconds <= 0 || seconds > 1 || !a.alive || !b.alive) return null;
  const pawn = a.motion?.pawn_entity;
  const nextPawn = b.motion?.pawn_entity;
  if (pawn != null && nextPawn != null && pawn !== nextPawn) return null;
  const delta = segmentDelta(a, b);
  return delta && [delta[0] / seconds, delta[1] / seconds, delta[2] / seconds];
}

/** Derivative in units per second of a Hermite segment with time-weighted sample tangents. */
function hermiteVelocity(slope: Vec3, left: Vec3, right: Vec3, alpha: number): Vec3 {
  const a2 = alpha * alpha;
  const segmentWeight = 6 * alpha * (1 - alpha);
  const leftWeight = 3 * a2 - 4 * alpha + 1;
  const rightWeight = 3 * a2 - 2 * alpha;
  return [
    segmentWeight * slope[0] + leftWeight * left[0] + rightWeight * right[0],
    segmentWeight * slope[1] + leftWeight * left[1] + rightWeight * right[1],
    segmentWeight * slope[2] + leftWeight * left[2] + rightWeight * right[2],
  ];
}

// Keep in sync with replay_store::interpolation. CS2 renders remote pawns on
// this clock, while authored shots, recoil and combat events stay on the demo clock.
const REMOTE_PAWN_DELAY_TICKS = 2;

function stride(a: ReplayPlayerRecord, b: ReplayPlayerRecord | undefined, t: number): number | null {
  const first = a.motion?.stride_phase;
  if (first == null) return null;
  const last = b?.alive && b.motion?.pawn_entity === a.motion?.pawn_entity
    ? b.motion?.stride_phase ?? first : first;
  return ((first + ((last - first) & 0xffff) * t) / 65536) % 1;
}

export function playerInterpolator(
  frames: readonly ReplayFrameRecord[],
  idx: number,
  rounds: readonly TickRange[] | undefined,
  tickRate: number,
  tick: number,
  alpha: number,
  clock?: ReplayShot,
): (player: ReplayPlayerRecord, following: ReplayPlayerRecord | undefined) => PlayerSignals {
  const a = frames[idx]!;
  const current = sampleSignals(frames[idx - 1], a, frames[idx + 1] ?? a, frames[idx + 2], rounds, tickRate, alpha);

  const displayTick = clock ? Math.fround(tick / tickRate) * tickRate : tick;
  const visualTick = displayTick - REMOTE_PAWN_DELAY_TICKS;
  // Mirror replay_store::interpolation. Use the packet immediately before
  // the spectator switch as the phase origin, including the take's pre-roll.
  const setup = clock && Math.min(Math.max(1, clock.startTick - 128) + 8, clock.startTick - 2);
  const originTick = setup == null ? null : setup - REMOTE_PAWN_DELAY_TICKS;
  const origin = originTick == null ? -1 : frameIndexAtTick(frames, originTick);
  const packets = clock && captureEyes(frames, rounds, clock, tickRate, tick, visualTick);
  const index = Math.max(0, frameIndexAtTick(frames, visualTick));
  const start = frames[index]!;
  const sameRound = resolveRoundIndex(rounds, start.tick) === resolveRoundIndex(rounds, tick);
  const end = frames[index + 1] ?? start;
  const fraction = end.tick > start.tick
    ? Math.max(0, Math.min(1, (visualTick - start.tick) / (end.tick - start.tick))) : 0;
  const remote = sampleSignals(frames[index - 1], start, end, frames[index + 2], rounds, tickRate, fraction);
  return (player, following) => {
    const earlier = idx === index ? player : start.players.find((p) => p.id === player.id);
    const later = idx === index ? following : end.players.find((p) => p.id === player.id);
    const seconds = (end.tick - start.tick) / tickRate;
    if (!sameRound || !player.alive || player.pose?.velocity == null || earlier?.pose?.velocity == null
        || later?.pose?.velocity == null || seconds > 0.25 || chord(earlier, later, seconds) === null
        || resolveRoundIndex(rounds, start.tick) !== resolveRoundIndex(rounds, end.tick)
        || (idx !== index && chord(earlier, player, (a.tick - start.tick) / tickRate) === null)) {
      const live = {
        ...current(player, following),
        stridePhase: stride(player, following, alpha),
        ...recoilAt(player, tick - a.tick),
      };
      // A terminal packet for the same airborne pawn still gives the hull
      // position. Keep its animation and combat state out of the live frame.
      if (sameRound && idx === index && seconds > 0 && seconds <= 0.25
          && resolveRoundIndex(rounds, start.tick) === resolveRoundIndex(rounds, end.tick)
          && player.alive && player.pose?.velocity != null && player.motion?.airborne
          && later && !later.alive && later.motion?.airborne
          && player.motion.pawn_entity != null && player.motion.pawn_entity === later.motion.pawn_entity
          && segmentDelta(player, later) !== null) {
        return { ...live, position: lerpVec(player.position, later.position, fraction) };
      }
      return live;
    }
    let stridePhase = stride(earlier, later, fraction);
    if (stridePhase != null && originTick != null && origin >= 0) {
      const left = frames[origin]!;
      const right = frames[origin + 1];
      const from = left.players.find((p) => p.id === player.id);
      if (from?.alive && from.motion?.pawn_entity === player.motion?.pawn_entity) {
        const t = right && right.tick > left.tick ? (originTick - left.tick) / (right.tick - left.tick) : 0;
        const base = stride(from, right?.players.find((p) => p.id === player.id), t);
        if (base != null) stridePhase = (stridePhase - base + 1) % 1;
      }
    }
    return { ...remote(earlier, later), stridePhase, ...packets?.(player.id), ...recoilAt(player, tick - a.tick) };
  };
}

function sampleSignals(
  prev: ReplayFrameRecord | undefined,
  a: ReplayFrameRecord,
  b: ReplayFrameRecord,
  next: ReplayFrameRecord | undefined,
  rounds: readonly TickRange[] | undefined,
  tickRate: number,
  alpha: number,
): (player: ReplayPlayerRecord, following: ReplayPlayerRecord | undefined) => PlayerSignals {
  const roundA = resolveRoundIndex(rounds, a.tick);
  const roundB = resolveRoundIndex(rounds, b.tick);
  const dt = roundA === roundB ? (b.tick - a.tick) / tickRate : 0;
  const before = prev !== undefined && resolveRoundIndex(rounds, prev.tick) === roundA
    ? (a.tick - prev.tick) / tickRate : 0;
  const after = next !== undefined && resolveRoundIndex(rounds, next.tick) === roundB
    ? (next.tick - b.tick) / tickRate : 0;

  return (player, following) => {
    const incoming = chord(before > 0 ? prev?.players.find((p) => p.id === player.id) : undefined, player, before);
    const slope = chord(player, following, dt);
    const target = slope === null ? undefined : following;
    let position = target === undefined ? player.position : lerpVec(player.position, target.position, alpha);
    const startVelocity = player.pose?.velocity;
    const endVelocity = target?.pose?.velocity;
    let velocity = startVelocity ?? incoming ?? ZERO;
    if (slope !== null && startVelocity != null && endVelocity != null && dt <= 0.25) {
      // Reconstruct a short packet interval from the recorded tangents, including
      // direction changes that a straight line between two samples would miss.
      const correction = (i: 0 | 1 | 2) => position[i] + dt * alpha * (1 - alpha) * (
        (1 - alpha) * (startVelocity[i] - slope[i]) - alpha * (endVelocity[i] - slope[i])
      );
      position = [correction(0), correction(1), correction(2)];
      velocity = hermiteVelocity(slope, startVelocity, endVelocity, alpha);
    } else if (slope !== null) {
      const outgoing = chord(following, after > 0 ? next?.players.find((p) => p.id === player.id) : undefined, after);
      const left = incoming === null ? slope : lerpVec(incoming, slope, dt / (before + dt));
      const right = outgoing === null ? slope : lerpVec(slope, outgoing, after / (dt + after));
      velocity = hermiteVelocity(slope, left, right, alpha);
    }

    const motion = player.motion;
    const nextMotion = target?.motion;
    const eye = motion?.eye_offset_z ?? null;
    const nextEye = nextMotion?.eye_offset_z;
    // Use the nearest airborne sample, retaining the prior bit if the next one is absent.
    const airborne = (alpha >= 0.5 ? nextMotion?.airborne : null) ?? motion?.airborne;
    return {
      position,
      velocity,
      ...(player.pose === undefined ? {} : {
        pose: {
          from: player.pose,
          to: alpha > 0 ? target?.pose ?? null : null,
          alpha,
          elapsed: target === undefined ? 0 : dt * alpha,
        },
      }),
      yaw: target === undefined ? player.yaw : lerpAngleDeg(player.yaw, target.yaw, alpha),
      pitch: target === undefined ? player.pitch : lerp(player.pitch, target.pitch, alpha),
      duck: target === undefined ? player.duck : lerp(player.duck, target.duck, alpha),
      onGround: airborne !== true,
      eyeOffsetZ: eye !== null && nextEye != null ? lerp(eye, nextEye, alpha) : eye,
      ...eyeAt(player, target, b.tick - a.tick, alpha),
    };
  };
}

// The eye follows the interpolated observer clock. Recoil changes at the
// current packet, including when the weapon changes in that packet.
function recoilAt(player: ReplayPlayerRecord, elapsed: number): Pick<PlayerSignals, 'aimPunch' | 'viewPunch'> {
  const time = elapsed * 256;
  const keys = player.view?.kicks;
  let i = 0;
  if (keys !== undefined) {
    while (i < keys.length && keys[i]!.time <= time) i += 1;
    if (i > 0) {
      const a = keys[i - 1]!;
      const b = keys[i];
      const t = b === undefined ? 0 : (time - a.time) / (b.time - a.time);
      const at = (k: 0 | 1 | 2 | 3 | 4) => b === undefined ? a.angles[k] : lerp(a.angles[k], b.angles[k], t);
      return { aimPunch: [at(0), at(1)], viewPunch: [at(2), at(3), at(4)] };
    }
  }
  const m = player.motion;
  return { aimPunch: [m?.aim_punch_pitch ?? 0, m?.aim_punch_yaw ?? 0], viewPunch: m?.view_punch ?? ZERO };
}

/** CS2 keeps the latest observer packet processed per capture frame.
 * Anchor the packet grid at the shot boundary, including when seeking. */
function captureEyes(
  frames: readonly ReplayFrameRecord[],
  rounds: readonly TickRange[] | undefined,
  clock: ReplayShot,
  tickRate: number,
  tick: number,
  visualTick: number,
) {
  const { fps, startTick } = clock;
  if (!(fps > 0 && fps < tickRate) || visualTick < startTick - 1) return undefined;
  const n = Math.ceil((Math.floor(visualTick) + 2 - startTick) * fps / tickRate);
  const packet = (i: number) => startTick + Math.floor(i * tickRate / fps) - 1;
  const a = packet(n - 1);
  const b = packet(n);
  if (b - a <= 1) return undefined;
  const left = frames[Math.max(0, frameIndexAtTick(frames, a))]!;
  const right = frames[Math.max(0, frameIndexAtTick(frames, b))]!;
  const round = resolveRoundIndex(rounds, tick);
  if (round !== resolveRoundIndex(rounds, left.tick) || round !== resolveRoundIndex(rounds, right.tick)) return undefined;
  const alpha = (visualTick - a) / (b - a);
  return (id: string) => {
    const p = left.players.find((player) => player.id === id);
    const q = right.players.find((player) => player.id === id);
    if (!p?.alive || !q?.alive) return undefined;
    const pawn = p.motion?.pawn_entity;
    const nextPawn = q.motion?.pawn_entity;
    if (pawn != null && nextPawn != null && pawn !== nextPawn) return undefined;
    const start = packetEye(p, a - left.tick);
    const end = packetEye(q, b - right.tick);
    if (!start || !end) return undefined;
    return {
      position: lerpVec(start.position, end.position, alpha),
      yaw: lerpAngleDeg(start.yaw, end.yaw, alpha),
      pitch: lerp(start.pitch, end.pitch, alpha),
      eyeOffsetZ: lerp(start.eye_z, end.eye_z, alpha),
    };
  };
}

function eyeAt(
  player: ReplayPlayerRecord, target: ReplayPlayerRecord | undefined, span: number, alpha: number,
): Pick<PlayerSignals, 'position' | 'yaw' | 'pitch' | 'eyeOffsetZ'> | undefined {
  const eyes = player.view?.eyes;
  const startZ = player.motion?.eye_offset_z;
  const endZ = target?.motion?.eye_offset_z;
  if (eyes === undefined || eyes.length === 0 || target === undefined || startZ == null || endZ == null
      || span > 16 || eyes[eyes.length - 1]!.offset >= span) return undefined;
  const time = alpha * span;
  let index = 0;
  while (index < eyes.length && eyes[index]!.offset <= time) index += 1;
  const a = eyes[index - 1] ?? { offset: 0, position: player.position, eye_z: startZ, pitch: player.pitch, yaw: player.yaw };
  const b = eyes[index] ?? { offset: span, position: target.position, eye_z: endZ, pitch: target.pitch, yaw: target.yaw };
  const t = (time - a.offset) / (b.offset - a.offset);
  return {
    position: lerpVec(a.position, b.position, t),
    yaw: lerpAngleDeg(a.yaw, b.yaw, t),
    pitch: lerp(a.pitch, b.pitch, t),
    eyeOffsetZ: lerp(a.eye_z, b.eye_z, t),
  };
}
