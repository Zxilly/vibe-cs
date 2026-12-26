import type { FrameTimeline } from '../../cstv/FrameTimeline';
import type { SandboxFrame, SandboxPlayer, SandboxWeaponAction } from '../../types/sandbox';
import { category, itemKey } from '../itemKey.ts';

// A left shot leaves an odd number of rounds, including the penultimate
// shot that locks the left slide. Prefer the recorded action when present.
export function leftPistol(event: SandboxWeaponAction, ammo?: number) {
  return event.variant === 100 || (event.variant === undefined && ammo !== undefined && ammo % 2 === 1);
}

export interface RigEffects {
  flash: number;
  shots: { age: number; seed: number; left: boolean }[];
  leftFire: boolean;
  hideItem: boolean;
}

function fade(age: number, start: number, end: number) {
  const x = Math.max(0, Math.min(1, (age - start) / (end - start)));
  return 1 - x * x * (3 - 2 * x);
}

// Rebuild transient effects from the demo clock. The GLB alone controls
// the pose, even while a spent casing continues through a reload.
export function sampleEffects(frame: SandboxFrame, player: SandboxPlayer, timeline?: FrameTimeline): RigEffects {
  const fx: RigEffects = { flash: 0, shots: [], leftFire: false, hideItem: !player.alive };
  const event = player.weaponAction;
  if (!player.alive || !event || event.kind === 'draw' || event.startTick > frame.tick) return fx;
  const key = itemKey(player.activeWeapon, player.weaponDefIndex);
  const kind = category(key);
  const { matchTimeSec: time, tickRate: rate } = frame;
  const age = time - event.startTick / rate;
  if (kind === 'throwable') {
    fx.hideItem = event.kind === 'fire' && event.variant === 202 && age >= .12;
    return fx;
  }
  if (!kind || kind === 'knife' || kind === 'c4') return fx;

  // Bolt-action and pump shotguns eject when the receiver cycles.
  const delay = key === 'awp' || key === 'ssg08' ? .35 : key === 'nova' || key === 'sawedoff' ? .24 : 0;
  const history = delay + .55;
  if (age >= history) return fx;
  const silenced = player.silenced ?? (key === 'usp_silencer' || key === 'm4a1_silencer' || key === 'mp5sd');
  let lastTick: number | undefined;
  function shot(action: SandboxWeaponAction, ammo?: number) {
    if (lastTick === action.startTick) return;
    lastTick = action.startTick;
    const elapsed = time - action.startTick / rate;
    const left = key === 'elite' && leftPistol(action, ammo);
    if (elapsed >= delay && elapsed < history && key !== 'revolver' && key !== 'taser') {
      fx.shots.push({ age: elapsed - delay, seed: action.startTick, left });
    }
    if (elapsed >= 0 && elapsed < .063) {
      fx.leftFire = left;
      fx.flash = (silenced ? .14 : 1) * (.58 * fade(elapsed, .009, .034) + .42 * fade(elapsed, .016, .063));
    }
  }

  // A draw, death or round boundary breaks the chain even if the next
  // weapon has the same name. Only sample events before the current one.
  timeline?.forEachBetween(time - history, time, f => {
    const p = f.players.find(candidate => candidate.id === player.id);
    if (f.score.roundNumber !== frame.score.roundNumber || !p?.alive || p.activeWeapon !== player.activeWeapon ||
        p.weaponDefIndex !== player.weaponDefIndex || p.weaponAction?.kind === 'draw') {
      fx.shots.length = 0;
      fx.flash = 0;
      fx.leftFire = false;
      lastTick = undefined;
      return;
    }
    const past = p.weaponAction;
    if (past?.kind === 'fire' && past.startTick < event.startTick) shot(past, p.ammo);
  });
  if (event.kind === 'fire') shot(event, player.ammo);
  return fx;
}
