import type { Vec3Tuple } from '../types/sandbox';

// Same controller time base and decay as crates/demo/src/replay_snapshots/view/punch.rs.
// A repeated pawn property describes the original impulse, not a new shot.
const step = 1 / 128;
const limit = 2;
const tracking = 2 * .45;
const friction = Math.exp(-4.5 * step);
const drag = Math.exp(-8 * step);

function age(clock: number, rate: number, base: unknown, ratio?: unknown) {
  if (typeof base !== 'number' || !base) return limit;
  const elapsed = clock / rate - base * step;
  if (elapsed < -2 / rate || elapsed >= limit) return limit;
  const fraction = typeof ratio === 'number' && ratio >= 0 && ratio <= 1 ? ratio : 0;
  return Math.max(0, elapsed - fraction / rate);
}

function addAim(result: Vec3Tuple, seconds: number, angle: unknown, velocity?: unknown) {
  if (seconds >= limit) return;
  let x = Array.isArray(angle) ? angle[0] : 0;
  let y = Array.isArray(angle) ? angle[1] : 0;
  let vx = Array.isArray(velocity) ? velocity[0] : 0;
  let vy = Array.isArray(velocity) ? velocity[1] : 0;
  // Radial drag acts on the vector, including when only one axis has velocity.
  while (seconds > 0) {
    if (!x && !y && Math.max(Math.abs(vx), Math.abs(vy)) < .0001) break;
    const dt = Math.min(seconds, step);
    const length = Math.sqrt(x * x + y * y);
    const k = dt === step ? friction : Math.exp(-4.5 * dt);
    const damping = dt === step ? drag : Math.exp(-8 * dt);
    const scale = length ? Math.max(0, damping - 18 * dt / length) : 0;
    x = x * scale + vx * (1 + k) * dt / 2;
    y = y * scale + vy * (1 + k) * dt / 2;
    vx *= k;
    vy *= k;
    seconds -= step;
  }
  result[0] += tracking * x;
  result[1] += tracking * y;
}

export function cameraKick(pawn: Record<string, unknown> | undefined, clock: number | undefined, rate: number) {
  if (!pawn || clock === undefined) return;
  const aim = age(clock, rate, pawn['CCSPlayerPawn.CCSPlayer_AimPunchServices.m_predictableBaseTick'],
    pawn['CCSPlayerPawn.CCSPlayer_AimPunchServices.m_predictableBaseTickInterpAmount']);
  const damage = age(clock, rate, pawn['CCSPlayerPawn.CCSPlayer_AimPunchServices.m_unpredictableBaseTick']);
  const view = age(clock, rate, pawn['CCSPlayerPawn.CCSPlayer_CameraServices.m_nCsViewPunchAngleTick'],
    pawn['CCSPlayerPawn.CCSPlayer_CameraServices.m_flCsViewPunchAngleTickRatio']);
  if (aim >= limit && damage >= limit && view >= limit) return;

  const result: Vec3Tuple = [0, 0, 0];
  const angle = pawn['CCSPlayerPawn.CCSPlayer_CameraServices.m_vecCsViewPunchAngle'];
  if (view < limit && Array.isArray(angle)) {
    const scale = Math.exp(-18 * view);
    for (let i = 0; i < 3; i++) {
      const signed = angle[i] > 180 ? angle[i] - 360 : angle[i];
      result[i] = signed * scale;
    }
  }
  addAim(result, aim, pawn['CCSPlayerPawn.CCSPlayer_AimPunchServices.m_predictableBaseAngle'],
    pawn['CCSPlayerPawn.CCSPlayer_AimPunchServices.m_predictableBaseAngleVel']);
  addAim(result, damage, pawn['CCSPlayerPawn.CCSPlayer_AimPunchServices.m_unpredictableBaseAngle']);
  if (result.every(Number.isFinite) && result.some(v => Math.abs(v) >= .0001)) return result;
}
