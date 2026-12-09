import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../../shared/desktop/dto';
import type { TickRange } from '../../map/replayModel';
import type { NativePlayerState } from '../nativeScene3d';
import { lerpAngleDeg } from './cameraMath';
import { resolveRoundIndex } from './roundEvents';

type Vec3 = readonly [number, number, number];
type PlayerSignals = Pick<NativePlayerState,
  'position' | 'velocity' | 'yaw' | 'pitch' | 'duck' | 'onGround' | 'eyeOffsetZ' | 'aimPunch' | 'viewPunch'
>;

const ZERO: Vec3 = [0, 0, 0];
const MAX_SEGMENT_DISTANCE = 512;

function lerp(a: number, b: number, alpha: number): number {
  return a + (b - a) * alpha;
}

function lerpVec(a: Vec3, b: Vec3, alpha: number): Vec3 {
  return [lerp(a[0], b[0], alpha), lerp(a[1], b[1], alpha), lerp(a[2], b[2], alpha)];
}

function chord(a: ReplayPlayerRecord | undefined, b: ReplayPlayerRecord | undefined, seconds: number): Vec3 | null {
  if (a === undefined || b === undefined || seconds <= 0 || seconds > 1 || !a.alive || !b.alive) return null;
  const pawn = a.motion?.pawn_entity;
  const nextPawn = b.motion?.pawn_entity;
  if (pawn != null && nextPawn != null && pawn !== nextPawn) return null;
  const x = b.position[0] - a.position[0];
  const y = b.position[1] - a.position[1];
  const z = b.position[2] - a.position[2];
  if (x * x + y * y + z * z > MAX_SEGMENT_DISTANCE * MAX_SEGMENT_DISTANCE) return null;
  return [x / seconds, y / seconds, z / seconds];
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

export function playerInterpolator(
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
    let velocity = incoming ?? ZERO;
    if (slope !== null) {
      const outgoing = chord(following, after > 0 ? next?.players.find((p) => p.id === player.id) : undefined, after);
      const left = incoming === null ? slope : lerpVec(incoming, slope, dt / (before + dt));
      const right = outgoing === null ? slope : lerpVec(slope, outgoing, after / (dt + after));
      velocity = hermiteVelocity(slope, left, right, alpha);
    }

    const target = slope === null ? undefined : following;
    const motion = player.motion;
    const nextMotion = target?.motion;
    const eye = motion?.eye_offset_z ?? null;
    const nextEye = nextMotion?.eye_offset_z;
    const view = motion?.view_punch;
    const nextView = nextMotion?.view_punch;
    const sameWeapon = motion !== undefined && nextMotion !== undefined
      && motion.active_weapon_entity === nextMotion.active_weapon_entity;
    // Use the nearest airborne sample, retaining the prior bit if the next one is absent.
    const airborne = (alpha >= 0.5 ? nextMotion?.airborne : null) ?? motion?.airborne;
    return {
      position: target === undefined ? player.position : lerpVec(player.position, target.position, alpha),
      velocity,
      yaw: target === undefined ? player.yaw : lerpAngleDeg(player.yaw, target.yaw, alpha),
      pitch: target === undefined ? player.pitch : lerp(player.pitch, target.pitch, alpha),
      duck: target === undefined ? player.duck : lerp(player.duck, target.duck, alpha),
      onGround: airborne !== true,
      eyeOffsetZ: eye !== null && nextEye != null ? lerp(eye, nextEye, alpha) : eye,
      aimPunch: sameWeapon ? [
        lerp(motion.aim_punch_pitch, nextMotion.aim_punch_pitch, alpha),
        lerp(motion.aim_punch_yaw, nextMotion.aim_punch_yaw, alpha),
      ] : [motion?.aim_punch_pitch ?? 0, motion?.aim_punch_yaw ?? 0],
      viewPunch: view != null && nextView != null ? lerpVec(view, nextView, alpha) : (view ?? ZERO),
    };
  };
}
