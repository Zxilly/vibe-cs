import { Bone, MathUtils, Matrix4, Quaternion, Vector3, type Skeleton } from 'three';
import type { FrameTimeline } from '../../cstv/FrameTimeline';
import type { SandboxFrame, SandboxPlayer } from '../../types/sandbox';

export interface CharmMount {
  index: number;
  parent: number;
  bind: { translation: number[]; rotation: number[]; scale: number };
}

// Same damped impulse response and angular stop as the desktop actor renderer
// (actor_cosmetics_gpu/charm.rs). Sample demo time, never render-frame deltas.
const history = 1.4;
const limit = MathUtils.degToRad(28);
const down = new Vector3(0, 0, -1);

function response(age: number) {
  if (age <= 0 || age >= history) return 0;
  return Math.exp(-6 * age) * Math.sin(18 * age) * Math.min(1, (history - age) / .25);
}

function clamp(x: number, bound: number) {
  return MathUtils.clamp(x, -bound, bound);
}

function sameItem(a: SandboxPlayer, b: SandboxPlayer) {
  const u = a.charm, v = b.charm;
  return a.activeWeapon === b.activeWeapon && a.weaponDefIndex === b.weaponDefIndex &&
    a.weaponOwner === b.weaponOwner && u?.id === v?.id && u?.seed === v?.seed &&
    u?.stickerId === v?.stickerId && u?.anchor?.[0] === v?.anchor?.[0] &&
    u?.anchor?.[1] === v?.anchor?.[1] && u?.anchor?.[2] === v?.anchor?.[2];
}

function forces(out: Vector3, frame: SandboxFrame, player: SandboxPlayer, timeline?: FrameTimeline) {
  const now = frame.matchTimeSec;
  let previous: SandboxPlayer | undefined;
  let last = -Infinity, shot = -Infinity, since = -Infinity;
  let vx = 0, vy = 0, vz = 0, hasVelocity = false;
  out.set(0, 0, 0);
  function observe(p: SandboxPlayer, time: number) {
    const dt = time - last;
    const action = p.weaponAction;
    const yaw = MathUtils.degToRad(p.yaw);
    const c = Math.cos(yaw), s = Math.sin(yaw);
    if (!previous || dt > .25 || (action?.kind === 'draw' && action.startTick !== previous.weaponAction?.startTick)) {
      if (previous) since = last * frame.tickRate;
      out.set(0, 0, 0);
      hasVelocity = false;
      shot = -Infinity;
    } else if (dt > 0) {
      const weight = response(now - time);
      const side = clamp(MathUtils.euclideanModulo(p.yaw - previous.yaw + 180, 360) - 180, 480 * dt) * .035;
      const forward = clamp(p.pitch - previous.pitch, 320 * dt) * .018;
      out.x += (side * s + forward * c) * weight;
      out.z += (side * c - forward * s) * weight;
      // Convert Source XYZ to the map's X, Z, -Y axes. A teleport must
      // neither throw the charm nor contribute to the next acceleration.
      const x = (p.position.x - previous.position.x) / dt;
      const y = (p.position.y - previous.position.y) / dt;
      const z = (p.position.z - previous.position.z) / dt;
      const valid = Math.max(Math.abs(x), Math.abs(y), Math.abs(z)) <= 900;
      if (valid && hasVelocity) {
        out.x -= clamp(x - vx, 350) * .004 * weight;
        out.y -= clamp(z - vz, 350) * .004 * weight;
        out.z += clamp(y - vy, 350) * .004 * weight;
      }
      vx = x; vy = y; vz = z; hasVelocity = valid;
    }
    if (action?.kind === 'fire' && action.startTick > shot && action.startTick > since) {
      shot = action.startTick;
      const impulse = .48 * response(now - shot / frame.tickRate);
      out.x += c * impulse;
      out.z -= s * impulse;
    }
    previous = p;
    last = time;
  }
  timeline?.forEachBetween(now - history, now, f => {
    const p = f.players.find(q => q.id === player.id);
    if (f.score.roundNumber !== frame.score.roundNumber || !p?.alive || !sameItem(p, player)) {
      previous = undefined;
      since = f.tick;
      return;
    }
    observe(p, f.matchTimeSec);
  });
  if (!previous || last < now) observe(player, now);
  out.y = Math.min(-.4, out.y - 1);
}

/** A private joint in the appearance's skin. The exported weapon animation
 * drives the receiver, including roll during a reload or inspection. */
export class CharmSwing {
  readonly bone = new Bone();
  private readonly rest = new Quaternion();
  private readonly direction = new Vector3();
  private readonly inverse = new Matrix4();
  private readonly swing = new Quaternion();

  constructor(skeleton: Skeleton, { index, bind }: CharmMount) {
    const parent = skeleton.bones[index];
    const pivot = this.bone;
    pivot.name = 'vibe_charm_swing';
    pivot.position.fromArray(bind.translation);
    pivot.scale.setScalar(bind.scale);
    pivot.quaternion.copy(this.rest.fromArray(bind.rotation).normalize());
    pivot.updateMatrix();
    parent.add(pivot);
    skeleton.bones[index] = pivot;
    skeleton.boneInverses[index] = pivot.matrix.clone().invert().multiply(skeleton.boneInverses[index]);
  }

  pose(frame: SandboxFrame, player: SandboxPlayer, toView: Quaternion, timeline?: FrameTimeline) {
    const dir = this.direction;
    forces(dir, frame, player, timeline);
    // Convert the force to joint1's rest frame, including the left-hand
    // reflection. This also keeps the pivot pinned to offset parent bones.
    this.bone.quaternion.copy(this.rest);
    this.bone.updateWorldMatrix(true, false);
    dir.applyQuaternion(toView).transformDirection(this.inverse.copy(this.bone.matrixWorld).invert());
    // VPK keychain mounts face +Y. Stop the inward component at the
    // receiver while leaving the tangential swing free to slide along it.
    dir.y = Math.max(0, dir.y);
    if (dir.lengthSq() < 1e-8) return;
    this.swing.setFromUnitVectors(down, dir.normalize()).premultiply(this.rest);
    this.bone.quaternion.rotateTowards(this.swing, limit);
  }
}
