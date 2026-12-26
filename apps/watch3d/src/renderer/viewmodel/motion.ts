import type { FrameTimeline } from '../../cstv/FrameTimeline';
import type { SandboxFrame, SandboxPlayer, Vec3 } from '../../types/sandbox';
import { category, itemKey } from '../itemKey.ts';

type Action = NonNullable<SandboxPlayer['weaponAction']>;
type Kind = ReturnType<typeof category>;

// Dual Berettas start on the left. A left shot leaves an odd number
// of rounds, including the penultimate shot that locks the left slide.
export function leftPistol(event: Action, ammo?: number) {
  return event.variant === 100 || (event.variant === undefined && ammo !== undefined && ammo % 2 === 1);
}

export interface WeaponMotion {
  action: Action['kind'] | 'idle';
  /** Camera-space offsets from the two-handed rest pose, in metres and XYZ radians. */
  position: Vec3;
  rotation: Vec3;
  /** Magazine displacement in the receiver's axes and pitch around its attachment. */
  magazine: Vec3;
  magazineTilt: number;
  /** Slide, bolt or pump travel along local +Z, in metres. */
  bolt: number;
  /** Hand weights: left hand to magazine/charging handle, right hand to bolt. */
  grip: number;
  charge: number;
  rightBolt: number;
  /** Local displacement after blending left hand targets. */
  support: Vec3;
  trigger: number;
  release: number;
  flash: number;
  /** Seconds since ejection, with one stable seed per round fired. */
  shots: { age: number; seed: number; left: boolean }[];
  leftFire: boolean;
  hideItem: boolean;
  /** One open-to-open handle flourish. */
  butterfly: number;
}

const origin = (): Vec3 => ({ x: 0, y: 0, z: 0 });
const clamp = (n: number) => Math.max(0, Math.min(1, n));
function ease(t: number, start: number, end: number) {
  const x = clamp((t - start) / (end - start));
  return x * x * (3 - 2 * x);
}

function hold(t: number, start: number, peak: number, release: number, end: number) {
  return ease(t, start, peak) * (1 - ease(t, release, end));
}

function add(v: Vec3, weight: number, x: number, y: number, z: number) {
  v.x += weight * x;
  v.y += weight * y;
  v.z += weight * z;
}

// Follow a small fraction of the recent change in aim. Positions are in Source
// units, and the angular difference must take the short path across ±180°.
function sway(m: WeaponMotion, p: SandboxPlayer, prev: SandboxPlayer | undefined, time: number, dt: number) {
  const breath = Math.sin(time * 2.4);
  add(m.position, breath, 0.0008, 0.0016, -0.0007);
  m.rotation.z += 0.002 * Math.cos(time * 2.4);
  if (!prev || dt <= 0 || dt > 0.2) return;
  const dx = p.position.x - prev.position.x, dy = p.position.y - prev.position.y;
  const speed = Math.hypot(dx, dy) / dt;
  if (speed > 540) return; // spawn / teleport
  const yaw = p.yaw * Math.PI / 180;
  const strafe = (dx * Math.sin(yaw) - dy * Math.cos(yaw)) / (250 * dt);
  const walk = clamp(speed / 230) * (p.isDucking ? 0.65 : 1);
  const phase = time * 10.8;
  const side = Math.sin(phase), step = Math.cos(phase * 2);
  const turn = Math.tanh((((p.yaw - prev.yaw + 540) % 360) - 180) / 26);
  const look = Math.tanh((p.pitch - prev.pitch) / 22);
  add(m.position, walk, 0.008 * side, 0.005 * step, 0.005 * Math.sin(phase * 2));
  add(m.position, 1, 0.012 * turn - 0.008 * strafe, 0.01 * look, 0);
  add(m.rotation, walk, 0.009 * step, 0.012 * side, -0.019 * side);
  add(m.rotation, 1, 0.02 * look, -0.03 * turn, 0.034 * strafe);
}

function draw(m: WeaponMotion, key: string, kind: Kind, t: number) {
  const pistol = kind === 'pistol';
  const blade = kind === 'knife';
  // Bring the wrist up first. Let barrel inertia carry the sights through
  // the resting angle before they settle over the last part of the draw.
  const low = 1 - ease(t, 0, 0.56);
  const sweep = 1 - ease(t, 0.12, 0.73);
  const catchUp = hold(t, 0.32, 0.55, 0.59, 0.94);
  add(m.position, low, blade ? 0.085 : -0.05, -0.27, 0.035);
  add(m.rotation, sweep, blade ? -0.87 : -0.56, blade ? -0.48 : 0.26, pistol ? -0.66 : -0.43);
  add(m.position, catchUp, -0.015, 0.032, -0.022);
  add(m.rotation, catchUp, pistol ? 0.26 : 0.12, 0.06, -0.065);
  m.butterfly = key === 'knife_butterfly' ? ease(t, 0.18, 0.84) : 0;
  m.release = 1 - ease(t, 0.35, 0.72);
  if (blade) return;
  if (kind === 'ak') {
    // Roll the carrier towards the support hand, run the charging handle
    // and catch the handguard on the way back to the shoulder.
    m.charge = hold(t, .18, .34, .5, .7);
    m.release = 1 - ease(t, .22, .34);
    m.bolt = .067 * hold(t, .34, .455, .46, .525);
    add(m.rotation, hold(t, .09, .32, .46, .76), -.055, .11, .87);
    add(m.position, m.charge, .025, .024, -.032);
    add(m.support, hold(t, .5, .58, .59, .7), -.035, .05, -.02);
  }
  // The supporting hand catches up from below, on the near side of the gun.
  add(m.support, (1 - m.charge) * (1 - ease(t, 0.22, 0.69)), -0.086, -0.09, 0.036);
}

function inspect(m: WeaponMotion, key: string, kind: Kind, t: number, weight: number) {
  const blade = kind === 'knife';
  const compact = kind === 'pistol' || kind === 'throwable' || kind === 'c4';
  const lift = hold(t, 0, 0.16, 0.82, 1) * weight;
  const turn = hold(t, 0.035, 0.23, 0.75, 0.985) * weight;
  const roll = ease(t, 0.39, 0.62);
  // Pause on the broadside, then roll the upper receiver into view. Translate
  // forward as the long barrel turns so its stock stays outside the near plane.
  if (blade) {
    const flick = hold(t, 0, 0.105, 0.125, 0.265) + hold(t, 0.61, 0.72, 0.74, 0.9);
    add(m.position, lift, -0.059, 0.092, 0.018);
    add(m.rotation, turn, 0.27, 0.61, 0.46 - 1.11 * roll);
    add(m.rotation, weight * flick, -0.48, 0.17, 0.65);
    if (key === 'knife_butterfly') {
      const turn = t < 0.5 ? ease(t, 0.04, 0.26) : ease(t, 0.61, 0.83);
      m.butterfly = turn + (Math.round(turn) - turn) * (1 - weight);
    }
  } else if (compact) {
    add(m.position, lift, -0.051, 0.085, 0.028);
    add(m.rotation, turn, 0.215 - 0.13 * roll, 0.97 - 0.25 * roll, -0.48 + 1.15 * roll);
    m.release = lift;
    add(m.support, lift, -0.065, -0.18, 0.05);
  } else {
    add(m.position, lift, 0.026, 0.077, kind === 'sniper' ? -0.165 : -0.103);
    add(m.rotation, turn, 0.07 - 0.15 * roll, 0.92 + 0.06 * roll, -0.3 + 0.9 * roll);
  }
  add(m.position, lift * Math.sin(t * Math.PI * 2), 0.017, 0.009, -0.013);
}

const manualBolt = (key: string) => key === 'awp' || key === 'ssg08';
const pump = (key: string) => key === 'nova' || key === 'sawedoff';

// Missing attack unlock times are common in joined broadcasts. Use the
// corresponding observed cycle in seconds only until a network end is known.
const reloadSeconds: Record<string, number> = {
  ak47: 2.47, awp: 3.67, ssg08: 3.67, m4a1: 3.06, m4a1_silencer: 3.06,
  famas: 3.3, tec9: 2.56, usp_silencer: 2.2, m249: 5.7, negev: 5.7,
};

function reload(m: WeaponMotion, key: string, kind: Kind, t: number, weight: number, seat?: number) {
  const pistol = kind === 'pistol';
  const rock = kind === 'ak';
  const tube = pump(key) || key === 'xm1014';
  const lift = hold(t, 0, 0.16, 0.78, 1) * weight;
  add(m.position, lift, pistol ? -0.035 : -0.016, pistol ? 0.085 : 0.101, -0.058);
  add(m.rotation, lift, pistol ? 0.51 : 0.29, pistol ? 0.36 : 0.28, pistol ? -0.62 : -0.72);

  if (tube || key === 'revolver') {
    // Shell-fed weapons have no detachable box. Sweep the supporting
    // hand to the loading port and press the shell up into the receiver.
    const reach = hold(t, 0.05, 0.4, 0.63, 0.93) * weight;
    m.grip = reach;
    add(m.support, reach, -0.03, -0.04, 0.04);
    add(m.support, hold(t, 0.4, 0.61, 0.65, 0.87) * weight, 0, 0.045, -0.06);
    return;
  }

  const insert = key === 'usp_silencer' ? 0.41 : key === 'tec9' || manualBolt(key) ? 0.55
    : key === 'famas' ? 0.51 : 0.45;
  // The insertion event is a second clock anchor. Once observed, run the
  // tap and recovery from that tick to the recorded attack unlock.
  if (seat !== undefined && t >= seat) t = insert + (1 - insert) * (t - seat) / (1 - seat);
  const u = t / insert;
  // Pull the old box out, pass below the bottom of the camera, then return
  // with a fresh one. AK magazines hook in at the front and rotate home.
  const out = hold(u, 0.32, 0.56, 0.69, 1) * weight;
  const rockAngle = hold(u, 0.25, 0.39, 0.88, 1) * weight;
  const reach = hold(u, 0.04, 0.29, 1.06, 1.33) * weight;
  const tap = hold(u, 0.91, 1.01, 1.04, 1.17) * weight;
  if (key === 'p90') {
    // Lift the rear latch, slide back clear of the sight bridge, then
    // carry the horizontal magazine away from the top of the receiver.
    add(m.rotation, lift, -.36, .12, 1.23);
    add(m.magazine, hold(u, .27, .46, .78, 1) * weight, 0, .008, .108);
    add(m.magazine, hold(u, .45, .6, .65, .8) * weight, -.29, .09, -.02);
    m.magazineTilt = -.18 * hold(u, .25, .43, .82, 1) * weight;
  } else {
    add(m.magazine, out, -0.055, -0.31, 0.085);
    add(m.magazine, rockAngle, 0, -0.012, rock ? -0.041 : 0.006);
    m.magazineTilt = (rock ? 0.38 : 0.06) * rockAngle;
  }
  m.grip = reach;
  add(m.support, reach, m.magazine.x, m.magazine.y, m.magazine.z);
  add(m.support, hold(u, 0, 0.16, 0.18, 0.29) * weight, -0.059, key === 'p90' ? .07 : -.04, 0);
  add(m.position, tap, 0.002, 0.012, -0.008);
  add(m.rotation, tap, 0.042, -0.02, 0.043);
  const top = hold(t, 0.55, 0.69, 0.8, 0.96) * weight;
  const pull = hold(t, 0.69, 0.772, 0.79, 0.847) * weight;
  if (pistol) {
    // An empty slide locks open until a fresh magazine is seated.
    if (u >= 1) m.bolt = 0;
    add(m.rotation, top, -0.39, -0.14, 0.18);
    return;
  }
  if (manualBolt(key)) m.rightBolt = top;
  else {
    m.charge = Math.min(1 - m.grip, top);
    // Sweep clear of the receiver before reaching the charging handle.
    add(m.support, hold(t, 0.55, 0.61, 0.62, 0.69) * weight, -0.055, 0.07, 0);
  }
  m.bolt = (manualBolt(key) ? 0.095 : 0.064) * pull;
  add(m.position, pull, 0, -0.005, 0.021);
  add(m.rotation, top, -0.17, 0, 0.47);
}

function melee(m: WeaponMotion, variant: number | undefined, age: number) {
  const heavy = variant === 502 || variant === 503;
  const reverse = variant === 501 || variant === 503;
  const side = reverse ? 1 : -1;
  const t = age / (heavy ? 0.91 : 0.48);
  const windup = hold(t, 0, 0.1, 0.12, 0.25);
  const hit = hold(t, 0.105, 0.32, 0.35, 0.93);
  add(m.position, windup, -side * 0.07, 0.027, 0.048);
  add(m.rotation, windup, 0.34, side * 0.62, side * 0.51);
  add(m.position, hit, heavy ? -0.103 : side * 0.184 - 0.068, 0.082, heavy ? -0.224 : -0.114);
  add(m.rotation, hit, -0.26, heavy ? 0.05 : -side * 0.95, -side * 0.67);
}

function throwable(m: WeaponMotion, variant: number | undefined, age: number) {
  const throwing = variant === 202;
  const cock = throwing ? 1 - ease(age, 0, 0.18) : ease(age, 0, 0.28);
  const throwHand = throwing ? hold(age, 0, 0.145, 0.23, 0.55) : 0;
  add(m.position, cock, 0.055, 0.048, 0.046);
  add(m.rotation, cock, 0.57, -0.34, -0.46);
  add(m.support, cock, -0.103, -0.032, -0.087);
  add(m.position, throwHand, -0.115, 0.116, -0.26);
  add(m.rotation, throwHand, -0.51, 0.05, 0.37);
  m.hideItem = throwing && age >= 0.12;
  m.release = throwHand;
}

function eject(m: WeaponMotion, key: string, age: number, tick: number, left: boolean) {
  const delay = manualBolt(key) ? 0.35 : pump(key) ? 0.24 : 0;
  if (age >= delay && age < delay + 0.55 && key !== 'revolver' && key !== 'taser') {
    m.shots.push({ age: age - delay, seed: tick, left });
  }
}

function fire(m: WeaponMotion, key: string, kind: Kind, age: number, tick: number) {
  const bolt = manualBolt(key);
  const pumpAction = pump(key);
  const shell = pumpAction || key === 'xm1014' || key === 'mag7';
  const pistol = kind === 'pistol';
  const heavy = key === 'deagle' || key === 'revolver';

  // Sum short impulses rather than restarting a pose on every bullet.
  // Faster automatic weapons can therefore begin a shot mid-recovery.
  const pitch = heavy ? 0.236 : bolt ? 0.129 : shell ? 0.154 : pistol ? 0.103 : kind === 'ak' ? 0.063 : 0.046;
  const cycle = heavy || shell || bolt ? 0.36 : pistol ? 0.225 : 0.143;
  const t = age / cycle;
  const kick = hold(t, 0, 0.15, 0.15, 0.87) - 0.1 * hold(t, 0.65, 0.84, 0.85, 1);
  // On a shouldered AK the carrier and stock travel before the muzzle
  // reaches peak climb. It is still rising as the flash dissipates.
  const rise = kind === 'ak' ? hold(t, 0, .41, .44, .88) - .08 * hold(t, .75, .88, .9, 1) : kick;
  const yaw = Math.sin(tick * 13.79);
  add(m.rotation, rise * pitch, 1, yaw * 0.22, -0.17 + yaw * 0.14);
  add(m.position, kick, yaw * 0.0028, pitch * 0.036, pistol ? 0.021 : 0.029);
  m.trigger = Math.max(m.trigger, 1 - ease(t, 0.18, 0.8));
  if (bolt) {
    m.rightBolt = hold(age, 0.11, 0.27, 0.55, 0.82);
    m.bolt = 0.095 * hold(age, 0.255, 0.39, 0.46, 0.555);
    add(m.rotation, m.rightBolt, -0.034, 0.093, 0.18);
    add(m.position, m.rightBolt, -0.018, 0.027, -0.025);
  } else if (pumpAction) {
    m.bolt = 0.081 * hold(age, 0.134, 0.246, 0.316, 0.461);
    m.support.z += m.bolt;
  } else if (key !== 'taser' && key !== 'revolver') {
    m.bolt = Math.max(m.bolt, (pistol ? 0.035 : 0.051) * hold(age, 0, 0.013, 0.027, 0.077));
  }
}

function neutral(): WeaponMotion {
  return {
    action: 'idle', position: origin(), rotation: origin(), magazine: origin(), magazineTilt: 0,
    bolt: 0, grip: 0, charge: 0, rightBolt: 0, support: origin(), trigger: 0, release: 0,
    flash: 0, shots: [], leftFire: false, hideItem: false, butterfly: 0,
  };
}

function gesture(m: WeaponMotion, key: string, kind: Kind, event: Action, time: number, rate: number) {
  const duration = event.endTick !== undefined ? (event.endTick - event.startTick) / rate : undefined;
  const cancelAge = event.cancelTick !== undefined ? Math.max(0, time - event.cancelTick / rate) : 0;
  const weight = 1 - ease(cancelAge, 0, event.variant === 1001 ? 0.84 : 0.14);
  if (weight === 0) return;
  // Return from the interrupted pose, without continuing to extract a
  // magazine or starting another handle flip during the return.
  const age = time - event.startTick / rate - cancelAge;
  switch (event.kind) {
    case 'draw': {
      const t = age / (duration ?? (kind === 'sniper' ? 1.25 : 1));
      if (t >= 1) return;
      draw(m, key, kind, t);
      break;
    }
    case 'inspect': {
      const t = age / 4.25;
      if (t >= 1) return;
      inspect(m, key, kind, t, weight);
      break;
    }
    case 'reload': {
      const cycle = duration ?? reloadSeconds[key] ?? (kind === 'pistol' ? 2.25 : 2.8);
      const t = age / cycle;
      if (t >= 1) return;
      const seat = event.insertTick !== undefined ? (event.insertTick - event.startTick) / rate / cycle : undefined;
      reload(m, key, kind, t, weight, seat);
      break;
    }
    case 'fire':
      if (kind === 'throwable') throwable(m, event.variant, age);
      else if (kind === 'knife' && age < 0.91) melee(m, event.variant, age);
      else if (!kind || kind === 'c4' || age >= 0.91) return;
      break;
  }
  m.action = event.kind;
}

// A player may inspect one tick after drawing, then slash before the inspect
// finishes. Rebuild the interrupted pose at each cut, including the original
// grip and the free handle's nearest open angle. Never reuse a rendered frame.
function carry(m: WeaponMotion, from: WeaponMotion, age: number) {
  const w = 1 - ease(age, 0, from.action === 'draw' ? .24 : m.action === 'fire' ? .09 : .16);
  for (const key of ['position', 'rotation', 'support', 'magazine'] as const) {
    const v = m[key], p = from[key];
    add(v, w, p.x - v.x, p.y - v.y, p.z - v.z);
  }
  for (const key of ['magazineTilt', 'grip', 'charge', 'rightBolt', 'release', 'bolt'] as const) {
    m[key] += w * (from[key] - m[key]);
  }
  m.butterfly += w * (from.butterfly - Math.round(from.butterfly));
}

/**
 * Evaluate the pose directly at the demo clock. There is no wall-clock
 * mixer: a paused sample, a seek and continuous playback give the same pose.
 */
export function sampleMotion(frame: SandboxFrame, player: SandboxPlayer, timeline?: FrameTimeline): WeaponMotion {
  return sample(frame, player, timeline, true);
}

/** Imported clips already drive both hands and every moving weapon part. */
export function sampleEffects(frame: SandboxFrame, player: SandboxPlayer, timeline?: FrameTimeline): WeaponMotion {
  return sample(frame, player, timeline, false);
}

function sample(frame: SandboxFrame, player: SandboxPlayer, timeline: FrameTimeline | undefined, animate: boolean) {
  const m = neutral();
  m.hideItem = !player.alive;
  if (!player.alive) return m;
  const key = itemKey(player.activeWeapon, player.weaponDefIndex);
  const kind = category(key);
  const { matchTimeSec: time, tickRate: rate } = frame;
  const event = player.weaponAction;
  // Keep an empty pistol open between the last shot and the reload. The
  // aggregate dual-pistol clip does not tell us if either slide is locked.
  if (animate && kind === 'pistol' && key !== 'elite' && key !== 'revolver' && key !== 'taser' && player.ammo === 0) {
    const elapsed = event?.kind === 'fire' ? time - event.startTick / rate : 1;
    m.bolt = 0.033 * ease(elapsed, 0, 0.013);
  }
  const gun = kind && kind !== 'knife' && kind !== 'throwable' && kind !== 'c4';
  const silenced = player.silenced ?? (key === 'usp_silencer' || key === 'm4a1_silencer' || key === 'mp5sd');
  m.leftFire = key === 'elite' && event?.kind === 'fire' && leftPistol(event, player.ammo);
  const age = event ? time - event.startTick / rate : Infinity;
  const history = gun && event && event.kind !== 'draw' && age < .91;
  if (!animate) {
    m.hideItem = kind === 'throwable' && event?.kind === 'fire' && event.variant === 202 && age >= .12;
    if (!history) return m;
  }
  const blend = animate && event && age < .24 && (event.kind !== 'fire' || !gun);
  let lastCutTick = -Infinity;
  let previous: SandboxPlayer | undefined, previousTime = 0;
  const shots: { startTick: number; left: boolean }[] = [];
  const cuts: Action[] = [];
  // Only read past samples. A draw or death breaks the chain even if the
  // next weapon happens to have the same name as the previous one.
  timeline?.forEachBetween(time - (history ? .91 : blend ? .5 : .12), time, f => {
    if (f.score.roundNumber !== frame.score.roundNumber) {
      shots.length = 0;
      cuts.length = 0;
      lastCutTick = -Infinity;
      previous = undefined;
      return;
    }
    const p = f.players.find(candidate => candidate.id === player.id);
    if (!p?.alive || p.activeWeapon !== player.activeWeapon || p.weaponDefIndex !== player.weaponDefIndex) {
      shots.length = 0;
      cuts.length = 0;
      lastCutTick = -Infinity;
      previous = undefined;
      return;
    }
    if (!previous && time - f.matchTimeSec <= 0.12) {
      previous = p;
      previousTime = f.matchTimeSec;
    }
    const past = p.weaponAction;
    if (blend && f.tick < event.startTick) {
      lastCutTick = f.tick;
      if (!past || (past.kind === 'fire' && gun)) cuts.length = 0;
      else if (past.startTick === cuts.at(-1)?.startTick) cuts[cuts.length - 1] = past;
      else cuts.push(past);
    }
    if (past?.kind === 'draw') shots.length = 0;
    if (history && past?.kind === 'fire' && past.startTick < event.startTick && past.startTick !== shots.at(-1)?.startTick) {
      shots.push({ startTick: past.startTick, left: key === 'elite' && leftPistol(past, p.ammo) });
    }
  });
  if (animate && event && event.startTick <= frame.tick) {
    const continuous = event.startTick - lastCutTick <= rate / 4;
    if (!continuous) cuts.length = 0;
    let prior: WeaponMotion | undefined;
    for (const [i, cut] of cuts.entries()) {
      const at = (cuts[i + 1] ?? event).startTick / rate;
      const pose = neutral();
      gesture(pose, key, kind, cut, at, rate);
      if (prior) carry(pose, prior, at - cut.startTick / rate);
      prior = pose.action !== 'idle' ? pose : undefined;
    }
    gesture(m, key, kind, event, time, rate);
    if (event.kind === 'draw' && continuous) prior ??= neutral();
    if (prior) carry(m, prior, age);
  }
  if (animate) sway(m, player, previous, time, time - previousTime);
  if (!event || event.startTick > frame.tick) return m;
  // Casings already in flight should finish their arc even if a reload or
  // inspect has taken the place of the recoil animation.
  if (history) {
    if (event.kind === 'fire') shots.push({ startTick: event.startTick, left: m.leftFire });
    for (const { startTick, left } of shots) {
      const elapsed = time - startTick / rate;
      eject(m, key, elapsed, startTick, left);
      if (left === m.leftFire && (event.kind === 'fire' || (!manualBolt(key) && !pump(key) && elapsed < .36))) {
        // A hot core on ignition decays into a short, softer afterglow.
        const flash = .58 * (1 - ease(elapsed, .009, .034)) + .42 * (1 - ease(elapsed, .016, .063));
        m.flash = Math.max(m.flash, (silenced ? .14 : 1) * flash);
        if (animate) fire(m, key, kind, elapsed, startTick);
      }
    }
  }
  return m;
}
